// ════════════════════════════════════════════════════════════
// EXE/MSI INTERCEPTOR — in-process notify watcher + WinVerifyTrust + TOCTOU lock
// ════════════════════════════════════════════════════════════
// Replaces the legacy PowerShell scheduled-task watcher: no persistent external
// process, no script on disk, no Register-WmiEvent. A `notify` (ReadDirectory-
// ChangesW) watcher on Downloads + Desktop catches new .exe/.msi files, locks
// each one against modification, validates its Authenticode signature natively,
// and streams a verdict to the UI as a `security_event`.
use crate::scanner::{vt_lookup, VtResult};
use crate::util::ps;
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use tauri::Emitter;

// Live watcher handle; Some(_) while armed. Dropping it tears down the
// underlying directory subscriptions.
static INTERCEPTOR: Lazy<Mutex<Option<notify::RecommendedWatcher>>> =
    Lazy::new(|| Mutex::new(None));

// ReadDirectoryChangesW fires Create + several Modify/Rename events for a
// single download — analyze each path at most once per window.
static INTERCEPT_SEEN: Lazy<Mutex<std::collections::HashMap<(std::path::PathBuf, u64), std::time::Instant>>> =
    Lazy::new(|| Mutex::new(std::collections::HashMap::new()));

const INTERCEPT_DEBOUNCE_SECS: u64 = 20;

// Bounded analysis queue. A flood of dropped binaries must never spawn unbounded
// threads — each analysis does up to 30s of lock retries plus a VirusTotal lookup.
// A fixed pool of workers drains a bounded channel; when the queue is full the
// surplus is dropped (the seen-map debounce above already collapses duplicates,
// so this only sheds genuine floods). The lock is held only for the blocking
// recv, never during analysis, so the workers process files concurrently.
type InterceptJob = (tauri::AppHandle, std::path::PathBuf);
const INTERCEPT_WORKERS: usize = 2;
const INTERCEPT_QUEUE_CAP: usize = 64;
static INTERCEPT_POOL: Lazy<std::sync::mpsc::SyncSender<InterceptJob>> = Lazy::new(|| {
    let (tx, rx) = std::sync::mpsc::sync_channel::<InterceptJob>(INTERCEPT_QUEUE_CAP);
    let rx = std::sync::Arc::new(Mutex::new(rx));
    for _ in 0..INTERCEPT_WORKERS {
        let rx = rx.clone();
        std::thread::spawn(move || loop {
            let job = { rx.lock().unwrap().recv() };
            match job {
                Ok((app, path)) => intercept_analyze(app, path),
                Err(_) => break, // all senders dropped — process is shutting down
            }
        });
    }
    tx
});

// Hash cache keyed on (path, mtime, size): a byte-identical file that re-appears
// (re-saved, copied back, an AV touch) is NOT re-hashed, re-verified, or re-sent
// to VirusTotal, and emits no duplicate verdict. A changed mtime or size
// invalidates the entry and forces a fresh analysis.
// (path, mtime-secs, size) — see file_identity for the (mtime,size) discriminator.
type HashKey = (std::path::PathBuf, u64, u64);
static HASH_CACHE: Lazy<Mutex<std::collections::HashMap<HashKey, String>>> =
    Lazy::new(|| Mutex::new(std::collections::HashMap::new()));
const HASH_CACHE_MAX: usize = 512;

// (mtime-secs, size) identity of a locked file — the hash-cache discriminator.
fn file_identity(file: &std::fs::File) -> (u64, u64) {
    let meta = file.metadata().ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (mtime, size)
}

pub fn emit_security_event(app: &tauri::AppHandle, action: &str, detail: &str, level: &str) {
    let _ = app.emit(
        "security_event",
        serde_json::json!({ "action": action, "detail": detail, "level": level }),
    );
}

// Directories the interceptor guards — where browsers drop new binaries.
fn watch_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        for sub in ["Downloads", "Desktop"] {
            let d = std::path::Path::new(&profile).join(sub);
            if d.is_dir() {
                dirs.push(d);
            }
        }
    }
    dirs
}

