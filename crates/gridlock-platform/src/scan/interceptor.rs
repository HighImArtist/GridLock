//! EXE Interceptor (ported from the legacy `interceptor.rs`). Watches the
//! Downloads folder (with folders extracted into it) and the Desktop for new
//! files that can run code, judges each one with the layered verdict and
//! removes what's dangerous.
//!
//! Like the legacy app, a `notify` watcher (ReadDirectoryChangesW on Windows,
//! inotify on Linux) reports changes as they happen; each one triggers a quick
//! re-scan of the folders. A file is analysed once its size and time have been
//! stable for one check (half a second after a change), which also skips
//! browsers' half-written downloads. A two-second poll stays underneath, so a
//! watcher that can't start (or misses an event) never leaves a file
//! unchecked. Analysis runs on a fixed pool of two workers behind a bounded
//! queue, so a flood of files can never spawn unbounded work.

use super::verdict::{Engine, Level, Verdict};
use crate::Platform;
use gridlock_core::protocol::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_secs(2);
/// After a change event: wait this long, then check again until stable.
const SETTLE: Duration = Duration::from_millis(500);
const WORKERS: usize = 2;
const QUEUE_CAP: usize = 64;
const MAX_ENTRIES: usize = 20_000;
const MAX_EVENTS: usize = 200;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// Quarantine files an antivirus engine (or VirusTotal) calls malicious.
    pub quarantine_malicious: bool,
    /// Strict mode: also quarantine Suspicious files (restorable).
    pub quarantine_suspicious: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { quarantine_malicious: true, quarantine_suspicious: false }
    }
}

/// One thing the interceptor did, for the UI's event list.
#[derive(Serialize, Clone, Debug)]
pub struct Event {
    pub when: u64,
    pub action: String,
    pub detail: String,
    /// ok | info | warn | danger
    pub level: &'static str,
    pub outcome: &'static str,
    pub verdict: Option<Verdict>,
}

struct Running {
    stop: Arc<AtomicBool>,
    dirs: Vec<PathBuf>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static EVENTS: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());
static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn push(e: Event) {
    let mut q = lock(&EVENTS);
    q.push_back(e);
    while q.len() > MAX_EVENTS {
        q.pop_front();
    }
}

fn note(action: &str, detail: String, level: &'static str) {
    push(Event { when: now(), action: action.into(), detail, level, outcome: "none", verdict: None });
}

/// Log a manual scan the way the legacy UI did ("FILE SCAN").
pub fn note_scan(v: &Value) {
    let name = v["name"].as_str().unwrap_or("file");
    if v["ok"].as_bool() != Some(true) {
        note("FILE SCAN", format!("scan failed: {}", v["error"].as_str().unwrap_or("unknown error")), "warn");
        return;
    }
    let level = v["level"].as_str().unwrap_or("clean");
    let tone = match level {
        "clean" => "ok",
        "caution" => "warn",
        _ => "danger",
    };
    note("FILE SCAN", format!("{name} — {}", level.to_uppercase()), tone);
}

/// Events since the last call (the UI drains them every frame).
pub fn drain() -> Vec<Event> {
    lock(&EVENTS).drain(..).collect()
}

// ── Folders ──────────────────────────────────────────────────

