// ════════════════════════════════════════════════════════════
// FILE SCANNER — signature, hash, entropy, PE inspection + VirusTotal proxy
// ════════════════════════════════════════════════════════════
use crate::util::ps_env;
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};
use std::sync::Mutex;

// ── VirusTotal API key (bring-your-own-key) ──────────────────
// The key is NOT compiled into the binary (a public build would leak it). Each
// user supplies their own free VirusTotal key via the UI; it is stored per-user
// in Windows Credential Manager (generic credential "GridLock/VirusTotal") and
// read on demand. The key never crosses to the frontend and is never logged.
const VT_CRED_TARGET: &str = "GridLock/VirusTotal";

// Cached after first read; `Some(None)` means "looked, none stored". Invalidated
// whenever the key is set or cleared.
static VT_KEY_CACHE: Lazy<Mutex<Option<Option<String>>>> = Lazy::new(|| Mutex::new(None));

#[cfg(target_os = "windows")]
fn vt_api_key() -> Option<String> {
    if let Some(cached) = VT_KEY_CACHE.lock().unwrap().as_ref() {
        return cached.clone();
    }
    let key = cred_read(VT_CRED_TARGET);
    *VT_KEY_CACHE.lock().unwrap() = Some(key.clone());
    key
}

#[cfg(not(target_os = "windows"))]
fn vt_api_key() -> Option<String> {
    None
}

#[cfg(target_os = "windows")]
fn cred_read(target: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
        if CredReadW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None, &mut pcred).is_err() {
            return None;
        }
        let cred = &*pcred;
        let bytes =
            std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
                .to_vec();
        CredFree(pcred as *const core::ffi::c_void);
        String::from_utf8(bytes)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(target_os = "windows")]
fn cred_write(target: &str, secret: &str) -> bool {
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };
    let mut target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut blob = secret.as_bytes().to_vec();
    unsafe {
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        CredWriteW(&cred, 0).is_ok()
    }
}

#[cfg(target_os = "windows")]
fn cred_delete(target: &str) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None).is_ok() }
}

/// Whether a VirusTotal key is currently stored (never returns the key itself).
#[tauri::command(async)]
pub fn vt_key_status() -> serde_json::Value {
    serde_json::json!({ "has_key": vt_api_key().is_some() })
}

/// Store the user's VirusTotal API key in Windows Credential Manager.
#[tauri::command(async)]
pub fn set_vt_key(key: String) -> serde_json::Value {
    let k = key.trim();
    // VT keys are 64-char lowercase hex; accept a tolerant alphanumeric range so a
    // future format change doesn't lock users out, but reject obvious garbage.
    if k.len() < 32 || k.len() > 128 || !k.chars().all(|c| c.is_ascii_alphanumeric()) {
        return serde_json::json!({ "ok": false,
            "error": "That doesn't look like a VirusTotal API key (expected 64 hex characters)." });
    }
    #[cfg(target_os = "windows")]
    {
        let ok = cred_write(VT_CRED_TARGET, k);
        if ok {
            *VT_KEY_CACHE.lock().unwrap() = Some(Some(k.to_string()));
        }
        serde_json::json!({ "ok": ok,
            "error": if ok { "" } else { "Could not save the key to Credential Manager." } })
    }
    #[cfg(not(target_os = "windows"))]
    serde_json::json!({ "ok": false, "error": "Unsupported platform" })
}

/// Remove the stored VirusTotal API key.
#[tauri::command(async)]
pub fn clear_vt_key() -> serde_json::Value {
    #[cfg(target_os = "windows")]
    {
        let ok = cred_delete(VT_CRED_TARGET);
        *VT_KEY_CACHE.lock().unwrap() = Some(None);
        serde_json::json!({ "ok": ok })
    }
    #[cfg(not(target_os = "windows"))]
    serde_json::json!({ "ok": false })
}