// TOCTOU guard: open with FILE_SHARE_READ only, so no other process can write,
// rename, or delete the file while we hold the handle — the bytes we hash and
// the bytes WinVerifyTrust validates are the bytes that stay on disk after the
// verdict. Retries while the browser still holds its own write handle finishing
// the download; bails if the file disappears (e.g. a .crdownload swap).
fn lock_deny_write(path: &std::path::Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    for _ in 0..30 {
        match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
        {
            Ok(f) => return Some(f),
            Err(_) => {
                if !path.exists() {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(1000));
            }
        }
    }
    None
}

// SHA256 + entropy (first 1MB, same budget as file_entropy) + MZ header in one
// streaming pass over the LOCKED handle — never re-opens by path.
fn analyze_locked(file: &mut std::fs::File) -> (String, f64, bool, u64) {
    use std::io::{Read, Seek};
    let _ = file.seek(std::io::SeekFrom::Start(0));
    let mut hasher = Sha256::new();
    let mut counts = [0u64; 256];
    let mut entropy_seen = 0usize;
    let mut first2 = [0u8; 2];
    let mut got = 0usize;
    let mut total = 0u64;
    let mut buf = [0u8; 65536];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        hasher.update(&buf[..n]);
        while got < 2 && got < n {
            first2[got] = buf[got];
            got += 1;
        }
        if entropy_seen < 1_000_000 {
            let take = n.min(1_000_000 - entropy_seen);
            for &b in &buf[..take] {
                counts[b as usize] += 1;
            }
            entropy_seen += take;
        }
        total += n as u64;
    }
    let mut entropy = 0.0;
    if entropy_seen > 0 {
        for &c in &counts {
            if c > 0 {
                let prob = c as f64 / entropy_seen as f64;
                entropy -= prob * prob.log2();
            }
        }
    }
    let is_pe = got == 2 && first2 == [0x4D, 0x5A];
    (format!("{:x}", hasher.finalize()), entropy, is_pe, total)
}

enum SigVerdict {
    Valid,
    Unsigned,
    NotSignable, // SIP can't parse it — malformed/truncated PE or unknown format
    Tampered,
    Untrusted(&'static str),
    Failed(String),
}

// Native Authenticode validation via WinVerifyTrust on the locked handle.
// WTD_UI_NONE + no online revocation fetch: fast and offline-safe.
fn verify_authenticode(path: &std::path::Path, file: &std::fs::File) -> SigVerdict {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOKED, CERT_E_UNTRUSTEDROOT, HANDLE, HWND,
        TRUST_E_BAD_DIGEST, TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE,
        TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN, TRUST_E_SUBJECT_NOT_TRUSTED,
    };
    use windows::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        // The locked handle — WinVerifyTrust reads the same bytes we hashed.
        hFile: HANDLE(file.as_raw_handle()),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &file_info as *const _ as *mut _ },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let hwnd = HWND(std::ptr::null_mut());
    let status = unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };
    // Always release the provider's verification state.
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };

    let hr = windows::core::HRESULT(status);
    if hr.is_ok() {
        SigVerdict::Valid
    } else if hr == TRUST_E_NOSIGNATURE {
        SigVerdict::Unsigned
    } else if hr == TRUST_E_SUBJECT_FORM_UNKNOWN || hr == TRUST_E_PROVIDER_UNKNOWN {
        SigVerdict::NotSignable
    } else if hr == TRUST_E_BAD_DIGEST {
        SigVerdict::Tampered
    } else if hr == TRUST_E_EXPLICIT_DISTRUST || hr == CERT_E_REVOKED {
        SigVerdict::Untrusted("certificate revoked/distrusted")
    } else if hr == CERT_E_UNTRUSTEDROOT || hr == CERT_E_CHAINING {
        SigVerdict::Untrusted("self-signed or untrusted certificate chain")
    } else if hr == CERT_E_EXPIRED {
        SigVerdict::Untrusted("expired certificate")
    } else if hr == TRUST_E_SUBJECT_NOT_TRUSTED {
        SigVerdict::Untrusted("publisher not trusted")
    } else {
        SigVerdict::Failed(format!("0x{:08X}", status as u32))
    }
}