/// Where browsers drop new files: Downloads and Desktop of this user.
pub fn watch_dirs(p: &Platform) -> Vec<PathBuf> {
    if p.is_simulated() {
        return ["Downloads", "Desktop"].iter().map(|d| p.root().join("home").join(d)).filter(|d| d.is_dir()).collect();
    }
    #[cfg(windows)]
    let dirs = [&::windows::Win32::UI::Shell::FOLDERID_Downloads, &::windows::Win32::UI::Shell::FOLDERID_Desktop]
        .iter()
        .filter_map(|id| crate::windows::known_folder(id))
        .collect::<Vec<_>>();
    #[cfg(not(windows))]
    let dirs = {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
        let cfg = crate::user_config_dir().and_then(|c| c.parent().map(|p| p.join("user-dirs.dirs")));
        let text = cfg.and_then(|c| std::fs::read_to_string(c).ok()).unwrap_or_default();
        home.map(|h| {
            [("XDG_DOWNLOAD_DIR", "Downloads"), ("XDG_DESKTOP_DIR", "Desktop")]
                .iter()
                .map(|(k, d)| xdg_user_dir(&text, k, &h).unwrap_or_else(|| h.join(d)))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let mut out: Vec<PathBuf> = dirs.into_iter().filter(|d| d.is_dir()).collect();
    out.dedup();
    out
}

/// `XDG_DOWNLOAD_DIR="$HOME/Downloads"` from user-dirs.dirs. Only `$HOME/…`
/// or absolute values are accepted; `$HOME` alone means "disabled".
pub fn xdg_user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with(key) && l[key.len()..].trim_start().starts_with('='))?;
    let v = line.split_once('=')?.1.trim().trim_matches('"');
    let p = if let Some(rest) = v.strip_prefix("$HOME/") {
        home.join(rest)
    } else if v.starts_with('/') {
        PathBuf::from(v)
    } else {
        return None;
    };
    (p != home && !p.components().any(|c| c == std::path::Component::ParentDir)).then_some(p)
}

/// Files the interceptor cares about. Deeper than the watched folder itself
/// means extracted from an archive: libraries there come by the hundred with
/// every mod, so only what runs is watched.
pub fn watched(path: &Path, top_level: bool) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext.is_empty() {
        // Linux programs often have no extension; checked by magic later.
        return cfg!(not(windows));
    }
    super::verdict::WATCHED_EXTS.contains(&ext.as_str()) && (top_level || !matches!(ext.as_str(), "dll" | "sys" | "ocx" | "cab"))
}

/// Extension-less files are only programs if they start like one.
fn looks_runnable(path: &Path) -> bool {
    if path.extension().is_some() {
        return true;
    }
    let mut head = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok()
        && (head == *b"\x7fELF" || head.starts_with(b"#!"))
}

/// Walk `dir` without following links, skipping hidden folders, at most
/// `depth` levels and `MAX_ENTRIES` entries.
pub fn walk(dir: &Path, depth: usize, f: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((d, level)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return;
            }
            let path = e.path();
            let Ok(m) = std::fs::symlink_metadata(&path) else { continue };
            if m.is_dir() {
                let hidden = e.file_name().to_string_lossy().starts_with('.');
                if level + 1 < depth && !hidden {
                    stack.push((path, level + 1));
                }
            } else if m.is_file() && m.len() > 0 {
                f(&path, &m);
            }
        }
    }
}

type Snapshot = HashMap<PathBuf, (u64, SystemTime)>;

