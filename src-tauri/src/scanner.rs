// ════════════════════════════════════════════════════════════
// FILE SCANNER — signature, hash, entropy, PE inspection + VirusTotal proxy
// ════════════════════════════════════════════════════════════
use once_cell::sync::Lazy;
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

// Known-good SHA256 hashes (lowercase). A match marks the file trusted.
// Extend this list with hashes you have personally verified as trusted.
const WHITELISTED_HASHES: &[&str] = &[];

pub fn is_whitelisted(sha256: &str) -> bool {
    !sha256.is_empty() && WHITELISTED_HASHES.iter().any(|h| h.eq_ignore_ascii_case(sha256))
}

// Async + spawn_blocking: the verdict runs Defender, PowerShell (signer) and a
// VirusTotal lookup, which would freeze the window for seconds on the main thread.
// One layered verdict (see verdict.rs) — the same one the interceptor uses.
#[tauri::command]
pub async fn scan_file(path: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let p = std::path::PathBuf::from(&path);
        match crate::verdict::inspect(&p, false, |p| crate::verdict::lock_deny_write(p, 3)) {
            Ok(v) => serde_json::to_value(v).unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() })),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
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