// Full per-file pipeline, run on its own thread per intercepted binary:
// lock → hash/entropy/PE → WinVerifyTrust → VT hash reputation → emit verdict.
fn intercept_analyze(app: tauri::AppHandle, path: std::path::PathBuf) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let kind = if path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("msi"))
        .unwrap_or(false)
    {
        "MSI"
    } else {
        "EXE"
    };

    let Some(mut file) = lock_deny_write(&path) else {
        if path.exists() {
            emit_security_event(
                &app,
                &format!("{} INTERCEPTED", kind),
                &format!("{} — could not lock for analysis (held open by another process)", name),
                "warn",
            );
        }
        return;
    };

    // (path, mtime, size) cache: a file byte-identical to one we already reported
    // is skipped entirely — no re-hash, no re-verify, no VirusTotal, no duplicate.
    let (mtime, size) = file_identity(&file);
    let cache_key = (path.clone(), mtime, size);
    if HASH_CACHE.lock().unwrap().contains_key(&cache_key) {
        return;
    }

    let (sha256, entropy, is_pe, _size) = analyze_locked(&mut file);
    {
        let mut cache = HASH_CACHE.lock().unwrap();
        if cache.len() >= HASH_CACHE_MAX {
            cache.clear(); // simple bound: cold-start the cache rather than grow unbounded
        }
        cache.insert(cache_key, sha256.clone());
    }
    let sig = verify_authenticode(&path, &file);

    let (sig_txt, mut level) = match &sig {
        SigVerdict::Valid => ("valid signature".to_string(), "ok"),
        SigVerdict::Unsigned => ("UNSIGNED".to_string(), "warn"),
        SigVerdict::NotSignable => (
            "no signature (unrecognized or malformed binary format)".to_string(),
            "warn",
        ),
        SigVerdict::Tampered => ("SIGNATURE DIGEST MISMATCH — file tampered".to_string(), "danger"),
        SigVerdict::Untrusted(why) => (format!("untrusted signature ({})", why), "warn"),
        SigVerdict::Failed(code) => (format!("signature check failed ({})", code), "warn"),
    };
    if matches!(sig, SigVerdict::Untrusted(_)) {
        level = "danger";
    }
    // Hash and signature were taken from the locked bytes; release the lock
    // before the network lookup (up to 15 s) so the browser's final
    // rename/replace of the download isn't refused while we wait on VirusTotal.
    drop(file);

    let mut notes: Vec<String> = Vec::new();
    if entropy > 5.50 && is_pe {
        notes.push(format!("high entropy {:.2} (packed?)", entropy));
    }
    // VT hash reputation (throttled 4/min; the key never leaves Rust).
    match vt_lookup(&sha256) {
        VtResult::Found { malicious, suspicious, total } => {
            let flagged = malicious + suspicious;
            if flagged > 0 {
                level = "danger";
                notes.push(format!("VirusTotal {}/{} engines flagged", flagged, total));
            } else {
                notes.push(format!("VirusTotal clean ({} engines)", total));
            }
        }
        VtResult::NotFound => notes.push("VirusTotal: hash unseen".to_string()),
        VtResult::RateLimited | VtResult::Unavailable => {}
    }

    let short_hash: String = sha256.chars().take(16).collect();
    let mut detail = format!("{} — {}", name, sig_txt);
    if !notes.is_empty() {
        detail.push_str(&format!(" · {}", notes.join(" · ")));
    }
    if !short_hash.is_empty() {
        detail.push_str(&format!(" · sha256 {}…", short_hash));
    }
    emit_security_event(&app, &format!("{} INTERCEPTED", kind), &detail, level);
}