// Known-good SHA256 hashes (lowercase). A match drops risk by 100 → always LOW.
// Extend this list with hashes you have personally verified as trusted.
const WHITELISTED_HASHES: &[&str] = &[];

// Substrings (lowercase) identifying highly-trusted publishers in the cert subject.
const TRUSTED_SIGNERS: &[&str] = &[
    "microsoft corporation",
    "microsoft windows",
    "google llc",
    "google inc",
    "apple inc",
    "amazon",
    "mozilla",
    "intel",
    "nvidia",
    "advanced micro devices",
    "valve",
    "adobe",
    "oracle",
    "dell",
    "hewlett",
    "lenovo",
    "canonical",
];

// ── Defender engine file scan ────────────────────────────────
// Real signature-based AV verdict with nothing extra installed: Windows ships
// MpCmdRun.exe on every box. `-Scan -ScanType 3 -File` is the supported
// headless single-file scan; exit code 0 = clean, 2 = threat found.
fn mpcmdrun_exe() -> Option<std::path::PathBuf> {
    // Prefer the newest Platform build (the one the live engine actually uses).
    let platform = std::path::Path::new("C:\\ProgramData\\Microsoft\\Windows Defender\\Platform");
    if let Ok(rd) = std::fs::read_dir(platform) {
        let mut dirs: Vec<std::path::PathBuf> =
            rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort(); // version-named folders; lexicographic ≈ version order
        for dir in dirs.iter().rev() {
            let exe = dir.join("MpCmdRun.exe");
            if exe.exists() {
                return Some(exe);
            }
        }
    }
    let legacy = std::path::Path::new("C:\\Program Files\\Windows Defender\\MpCmdRun.exe");
    if legacy.exists() {
        return Some(legacy.to_path_buf());
    }
    None
}