fn snapshot(dirs: &[PathBuf]) -> Snapshot {
    let mut s = Snapshot::new();
    for (i, d) in dirs.iter().enumerate() {
        // Downloads (first) recursively; Desktop flat.
        let depth = if i == 0 { 4 } else { 1 };
        walk(d, depth, &mut |p, m| {
            let top = dirs.iter().any(|d| p.parent() == Some(d.as_path()));
            if watched(p, top) {
                s.insert(p.to_path_buf(), (m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
            }
        });
    }
    s
}

/// A change watcher on the watched folders (Downloads recursively, the
/// Desktop flat) that sends a wake-up per event. None when the OS refuses
/// (for example, inotify's watch limit is reached): polling then carries on.
fn change_watcher(dirs: &[PathBuf], wake: std::sync::mpsc::Sender<()>) -> Option<notify::RecommendedWatcher> {
    use notify::{RecursiveMode, Watcher};
    let mut w = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        if ev.is_ok() {
            let _ = wake.send(());
        }
    })
    .ok()?;
    let mut any = false;
    for (i, d) in dirs.iter().enumerate() {
        let mode = if i == 0 { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        any |= w.watch(d, mode).is_ok();
    }
    any.then_some(w)
}

/// One poll: files that are new or changed since `known` and have been
/// stable since the previous poll (`pending`). Updates both maps.
pub fn diff(known: &mut Snapshot, pending: &mut Snapshot, now: Snapshot) -> Vec<PathBuf> {
    let mut ready = Vec::new();
    for (path, id) in &now {
        if known.get(path) == Some(id) {
            continue;
        }
        if pending.get(path) == Some(id) {
            pending.remove(path);
            known.insert(path.clone(), *id);
            ready.push(path.clone());
        } else {
            pending.insert(path.clone(), *id);
        }
    }
    known.retain(|p, _| now.contains_key(p));
    pending.retain(|p, _| now.contains_key(p));
    ready.sort();
    ready
}

// ── Settings ─────────────────────────────────────────────────

fn config_path(p: &Platform) -> Option<PathBuf> {
    if p.is_simulated() {
        return Some(p.root().join("interceptor.json"));
    }
    crate::user_config_dir().map(|d| d.join("interceptor.json"))
}

pub fn config(p: &Platform) -> Config {
    if let Some(c) = *lock(&CONFIG) {
        return c;
    }
    let c = config_path(p).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    *lock(&CONFIG) = Some(c);
    c
}

pub fn set_config(p: &Platform, c: Config) -> Response {
    *lock(&CONFIG) = Some(c);
    let saved = config_path(p).is_some_and(|f| {
        f.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
            && serde_json::to_vec_pretty(&c).is_ok_and(|b| std::fs::write(f, b).is_ok())
    });
    if saved { Response::ok("Interceptor settings saved", Value::Null) } else { Response::err("Settings apply now but couldn't be saved") }
}

// ── Running ──────────────────────────────────────────────────

pub fn status(p: &Platform) -> Value {
    let r = lock(&RUNNING);
    let dirs: Vec<String> = match &*r {
        Some(run) => run.dirs.iter().map(|d| d.display().to_string()).collect(),
        None => watch_dirs(p).iter().map(|d| d.display().to_string()).collect(),
    };
    json!({ "ok": true, "running": r.is_some(), "dirs": dirs, "config": config(p) })
}

pub fn is_running() -> bool {
    lock(&RUNNING).is_some()
}

/// Files the watcher has handed to analysis (tests time the watcher with it,
/// apart from how long the scan engines then take).
#[cfg(test)]
static HANDED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn start(p: Arc<Platform>) -> Response {
    let mut r = lock(&RUNNING);
    if r.is_some() {
        return Response::ok("The interceptor is already armed", Value::Null);
    }
    let dirs = watch_dirs(&p);
    if dirs.is_empty() {
        return Response::err("No Downloads or Desktop folder found for this user");
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::sync_channel::<PathBuf>(QUEUE_CAP);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..WORKERS {
        let (rx, p, dirs) = (rx.clone(), p.clone(), dirs.clone());
        std::thread::spawn(move || {
            loop {
                let job = lock(&rx).recv();
                match job {
                    Ok(path) => analyze(&p, &path, &dirs),
                    Err(_) => break, // poller gone: disarmed
                }
            }
        });
    }
    let (stop2, dirs2) = (stop.clone(), dirs.clone());
    std::thread::spawn(move || {
        let (wake_tx, wake) = std::sync::mpsc::channel::<()>();
        // Kept alive for the thread's lifetime; dropping it stops the watch.
        let _watcher = change_watcher(&dirs2, wake_tx);
        let mut known = snapshot(&dirs2);
        let mut pending = Snapshot::new();
        while !stop2.load(Ordering::Relaxed) {
            // A file still settling is checked again soon; otherwise wait for
            // a change event, or the poll interval at the latest.
            let wait = if pending.is_empty() { POLL } else { SETTLE };
            match wake.recv_timeout(wait) {
                Ok(()) => {
                    std::thread::sleep(SETTLE);
                    while wake.try_recv().is_ok() {}
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                // No watcher: plain polling.
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(wait),
            }
            if stop2.load(Ordering::Relaxed) {
                break;
            }
            for path in diff(&mut known, &mut pending, snapshot(&dirs2)) {
                if looks_runnable(&path) {
                    #[cfg(test)]
                    HANDED.fetch_add(1, Ordering::Relaxed);
                    // A full queue means a flood: drop the surplus.
                    let _ = tx.try_send(path);
                }
            }
        }
    });
    let shown: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    note("INTERCEPTOR ARMED", format!("watching {}", shown.join(" · ")), "ok");
    *r = Some(Running { stop, dirs });
    Response::ok("Interceptor armed", json!({ "dirs": shown }))
}

pub fn stop() -> Response {
    if let Some(run) = lock(&RUNNING).take() {
        run.stop.store(true, Ordering::Relaxed);
        note("INTERCEPTOR DISARMED", "real-time download watch stopped".into(), "info");
    }
    Response::ok("Interceptor disarmed", Value::Null)
}

/// Lock → verdict → act → tell the UI. Malicious files are removed (by the
/// engine first on Windows, else GridLock's quarantine); Suspicious ones only
/// in strict mode, otherwise the user sees the reasons and decides.
fn analyze(p: &Platform, path: &Path, dirs: &[PathBuf]) {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let action = format!("{} INTERCEPTED", if ext.is_empty() { "FILE".to_string() } else { ext });
    let in_downloads = dirs.iter().any(|d| path.starts_with(d));
    let v = match super::inspect(p, path, in_downloads, None, 30, false) {
        Ok(v) => v,
        Err(e) => {
            if path.exists() {
                note(&action, format!("{name} — could not analyse: {e}"), "warn");
            } else {
                note(&action, format!("{name} — removed before analysis (antivirus or the browser)"), "info");
            }
            return;
        }
    };
    let cfg = config(p);
    let summary: String =
        v.reasons.iter().filter(|r| r.tone == "bad" || r.tone == "warn").map(|r| r.text.as_str()).take(3).collect::<Vec<_>>().join(" · ");
    let wants_removal = match v.level {
        Level::Malicious => cfg.quarantine_malicious,
        Level::Suspicious => cfg.quarantine_suspicious,
        _ => false,
    };
    let mut outcome = "kept";
    if wants_removal {
        let engine_hit = matches!(v.defender, Engine::Detected { .. });
        if engine_hit && super::engine::av_remediate(path) {
            outcome = "removed_by_engine";
        } else {
            outcome = match super::quarantine::quarantine(p, path, v.level.as_str(), &summary) {
                Ok(_) => "quarantined",
                Err(_) => "quarantine_failed",
            };
        }
    }
    let level = match v.level {
        Level::Malicious | Level::Suspicious => "danger",
        Level::Caution => "warn",
        Level::Clean => "ok",
    };
    let what = match outcome {
        "removed_by_engine" => format!(" — removed by {}", v.engine_name),
        "quarantined" => " — moved to GridLock quarantine".into(),
        "quarantine_failed" => " — COULD NOT QUARANTINE".into(),
        _ => String::new(),
    };
    let mut detail = format!("{name} — {}{what}", v.level.as_str().to_uppercase());
    if !summary.is_empty() {
        detail.push_str(&format!(" · {summary}"));
    } else if let Some(r) = v.reasons.first() {
        detail.push_str(&format!(" · {}", r.text));
    }
    let short: String = v.sha256.chars().take(16).collect();
    if !short.is_empty() {
        detail.push_str(&format!(" · sha256 {short}…"));
    }
    push(Event { when: now(), action, detail, level, outcome, verdict: Some(v) });
}

#[cfg(test)]
mod tests {
    use super::*;

    // The event list, settings and armed state are process-wide.
    static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn user_dirs_parse_safely() {
        let home = Path::new("/home/u");
        let t = "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_DESKTOP_DIR=\"$HOME\"\nXDG_X_DIR=\"/data/x\"\nXDG_Y_DIR=\"$HOME/../etc\"\n";
        assert_eq!(xdg_user_dir(t, "XDG_DOWNLOAD_DIR", home), Some(PathBuf::from("/home/u/Downloads")));
        assert_eq!(xdg_user_dir(t, "XDG_DESKTOP_DIR", home), None);
        assert_eq!(xdg_user_dir(t, "XDG_X_DIR", home), Some(PathBuf::from("/data/x")));
        assert_eq!(xdg_user_dir(t, "XDG_Y_DIR", home), None);
        assert_eq!(xdg_user_dir(t, "XDG_MUSIC_DIR", home), None);
    }

    #[test]
    fn files_are_analysed_once_when_stable() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let t1 = t0 + Duration::from_secs(1);
        let a = PathBuf::from("/d/a.exe");
        let mut known = Snapshot::from([(PathBuf::from("/d/old.exe"), (5, t0))]);
        let mut pending = Snapshot::new();
        let snap = |v: &[(&PathBuf, u64, SystemTime)]| -> Snapshot {
            let mut s = Snapshot::from([(PathBuf::from("/d/old.exe"), (5, t0))]);
            for (p, n, t) in v {
                s.insert((*p).clone(), (*n, *t));
            }
            s
        };
        // Appears while still growing: wait.
        assert!(diff(&mut known, &mut pending, snap(&[(&a, 10, t0)])).is_empty());
        assert!(diff(&mut known, &mut pending, snap(&[(&a, 20, t1)])).is_empty());
        // Stable for one poll: analysed once.
        assert_eq!(diff(&mut known, &mut pending, snap(&[(&a, 20, t1)])), vec![a.clone()]);
        assert!(diff(&mut known, &mut pending, snap(&[(&a, 20, t1)])).is_empty());
        // Replaced by a different file at the same path: analysed again.
        assert!(diff(&mut known, &mut pending, snap(&[(&a, 30, t1)])).is_empty());
        assert_eq!(diff(&mut known, &mut pending, snap(&[(&a, 30, t1)])), vec![a.clone()]);
        // Gone: forgotten.
        assert!(diff(&mut known, &mut pending, snap(&[])).is_empty());
        assert!(!known.contains_key(&a));
    }

    #[test]
    fn watched_types() {
        assert!(watched(Path::new("/d/setup.exe"), true));
        assert!(watched(Path::new("/d/x/Tool.AppImage"), false) || cfg!(windows));
        assert!(!watched(Path::new("/d/x/lib.dll"), false));
        assert!(!watched(Path::new("/d/photo.jpg"), true));
    }

    #[test]
    fn interceptor_quarantines_in_simulation() {
        let _serial = lock(&SERIAL);
        let dir = tempfile::tempdir().unwrap();
        let dl = dir.path().join("home/Downloads");
        std::fs::create_dir_all(&dl).unwrap();
        let p = Arc::new(Platform::simulated(dir.path().to_path_buf()));
        assert_eq!(watch_dirs(&p), vec![dl.clone()]);
        assert!(set_config(&p, Config { quarantine_malicious: true, quarantine_suspicious: true }).ok);
        // A disguised program: Suspicious → strict mode quarantines it.
        let f = dl.join("invoice.pdf.exe");
        std::fs::write(&f, b"MZ\0\0 pretend program").unwrap();
        analyze(&p, &f, std::slice::from_ref(&dl));
        let ev = drain();
        let last = ev.last().unwrap();
        assert_eq!(last.outcome, "quarantined", "{last:?}");
        assert!(!f.exists());
        let q = super::super::quarantine::list(&p);
        assert_eq!(q["items"].as_array().unwrap().len(), 1);
        *lock(&CONFIG) = None;
    }

    #[test]
    fn armed_watch_reacts_to_a_new_download_within_a_second_or_so() {
        let _serial = lock(&SERIAL);
        let dir = tempfile::tempdir().unwrap();
        let dl = dir.path().join("home/Downloads");
        std::fs::create_dir_all(&dl).unwrap();
        let p = Arc::new(Platform::simulated(dir.path().to_path_buf()));
        assert!(start(p).ok);
        std::thread::sleep(Duration::from_millis(300));
        drain();
        let handed_before = HANDED.load(Ordering::Relaxed);
        std::fs::write(dl.join("setup.exe"), b"MZ\0\0 pretend program").unwrap();
        // Polling alone needs two 2 s rounds; the change watcher hands the
        // file to analysis well under that.
        let t = std::time::Instant::now();
        let mut handed = false;
        while t.elapsed() < Duration::from_millis(1900) && !handed {
            std::thread::sleep(Duration::from_millis(50));
            handed = HANDED.load(Ordering::Relaxed) > handed_before;
        }
        let hand_off = t.elapsed();
        // The verdict follows once the engines are done; on a real Windows
        // that includes a Defender scan, so it gets its own, longer limit.
        let mut seen = false;
        while t.elapsed() < Duration::from_secs(60) && !seen {
            std::thread::sleep(Duration::from_millis(50));
            seen = drain().iter().any(|e| e.action.ends_with("INTERCEPTED"));
        }
        println!("watcher handed the file over after {hand_off:?}, verdict after {:?}", t.elapsed());
        stop();
        assert!(handed, "the watcher did not hand the download to analysis within 1.9 s");
        assert!(seen, "no verdict within 60 s of the download");
    }
}