#[tauri::command(async)]
pub fn start_interceptor(app: tauri::AppHandle) -> serde_json::Value {
    use notify::Watcher;
    let mut guard = INTERCEPTOR.lock().unwrap();
    if guard.is_some() {
        return serde_json::json!({ "ok": true, "running": true });
    }
    let dirs = watch_dirs();
    if dirs.is_empty() {
        return serde_json::json!({ "ok": false, "running": false,
            "error": "No Downloads/Desktop folders found for this user" });
    }

    let handler_app = app.clone();
    let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        // Create covers direct drops; Modify(Name) covers the browser's final
        // ".crdownload → .exe" rename.
        let relevant = matches!(
            ev.kind,
            notify::EventKind::Create(_)
                | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
        );
        if !relevant {
            return;
        }
        for p in ev.paths {
            let is_bin = p
                .extension()
                .map(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("msi"))
                .unwrap_or(false);
            if !is_bin || !p.is_file() {
                continue;
            }
            // Browsers (Firefox) drop a 0-byte placeholder at the final path and
            // later rename the finished .part onto it. Analysing the placeholder
            // is meaningless — and debouncing on it used to skip the real file.
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                continue;
            }
            {
                // Debounce on (path, size): duplicate events for the same file
                // collapse, but a different file landing on the same path doesn't.
                let mut seen = INTERCEPT_SEEN.lock().unwrap();
                let now = std::time::Instant::now();
                seen.retain(|_, t| now.duration_since(*t).as_secs() < INTERCEPT_DEBOUNCE_SECS);
                let key = (p.clone(), size);
                if seen.contains_key(&key) {
                    continue;
                }
                seen.insert(key, now);
            }
            // Hand off to the bounded worker pool: lock retries + VT calls must
            // never stall the watcher callback (it runs on notify's event thread).
            // A full queue means a flood is in progress — drop the surplus.
            let app = handler_app.clone();
            let _ = INTERCEPT_POOL.try_send((app, p));
        }
    }) {
        Ok(w) => w,
        Err(e) => {
            return serde_json::json!({ "ok": false, "running": false, "error": e.to_string() })
        }
    };

    let mut watched: Vec<String> = Vec::new();
    for d in &dirs {
        if watcher.watch(d, notify::RecursiveMode::NonRecursive).is_ok() {
            watched.push(d.display().to_string());
        }
    }
    if watched.is_empty() {
        return serde_json::json!({ "ok": false, "running": false,
            "error": "Could not subscribe to any watch folder" });
    }
    *guard = Some(watcher);
    emit_security_event(&app, "INTERCEPTOR ARMED", &format!("watching {}", watched.join(" · ")), "ok");
    serde_json::json!({ "ok": true, "running": true, "watching": watched })
}

#[tauri::command(async)]
pub fn stop_interceptor(app: tauri::AppHandle) -> serde_json::Value {
    let had = INTERCEPTOR.lock().unwrap().take().is_some();
    if had {
        emit_security_event(&app, "INTERCEPTOR DISARMED", "real-time EXE/MSI watch stopped", "info");
    }
    serde_json::json!({ "ok": true, "running": false })
}

#[tauri::command]
pub fn interceptor_status() -> serde_json::Value {
    serde_json::json!({
        "running": INTERCEPTOR.lock().unwrap().is_some(),
        "dirs": watch_dirs().iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
    })
}

// One-time migration: tear down the legacy PowerShell scheduled-task watcher
// (pre-Phase 3 installs) — unregister the task, kill its host, delete the script.
pub fn cleanup_legacy_watcher() {
    std::thread::spawn(|| {
        let legacy = std::path::Path::new("C:\\ProgramData\\GridLock\\watcher.ps1");
        if !legacy.exists() {
            return;
        }
        let _ = ps(
            "Unregister-ScheduledTask -TaskName 'GridLockWatcher' -Confirm:$false -ErrorAction SilentlyContinue; \
             Get-CimInstance Win32_Process -Filter \"Name='powershell.exe'\" | \
             Where-Object { $_.CommandLine -match 'GridLock\\\\watcher\\.ps1' } | \
             ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }",
        );
        let _ = std::fs::remove_file(legacy);
    });
}