#[tauri::command]
pub async fn defender_scan_file(path: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        if !std::path::Path::new(&path).exists() {
            return serde_json::json!({ "ok": false, "error": "File not found" });
        }
        let Some(exe) = mpcmdrun_exe() else {
            return serde_json::json!({ "ok": false, "error": "Windows Defender (MpCmdRun.exe) not found" });
        };
        let mut c = std::process::Command::new(exe);
        c.args(["-Scan", "-ScanType", "3", "-File", &path]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(crate::util::NO_WINDOW);
        }
        let out = match c.output() {
            Ok(o) => o,
            Err(e) => return serde_json::json!({ "ok": false, "error": e.to_string() }),
        };
        let code = out.status.code().unwrap_or(-1);
        // 0 = no threats, 2 = threats found & actioned; anything else = engine error.
        if code == 0 {
            return serde_json::json!({ "ok": true, "infected": false, "threats": [] });
        }
        if code == 2 {
            // Pull the threat name(s) Defender just recorded for this file. The
            // path reaches the script only as $env:GL_PATH — never as script
            // text — so no file name can break out, and a plain substring match
            // (not a -like glob) needs no wildcard escaping.
            let (names, _, _) = ps_env(
                "$p = $env:GL_PATH; \
                 (Get-MpThreatDetection -ErrorAction SilentlyContinue | \
                  Where-Object { @($_.Resources) | Where-Object { $_ -and $_.ToString().IndexOf($p, [StringComparison]::OrdinalIgnoreCase) -ge 0 } } | \
                  ForEach-Object { (Get-MpThreat -ThreatID $_.ThreatID -ErrorAction SilentlyContinue).ThreatName }) -join '|'",
                &[("GL_PATH", path.as_str())],
            );
            let threats: Vec<&str> = names
                .split('|')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            return serde_json::json!({ "ok": true, "infected": true, "threats": threats });
        }
        serde_json::json!({
            "ok": false,
            "error": format!("Defender engine returned code {} — {}", code,
                String::from_utf8_lossy(&out.stdout).trim())
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// Async + spawn_blocking: this spawns PowerShell (Authenticode) and a VT HTTP
// lookup, which would freeze the window for seconds on the main thread.
#[tauri::command]
pub async fn scan_file(path: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || scan_file_sync(path))
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

fn scan_file_sync(path: String) -> serde_json::Value {
    let p = std::path::Path::new(&path);
    if !p.exists() {
        return serde_json::json!({ "ok": false, "error": "File not found" });
    }
    let meta = std::fs::metadata(&path).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);

    // SHA256 hash (native)
    let hash = sha256_file(&path).unwrap_or_default();

    // Authenticode signature via hidden PS — one spawn for status + signer. The
    // path is passed as $env:GL_PATH (never spliced into script text: PowerShell
    // treats curly quotes as quotes too, so escaping alone isn't enough) and read
    // with -LiteralPath so `setup[1].exe` isn't wildcard-expanded.
    let (sig_out, _, _) = ps_env(
        "$s = Get-AuthenticodeSignature -LiteralPath $env:GL_PATH; \
         \"$($s.Status)\"; \"$($s.SignerCertificate.Subject)\"",
        &[("GL_PATH", path.as_str())],
    );
    let mut sig_lines = sig_out.lines();
    let sig_status = sig_lines.next().unwrap_or("").trim().to_string();
    let signer = sig_lines.next().unwrap_or("").trim().to_string();

    // Entropy (packing indicator)
    let entropy = file_entropy(&path);

    // PE check — read first 2 bytes for MZ header
    let is_pe = read_mz_header(&path);

    let signed = sig_status.to_lowercase() == "valid";
    let signer_lc = signer.to_lowercase();
    let trusted_signer = signed && TRUSTED_SIGNERS.iter().any(|s| signer_lc.contains(s));
    let whitelisted = !hash.is_empty()
        && WHITELISTED_HASHES
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&hash));

    // VirusTotal hash reputation lookup (free tier: 4 req/min)
    let vt = vt_lookup(&hash);

    // ── Weighted risk scoring (can go negative) ───────────────
    let mut risk: i32 = 0;
    let mut findings: Vec<String> = vec![];

    if entropy > 5.50 {
        risk += 30;
        findings.push(format!(
            "High entropy ({:.2}) — likely packed/encrypted",
            entropy
        ));
    }
    if is_pe {
        risk += 5;
        findings.push("PE executable".into());
    }
    if signed {
        risk -= 40;
        findings.push("Valid digital signature".into());
        if trusted_signer {
            risk -= 20;
            findings.push("Signed by a trusted publisher".into());
        }
    } else {
        findings.push(format!(
            "No valid Authenticode signature (status: {})",
            if sig_status.is_empty() {
                "unknown"
            } else {
                &sig_status
            }
        ));
    }
    if whitelisted {
        risk -= 100;
        findings.push("Hash is on the trusted whitelist".into());
    }

    // VirusTotal: malicious detections are a strong positive signal of risk
    let mut vt_malicious = 0u32;
    let mut vt_total = 0u32;
    let vt_status = match &vt {
        VtResult::Found {
            malicious,
            suspicious,
            total,
        } => {
            vt_malicious = malicious + suspicious;
            vt_total = *total;
            if vt_malicious > 0 {
                risk += 60 + (vt_malicious as i32 * 5);
                findings.push(format!(
                    "VirusTotal: {}/{} engines flagged this file",
                    vt_malicious, vt_total
                ));
            } else {
                risk -= 10;
                findings.push(format!("VirusTotal: clean ({} engines)", vt_total));
            }
            "found"
        }
        VtResult::NotFound => {
            findings.push("VirusTotal: hash not previously seen".into());
            "unknown"
        }
        VtResult::RateLimited => {
            findings.push("VirusTotal: rate limit reached (4/min) — try again shortly".into());
            "rate_limited"
        }
        VtResult::Unavailable => "unavailable",
    };

    // Thresholds: <21 LOW/safe · 21–50 MEDIUM · 51+ HIGH
    let risk_label = if risk >= 51 {
        "HIGH"
    } else if risk >= 21 {
        "MEDIUM"
    } else {
        "LOW"
    };
    let display_risk = risk.clamp(0, 100);

    serde_json::json!({
        "ok": true,
        "path": path,
        "size": size,
        "sha256": hash,
        "signature": sig_status,
        "signer": signer,
        "signed": signed,
        "trusted_signer": trusted_signer,
        "whitelisted": whitelisted,
        "entropy": (entropy * 100.0).round() / 100.0,
        "is_pe": is_pe,
        "risk_raw": risk,
        "risk": display_risk,
        "risk_label": risk_label,
        "vt_status": vt_status,
        "vt_malicious": vt_malicious,
        "vt_total": vt_total,
        "findings": findings
    })
}

