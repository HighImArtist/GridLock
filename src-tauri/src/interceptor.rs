// ════════════════════════════════════════════════════════════
// DOWNLOAD INTERCEPTOR — in-process notify watcher → layered verdict → action
// ════════════════════════════════════════════════════════════
// A `notify` (ReadDirectoryChangesW) watcher on Downloads (including folders
// extracted inside it) and Desktop catches every new file that can run code —
// programs, installers, scripts, shortcuts, disk images, archives. Each one is
// locked against modification, judged by verdict.rs (Defender + AMSI + origin
// + signature + disguise + structure + reputation), and malicious files are
// removed. Verdicts stream to the UI as `intercept_verdict` + `security_event`.
use crate::util::ps;
use once_cell::sync::Lazy;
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

// ── Settings ─────────────────────────────────────────────────
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug)]
pub struct InterceptConfig {
    /// Quarantine files an antivirus engine (or VirusTotal) calls malicious.
    pub quarantine_malicious: bool,
    /// Strict mode: also quarantine Suspicious files (restorable).
    pub quarantine_suspicious: bool,
}

impl Default for InterceptConfig {
    fn default() -> Self {
        Self { quarantine_malicious: true, quarantine_suspicious: false }
    }
}

fn config_path() -> std::path::PathBuf {
    crate::quarantine::store_dir().join("interceptor.json")
}

static CONFIG: Lazy<Mutex<InterceptConfig>> = Lazy::new(|| {
    let c = std::fs::read(config_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    Mutex::new(c)
});

#[tauri::command(async)]
pub fn interceptor_config() -> InterceptConfig {
    *CONFIG.lock().unwrap()
}

#[tauri::command(async)]
pub fn set_interceptor_config(config: InterceptConfig) -> serde_json::Value {
    *CONFIG.lock().unwrap() = config;
    let ok = serde_json::to_vec_pretty(&config)
        .ok()
        .map(|b| std::fs::write(config_path(), b).is_ok())
        .unwrap_or(false);
    serde_json::json!({ "ok": ok })
}

fn downloads_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").map(|p| std::path::Path::new(&p).join("Downloads"))
}

// Full per-file pipeline on a worker: lock → verdict (see verdict.rs) → act →
// tell the UI. Malicious files are removed (Defender first, else GridLock's
// quarantine); Suspicious ones are quarantined only in strict mode — otherwise
// the user gets a prompt with the reasons and decides.
fn intercept_analyze(app: tauri::AppHandle, path: std::path::PathBuf) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let action = format!("{} INTERCEPTED", if ext.is_empty() { "FILE".to_string() } else { ext });

    // (path, mtime, size) cache: a file byte-identical to one we already
    // reported is skipped entirely — no re-scan, no VirusTotal, no duplicate.
    // Recorded only after a successful verdict so a failed attempt can retry.
    let cache_key = std::fs::File::open(&path).ok().map(|f| {
        let (mtime, size) = file_identity(&f);
        (path.clone(), mtime, size)
    });
    if let Some(k) = &cache_key {
        if HASH_CACHE.lock().unwrap().contains_key(k) {
            return;
        }
    }

    let in_downloads = downloads_dir().is_some_and(|d| path.starts_with(&d)) || path.parent().is_some_and(|p| p.ends_with("Desktop"));
    let verdict = match crate::verdict::inspect(&path, in_downloads, |p| crate::verdict::lock_deny_write(p, 30)) {
        Ok(v) => v,
        Err(e) => {
            if path.exists() {
                emit_security_event(&app, &action, &format!("{name} — could not analyse: {e}"), "warn");
            } else {
                emit_security_event(&app, &action, &format!("{name} — removed before analysis (antivirus or the browser)"), "info");
            }
            return;
        }
    };

    if let Some(k) = cache_key {
        let mut cache = HASH_CACHE.lock().unwrap();
        if cache.len() >= HASH_CACHE_MAX {
            cache.clear(); // simple bound: cold-start the cache rather than grow unbounded
        }
        cache.insert(k, verdict.sha256.clone());
    }

    use crate::verdict::{Engine, Level};
    let cfg = *CONFIG.lock().unwrap();
    let mut outcome = "kept";
    let mut location: Option<String> = None;
    let summary: String = verdict
        .reasons
        .iter()
        .filter(|r| r.tone == "bad" || r.tone == "warn")
        .map(|r| r.text.as_str())
        .take(3)
        .collect::<Vec<_>>()
        .join(" · ");
    let wants_removal = match verdict.level {
        Level::Malicious => cfg.quarantine_malicious,
        Level::Suspicious => cfg.quarantine_suspicious,
        _ => false,
    };
    if wants_removal {
        let defender_hit = matches!(verdict.defender, Engine::Detected { .. });
        if defender_hit && crate::verdict::defender_remediate(&path) {
            outcome = "removed_by_defender";
        } else {
            match crate::quarantine::quarantine(&path, &verdict.sha256, verdict.level.as_str(), &summary) {
                Ok(e) => {
                    outcome = "quarantined";
                    location = Some(e.id);
                }
                Err(e) => {
                    outcome = "quarantine_failed";
                    location = Some(e);
                }
            }
        }
    }

    let level = match verdict.level {
        Level::Malicious => "danger",
        Level::Suspicious => "danger",
        Level::Caution => "warn",
        Level::Clean => "ok",
    };
    let what = match outcome {
        "removed_by_defender" => " — removed by Microsoft Defender",
        "quarantined" => " — moved to GridLock quarantine",
        "quarantine_failed" => " — COULD NOT QUARANTINE",
        _ => "",
    };
    let short_hash: String = verdict.sha256.chars().take(16).collect();
    let mut detail = format!("{name} — {}{what}", verdict.level.as_str().to_uppercase());
    if !summary.is_empty() {
        detail.push_str(&format!(" · {summary}"));
    } else if let Some(r) = verdict.reasons.first() {
        detail.push_str(&format!(" · {}", r.text));
    }
    if !short_hash.is_empty() {
        detail.push_str(&format!(" · sha256 {short_hash}…"));
    }
    emit_security_event(&app, &action, &detail, level);

    if verdict.level >= Level::Suspicious {
        // Flash the taskbar button so a minimised GridLock still gets noticed.
        use tauri::Manager;
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
        }
    }
    let _ = app.emit(
        "intercept_verdict",
        serde_json::json!({ "verdict": verdict, "outcome": outcome, "detail": location }),
    );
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
    let dirs_for_cb = dirs.clone();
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
            let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !crate::verdict::WATCHED_EXTS.contains(&ext.as_str()) || !p.is_file() {
                continue;
            }
            // Deeper than the watched folder itself = files extracted from an
            // archive. Libraries there come by the hundred with every game mod;
            // the archive itself was already judged, so only watch what runs.
            let top_level = dirs_for_cb.iter().any(|d| p.parent() == Some(d.as_path()));
            if !top_level && matches!(ext.as_str(), "dll" | "sys" | "ocx" | "cab") {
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
        // Downloads recursively (people extract archives into it); Desktop flat.
        let mode = if downloads_dir().as_deref() == Some(d.as_path()) {
            notify::RecursiveMode::Recursive
        } else {
            notify::RecursiveMode::NonRecursive
        };
        if watcher.watch(d, mode).is_ok() {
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
        emit_security_event(&app, "INTERCEPTOR DISARMED", "real-time download watch stopped", "info");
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