pub enum VtResult {
    Found {
        malicious: u32,
        suspicious: u32,
        total: u32,
    },
    NotFound,
    RateLimited,
    Unavailable,
}

// Extract (malicious, suspicious, harmless, undetected) from a VT stats object.
fn vt_stats(stats: &serde_json::Value) -> (u32, u32, u32, u32) {
    let g = |k: &str| stats[k].as_u64().unwrap_or(0) as u32;
    (
        g("malicious"),
        g("suspicious"),
        g("harmless"),
        g("undetected"),
    )
}

// Simple in-process throttle: VirusTotal free tier allows 4 requests / minute.
static VT_CALLS: Lazy<Mutex<Vec<std::time::Instant>>> = Lazy::new(|| Mutex::new(Vec::new()));

// Consume one token from the shared 4-per-60s budget. Returns false if spent.
fn vt_take_token() -> bool {
    let mut calls = VT_CALLS.lock().unwrap();
    let now = std::time::Instant::now();
    calls.retain(|t| now.duration_since(*t).as_secs() < 60);
    if calls.len() >= 4 {
        return false;
    }
    calls.push(now);
    true
}

pub fn vt_lookup(hash: &str) -> VtResult {
    let key = match vt_api_key() {
        Some(k) => k,
        None => return VtResult::Unavailable,
    };
    if hash.is_empty() {
        return VtResult::Unavailable;
    }
    if !vt_take_token() {
        return VtResult::RateLimited;
    }

    let url = format!("https://www.virustotal.com/api/v3/files/{}", hash);
    let resp = ureq::get(&url)
        .set("x-apikey", &key)
        .timeout(std::time::Duration::from_secs(15))
        .call();

    match resp {
        Ok(r) => {
            let json: serde_json::Value = match r.into_json() {
                Ok(j) => j,
                Err(_) => return VtResult::Unavailable,
            };
            let (malicious, suspicious, harmless, undetected) =
                vt_stats(&json["data"]["attributes"]["last_analysis_stats"]);
            let total = malicious + suspicious + harmless + undetected;
            VtResult::Found {
                malicious,
                suspicious,
                total,
            }
        }
        Err(ureq::Error::Status(404, _)) => VtResult::NotFound,
        Err(ureq::Error::Status(429, _)) => VtResult::RateLimited,
        Err(_) => VtResult::Unavailable,
    }
}

// VirusTotal v3 URL reputation scan. Uses the user's bring-your-own-key from
// Windows Credential Manager (never exposed to the frontend). Submits the URL,
// then polls the analysis until completed.
#[tauri::command]
pub async fn scan_url(url: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
    let key = match vt_api_key() {
        Some(k) => k,
        None => {
            return serde_json::json!({ "ok": false, "status": "unavailable",
                "error": "URL scanner is offline — add your VirusTotal API key in Security settings." })
        }
    };
    // Strict validation — must be a clean http(s) URL with no whitespace/control chars.
    let valid = (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    if !valid {
        return serde_json::json!({ "ok": false, "status": "error",
            "error": "Invalid URL — must start with http:// or https://" });
    }

    if !vt_take_token() {
        return serde_json::json!({ "ok": false, "status": "rate_limited",
            "error": "VirusTotal free-tier limit (4/min) reached — try again shortly" });
    }

    // 1) Submit the URL for analysis.
    let submit = ureq::post("https://www.virustotal.com/api/v3/urls")
        .set("x-apikey", &key)
        .timeout(std::time::Duration::from_secs(20))
        .send_form(&[("url", url.as_str())]);

    let analysis_id = match submit {
        Ok(r) => match r.into_json::<serde_json::Value>() {
            Ok(j) => j["data"]["id"].as_str().map(|s| s.to_string()),
            Err(_) => None,
        },
        Err(ureq::Error::Status(401, _)) => {
            return serde_json::json!({ "ok": false, "status": "error",
                "error": "Scanner authentication failed" });
        }
        Err(ureq::Error::Status(429, _)) => {
            return serde_json::json!({ "ok": false, "status": "rate_limited",
                "error": "VirusTotal returned HTTP 429 (quota exceeded)" });
        }
        Err(e) => {
            return serde_json::json!({ "ok": false, "status": "error",
                "error": format!("Network error: {}", e) });
        }
    };
    let id = match analysis_id {
        Some(i) => i,
        None => {
            return serde_json::json!({ "ok": false, "status": "error",
            "error": "Unexpected VirusTotal response" })
        }
    };

    // 2) Poll the analysis until completed (cap polls to respect the budget).
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_secs(3));
        if !vt_take_token() {
            break;
        }
        let report = ureq::get(&format!(
            "https://www.virustotal.com/api/v3/analyses/{}",
            id
        ))
        .set("x-apikey", &key)
        .timeout(std::time::Duration::from_secs(20))
        .call();
        if let Ok(r) = report {
            if let Ok(j) = r.into_json::<serde_json::Value>() {
                let attr = &j["data"]["attributes"];
                if attr["status"].as_str() == Some("completed") {
                    let (malicious, suspicious, harmless, undetected) = vt_stats(&attr["stats"]);
                    let verdict = if malicious > 0 {
                        "MALICIOUS"
                    } else if suspicious > 0 {
                        "SUSPICIOUS"
                    } else {
                        "CLEAN"
                    };
                    return serde_json::json!({
                        "ok": true, "status": "completed", "url": url, "verdict": verdict,
                        "malicious": malicious, "suspicious": suspicious,
                        "harmless": harmless, "undetected": undetected
                    });
                }
            }
        }
    }
    serde_json::json!({ "ok": true, "status": "queued", "url": url,
        "error": "Analysis queued at VirusTotal — re-scan in a moment for the verdict" })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "status": "error", "error": e.to_string() }))
}

fn sha256_file(path: &str) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(format!("{:x}", hasher.finalize()))
}

fn file_entropy(path: &str) -> f64 {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return 0.0,
    };
    let mut counts = [0u64; 256];
    let mut total = 0u64;
    let mut buf = [0u8; 8192];
    // Sample up to ~1MB for speed
    let mut read_total = 0u64;
    while let Ok(n) = file.read(&mut buf) {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            counts[b as usize] += 1;
            total += 1;
        }
        read_total += n as u64;
        if read_total > 1_000_000 {
            break;
        }
    }
    if total == 0 {
        return 0.0;
    }
    let mut entropy = 0.0;
    for &c in &counts {
        if c > 0 {
            let prob = c as f64 / total as f64;
            entropy -= prob * prob.log2();
        }
    }
    entropy
}

fn read_mz_header(path: &str) -> bool {
    use std::io::Read;
    if let Ok(mut f) = std::fs::File::open(path) {
        let mut sig = [0u8; 2];
        if f.read_exact(&mut sig).is_ok() {
            return sig == [0x4D, 0x5A]; // "MZ"
        }
    }
    false
}
