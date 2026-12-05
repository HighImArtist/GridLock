//! Before/after FPS proof (legacy `presentmon.rs` + `ProofRun.tsx`): measure
//! a lever instead of trusting it. A gain is only reported when it exceeds
//! the capture's own frame-rate variability.
//!
//! Windows drives Intel's open-source PresentMon console exe (bundled next to
//! GridLock, launched by absolute path, no admin since 2.3.1) for one process
//! and its busiest swapchain. Linux reads MangoHud's frame-time logs: the user
//! starts logging in the game (MangoHud's log key, Shift+F2 by default) and
//! GridLock picks up the CSV it writes to its `output_folder`. Each capture is
//! split into 5-second windows; "improved" needs the change in mean FPS to
//! clear both a 2% floor AND a 95% interval built from that window-to-window
//! variability. One pair of captures is still one sample — the page says so.
//! FPS and frame pacing are not input-to-photon latency. Raw CSVs are kept
//! (last 20) so any result can be re-checked.

use crate::Platform;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ── Stats ────────────────────────────────────────────────────
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CaptureStats {
    pub avg_fps: f64,
    /// 1% low = 1000 / (frametime at the start of the worst 1% of frames).
    /// This is the "1% low FPS" gamers mean — it tracks the stutter spikes,
    /// not a percentile that sits just below them.
    pub p1_low_fps: f64,
    /// 0.1% low = 1000 / (frametime at the start of the worst 0.1% of frames).
    pub p01_low_fps: f64,
    /// mean(GPU-busy ms) / mean(frametime ms) × 100. 0 when not reported.
    pub gpu_busy_pct: f64,
    pub frames: u64,
    /// "gpu" (≥95% GPU busy) | "capped" (VSync/sync interval on) |
    /// "cpu_or_limit" (GPU not saturated: CPU, a frame limiter or another wait)
    /// | "unknown" (no GPU column).
    pub bound: String,
    /// Mean FPS of each 5-second window — the run's own variability.
    #[serde(default)]
    pub window_fps: Vec<f64>,
    /// Dominant PresentMon SyncInterval (0 = no VSync), when reported.
    #[serde(default)]
    pub sync_interval: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CaptureRun {
    pub id: String,
    pub captured_at: u64,
    pub label: String,
    pub process: String,
    pub stats: CaptureStats,
    /// Raw PresentMon CSV kept for re-checking (None on old runs or if moving it failed).
    #[serde(default)]
    pub csv: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Runs {
    runs: Vec<CaptureRun>,
}

// ── Per-lever before/after report (the headline "proof" artifact) ─────
/// Signed deltas (after − baseline) plus percent change, so the UI can show
/// both "+10 fps" and "+8.3%". Percent always uses the baseline as denominator.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LeverDelta {
    pub avg_fps: f64,
    pub p1_low: f64,
    pub p01_low: f64,
    pub avg_fps_pct: f64,
    pub p1_low_pct: f64,
    /// 95% interval of the avg-FPS change in % (None with too few windows).
    #[serde(default)]
    pub ci_low_pct: Option<f64>,
    #[serde(default)]
    pub ci_high_pct: Option<f64>,
}

/// A saved before/after measurement tied to ONE lever — what makes a lever's
/// FPS claim auditable: the raw baseline + after stats, the computed delta, and
/// an honest verdict derived ONLY from the numbers (never asserted by hand).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LeverReport {
    pub id: String,
    pub created_at: u64,
    /// Lever identity (e.g. "fps-hags", "msi_mode") — what was toggled.
    pub lever: String,
    pub label: String,
    pub process: String,
    pub baseline: CaptureStats,
    pub after: CaptureStats,
    pub delta: LeverDelta,
    /// "improved" | "regressed" | "mixed" | "neutral" | "inconclusive".
    pub verdict: String,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Reports {
    reports: Vec<LeverReport>,
}

// ── Pure analysis (unit-tested; no I/O) ──────────────────────
/// FPS at the boundary of the worst `pct`% of frames: take the slowest
/// k = ceil(n·pct/100) frames and report 1000 / (the fastest of that worst
/// slice). With one 100 ms spike in 100 frames this returns 10 fps, not the
/// ~200 fps a nearest-rank percentile would (which sits below the spike).
fn worst_low_fps(sorted_asc: &[f64], pct: f64) -> f64 {
    if sorted_asc.is_empty() {
        return 0.0;
    }
    let n = sorted_asc.len();
    let k = ((n as f64) * pct / 100.0).ceil().max(1.0) as usize;
    let idx = n.saturating_sub(k).min(n - 1);
    let ft = sorted_asc[idx];
    if ft > 0.0 { 1000.0 / ft } else { 0.0 }
}

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() { 0.0 } else { xs.iter().sum::<f64>() / xs.len() as f64 }
}

/// One presented frame for the analysed swapchain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Seconds since capture start (None when the column is missing).
    pub t: Option<f64>,
    pub ft_ms: f64,
    pub gpu_ms: Option<f64>,
    pub sync: Option<i64>,
}

const WINDOW_SECS: f64 = 5.0;

/// Mean FPS per 5-second window (by timestamp, or by accumulated frame time
/// when there is no timestamp column). A trailing partial window under half
/// length is dropped.
fn window_fps(frames: &[Frame]) -> Vec<f64> {
    let mut out = Vec::new();
    let mut acc_t = 0.0;
    let mut start: Option<f64> = None;
    let (mut n, mut ft_sum) = (0usize, 0.0f64);
    for f in frames {
        let t = f.t.unwrap_or_else(|| {
            acc_t += f.ft_ms / 1000.0;
            acc_t
        });
        let s0 = *start.get_or_insert(t);
        if t - s0 >= WINDOW_SECS && n > 0 {
            out.push(1000.0 / (ft_sum / n as f64));
            start = Some(t);
            n = 0;
            ft_sum = 0.0;
        }
        n += 1;
        ft_sum += f.ft_ms;
    }
    if n > 0 && ft_sum / 1000.0 >= WINDOW_SECS / 2.0 {
        out.push(1000.0 / (ft_sum / n as f64));
    }
    out
}

/// Turn the analysed swapchain's frames into headline stats.
pub fn compute_stats(frames: &[Frame]) -> CaptureStats {
    let frames: Vec<Frame> = frames.iter().copied().filter(|f| f.ft_ms > 0.0).collect();
    if frames.is_empty() {
        return CaptureStats {
            avg_fps: 0.0,
            p1_low_fps: 0.0,
            p01_low_fps: 0.0,
            gpu_busy_pct: 0.0,
            frames: 0,
            bound: "unknown".to_string(),
            window_fps: Vec::new(),
            sync_interval: None,
        };
    }
    let fts: Vec<f64> = frames.iter().map(|f| f.ft_ms).collect();
    let mean_ft = mean(&fts);
    let mut sorted = fts.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p1_low_fps = worst_low_fps(&sorted, 1.0);
    let p01_low_fps = worst_low_fps(&sorted, 0.1);

    // Dominant sync interval.
    let mut counts: std::collections::BTreeMap<i64, usize> = Default::default();
    for f in &frames {
        if let Some(si) = f.sync {
            *counts.entry(si).or_default() += 1;
        }
    }
    let sync_interval = counts.into_iter().max_by_key(|(_, c)| *c).map(|(k, _)| k);

    // GPU busy only over frames that report it (keeps pairs aligned).
    let paired: Vec<(f64, f64)> = frames.iter().filter_map(|f| f.gpu_ms.map(|g| (g, f.ft_ms))).collect();
    let (gpu_busy_pct, bound) = if paired.iter().any(|(g, _)| *g > 0.0) {
        let g = mean(&paired.iter().map(|p| p.0).collect::<Vec<_>>());
        let ft = mean(&paired.iter().map(|p| p.1).collect::<Vec<_>>());
        let pct = (g / ft * 100.0).clamp(0.0, 100.0);
        let b = if pct >= 95.0 {
            "gpu"
        } else if sync_interval.is_some_and(|s| s > 0) {
            "capped"
        } else {
            "cpu_or_limit"
        };
        (pct, b.to_string())
    } else {
        (0.0, "unknown".to_string())
    };

    CaptureStats {
        avg_fps: 1000.0 / mean_ft,
        p1_low_fps,
        p01_low_fps,
        gpu_busy_pct,
        frames: frames.len() as u64,
        bound,
        window_fps: window_fps(&frames),
        sync_interval,
    }
}

// ── Verdict (pure; unit-tested) ──────────────────────────────
/// % change of `to` relative to `from`; 0 when the baseline is non-positive.
fn pct_change(from: f64, to: f64) -> f64 {
    if from > 0.0 { (to - from) / from * 100.0 } else { 0.0 }
}

/// A capture below this frame count is too short to trust ⇒ "inconclusive".
const MIN_REPORT_FRAMES: u64 = 120;
/// Changes within ±this % of baseline are measurement noise, not a result.
const NOISE_PCT: f64 = 2.0;

/// Two-sided 97.5% t quantile for Welch's df (small-sample table, then normal).
fn t975(df: f64) -> f64 {
    const T: [f64; 30] = [
        12.71, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160, 2.145, 2.131, 2.120, 2.110, 2.101,
        2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056, 2.052, 2.048, 2.045, 2.042,
    ];
    if !df.is_finite() || df < 1.0 {
        return T[0];
    }
    let i = df.floor() as usize;
    if i <= 30 { T[i - 1] } else { 1.96 }
}

fn variance(xs: &[f64]) -> f64 {
    let m = mean(xs);
    xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (xs.len() as f64 - 1.0)
}

/// 95% interval (in % of the baseline mean) for the change in window-mean FPS,
/// Welch's unequal-variance t. None with fewer than 4 windows on either side.
pub fn change_interval_pct(b: &[f64], a: &[f64]) -> Option<(f64, f64)> {
    if b.len() < 4 || a.len() < 4 {
        return None;
    }
    let (mb, ma) = (mean(b), mean(a));
    if mb <= 0.0 {
        return None;
    }
    let (vb, va) = (variance(b) / b.len() as f64, variance(a) / a.len() as f64);
    let se = (vb + va).sqrt();
    let df = if vb + va > 0.0 {
        (vb + va).powi(2) / (vb.powi(2) / (b.len() as f64 - 1.0) + va.powi(2) / (a.len() as f64 - 1.0))
    } else {
        f64::INFINITY
    };
    let d = ma - mb;
    let h = t975(df) * se;
    Some(((d - h) / mb * 100.0, (d + h) / mb * 100.0))
}

pub fn compute_delta(b: &CaptureStats, a: &CaptureStats) -> LeverDelta {
    let ci = change_interval_pct(&b.window_fps, &a.window_fps);
    LeverDelta {
        avg_fps: a.avg_fps - b.avg_fps,
        p1_low: a.p1_low_fps - b.p1_low_fps,
        p01_low: a.p01_low_fps - b.p01_low_fps,
        avg_fps_pct: pct_change(b.avg_fps, a.avg_fps),
        p1_low_pct: pct_change(b.p1_low_fps, a.p1_low_fps),
        ci_low_pct: ci.map(|c| c.0),
        ci_high_pct: ci.map(|c| c.1),
    }
}

/// Classify a before/after pair into an honest verdict + one-line summary from
/// the measured numbers only. "improved" needs the avg-FPS change to clear the
/// 2% floor AND have its whole 95% interval above zero, with the 1% low not
/// falling beyond noise. "regressed" mirrors that. A frame-capped capture can't
/// show a gain at all (the cap hides it), and too-short captures or too few
/// 5-second windows are "inconclusive". Still a single pair: the summary says so.
pub fn classify_delta(b: &CaptureStats, a: &CaptureStats) -> (String, String) {
    if b.frames < MIN_REPORT_FRAMES || a.frames < MIN_REPORT_FRAMES {
        return (
            "inconclusive".to_string(),
            "Not enough frames captured to draw a conclusion — capture longer with the game in focus.".to_string(),
        );
    }
    let d = compute_delta(b, a);
    let Some((lo, hi)) = d.ci_low_pct.zip(d.ci_high_pct) else {
        return ("inconclusive".to_string(), "Captures too short to measure their own variability (need at least 20 s each).".to_string());
    };
    let capped = b.bound == "capped" || a.bound == "capped";
    let up = d.avg_fps_pct >= NOISE_PCT && lo > 0.0 && d.p1_low_pct > -NOISE_PCT;
    let down = d.avg_fps_pct <= -NOISE_PCT && hi < 0.0;
    let lows_down = d.p1_low_pct <= -NOISE_PCT;
    let verdict = if up && !capped {
        "improved"
    } else if down || (lows_down && d.avg_fps_pct.abs() < NOISE_PCT) {
        "regressed"
    } else if d.avg_fps_pct >= NOISE_PCT && lows_down {
        "mixed"
    } else {
        "neutral"
    };
    let tail = match verdict {
        "improved" => "measured gain in this pair of runs; repeat to confirm.",
        "regressed" => "measured regression — consider reverting.",
        "mixed" => "avg rose but 1% lows fell.",
        _ if capped => "frame rate is capped (VSync/limiter), so a gain can't show here.",
        _ => "no change beyond this run's own variability.",
    };
    let summary = format!(
        "Avg {:+.1}% (95% range {:+.1}..{:+.1}%, {:.0}->{:.0} fps), 1% low {:+.1}% ({:.0}->{:.0} fps) — {tail}",
        d.avg_fps_pct, lo, hi, b.avg_fps, a.avg_fps, d.p1_low_pct, b.p1_low_fps, a.p1_low_fps
    );
    (verdict.to_string(), summary)
}

/// Parse a PresentMon CSV into the frames of ONE process's busiest swapchain.
/// Column names vary across PresentMon versions, so they are resolved by
/// header NAME. Rows from other processes (DWM, browsers, overlays) are never
/// mixed in. With no Application column every row is taken (old builds).
pub fn parse_csv(content: &str, process: &str) -> Vec<Frame> {
    let mut lines = content.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else { return Vec::new() };
    let cols: Vec<String> = header.split(',').map(|c| c.trim().to_ascii_lowercase()).collect();
    let find = |names: &[&str]| -> Option<usize> { names.iter().find_map(|n| cols.iter().position(|c| c == n)) };
    let Some(ft_idx) = find(&["msbetweenpresents", "frametime", "cpuframetime"]) else { return Vec::new() };
    let gpu_idx = find(&["msgpuactive", "gpubusy", "gputime", "msgpurender"]);
    let app_idx = find(&["application", "processname"]);
    let pid_idx = find(&["processid"]);
    let sc_idx = find(&["swapchainaddress", "swapchain"]);
    let t_idx = find(&["timeinseconds", "cpustarttime"]);
    let sync_idx = find(&["syncinterval"]);
    let want = process.trim().to_ascii_lowercase();

    let mut groups: std::collections::HashMap<(String, String), Vec<Frame>> = Default::default();
    for line in lines {
        let cells: Vec<&str> = line.split(',').map(|c| c.trim()).collect();
        if let Some(ai) = app_idx
            && !cells.get(ai).is_some_and(|a| a.eq_ignore_ascii_case(&want))
        {
            continue;
        }
        let Some(ft) = cells.get(ft_idx).and_then(|c| c.parse::<f64>().ok()) else { continue };
        let num = |i: Option<usize>| i.and_then(|i| cells.get(i)).and_then(|c| c.parse::<f64>().ok());
        let key =
            (pid_idx.and_then(|i| cells.get(i)).unwrap_or(&"").to_string(), sc_idx.and_then(|i| cells.get(i)).unwrap_or(&"").to_string());
        groups.entry(key).or_default().push(Frame {
            t: num(t_idx).map(|t| if t_idx.is_some_and(|i| cols[i] == "cpustarttime") { t / 1000.0 } else { t }),
            ft_ms: ft,
            gpu_ms: num(gpu_idx),
            sync: num(sync_idx).map(|v| v as i64),
        });
    }
    groups.into_values().max_by_key(|v| v.len()).unwrap_or_default()
}

/// Keep raw captures for re-checking; only the newest `keep` are retained.
fn prune_captures(dir: &std::path::Path, keep: usize) {
    let mut files: Vec<_> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "csv")).collect();
    files.sort_by_key(|e| e.file_name());
    while files.len() > keep {
        let _ = std::fs::remove_file(files.remove(0).path());
    }
}

/// A process name GridLock may filter on: an exe name (`game.exe`) on
/// Windows; on Linux the program name MangoHud logs under (`cs2`,
/// `Cyberpunk2077.exe` under Proton).
pub fn valid_process(p: &str) -> bool {
    let p = p.trim();
    let chars_ok =
        !p.starts_with('-') && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ' | '+' | '(' | ')'));
    if cfg!(windows) {
        p.len() >= 5 && p.len() <= 64 && p.to_ascii_lowercase().ends_with(".exe") && chars_ok
    } else {
        !p.is_empty() && p.len() <= 64 && chars_ok
    }
}

/// SHA-256 of Intel's official `PresentMon-1.10.0-x64.exe`, the build the
/// release bundles as `PresentMon-x64.exe` (the same file the legacy app
/// shipped). The capture flags below are written for exactly this version.
pub const PRESENTMON_SHA256: &str = "e57a2f8ee1de1ef1a5516d875f1b115e881943cd729fe9c5a2f88b1dc79a8a3b";

/// Whether `bytes` are the bundled PresentMon build.
pub fn is_bundled_presentmon(bytes: &[u8]) -> bool {
    sha256_hex(bytes) == PRESENTMON_SHA256
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod presentmon_pin {
    #[test]
    fn hash_is_lowercase_hex_sha256() {
        assert_eq!(super::sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(super::PRESENTMON_SHA256.len(), 64);
        assert!(!super::is_bundled_presentmon(b"MZ not presentmon"));
    }
}

#[cfg(windows)]
// ── Locate the PresentMon exe ────────────────────────────────
// Bundled next to the GridLock exe by the installer. Absolute path only, and
// only the exact build the release ships (checked by hash): the capture may
// run elevated, so a swapped exe must never be started.
fn locate() -> Option<PathBuf> {
    // Dev builds only: the release app may be elevated, and an env-chosen exe
    // (settable by any same-user process) would run as admin on Capture.
    #[cfg(debug_assertions)]
    if let Ok(p) = std::env::var("GRIDLOCK_PRESENTMON") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let names = ["PresentMon.exe", "PresentMon-x64.exe"];
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.to_path_buf());
        roots.push(dir.join("resources"));
    }
    for root in roots {
        for n in names {
            let cand = root.join(n);
            if cand.is_file() && std::fs::read(&cand).is_ok_and(|b| is_bundled_presentmon(&b)) {
                return Some(cand);
            }
        }
    }
    None
}

// Serialises read-modify-write of the runs/reports files: two captures (or a
// capture and a report delete) finishing together would otherwise each write
// back their own stale copy and drop the other's entry.
static STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Per-user data folder (simulation: the fake root).
pub fn data_dir(p: &Platform) -> PathBuf {
    if p.is_simulated() {
        return p.root().join("proofrun");
    }
    crate::user_data_dir().unwrap_or_else(std::env::temp_dir).join(if cfg!(windows) { "ProofRun" } else { "proofrun" })
}

fn read_json<T: Default + for<'de> Deserialize<'de>>(f: &std::path::Path) -> T {
    std::fs::read(f).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(f: &std::path::Path, v: &T) -> Result<(), String> {
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, f).map_err(|e| e.to_string())
}

fn store_run(dir: &std::path::Path, run: CaptureRun) -> serde_json::Value {
    let _g = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = dir.join("runs.json");
    let mut runs: Runs = read_json(&f);
    runs.runs.push(run.clone());
    runs.runs = runs.runs.split_off(runs.runs.len().saturating_sub(100));
    let _ = write_json(&f, &runs);
    serde_json::json!({ "ok": true, "run": run })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn now_millis() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

// ── Commands ─────────────────────────────────────────────────

/// Whether captures can run, and if not, what to do about it.
pub fn available(p: &Platform) -> serde_json::Value {
    if p.is_simulated() {
        return serde_json::json!({ "ok": true, "available": false, "tool": TOOL, "why": "Captures need a real game; they don't run in simulation." });
    }
    #[cfg(windows)]
    {
        match locate() {
            Some(x) => serde_json::json!({ "ok": true, "available": true, "tool": TOOL, "path": x.to_string_lossy() }),
            None => {
                serde_json::json!({ "ok": true, "available": false, "tool": TOOL, "why": "PresentMon isn't installed alongside GridLock. Reinstall GridLock to get it back." })
            }
        }
    }
    #[cfg(not(windows))]
    {
        mangohud::status()
    }
}

pub const TOOL: &str = if cfg!(windows) { "PresentMon" } else { "MangoHud" };

/// Capture `duration_secs` of frame data for `process` and keep the run.
/// Blocks (up to the duration, plus on Linux the time to start logging).
pub fn capture(p: &Platform, duration_secs: u32, process: &str, label: &str) -> serde_json::Value {
    let dir = data_dir(p);
    let process = Some(process.to_string());
    let label = Some(label.to_string());
    if p.is_simulated() {
        return serde_json::json!({ "ok": false, "error": "Captures need a real game; they don't run in simulation." });
    }
    #[cfg(windows)]
    {
        capture_windows(&dir, duration_secs, process, label)
    }
    #[cfg(not(windows))]
    {
        mangohud::capture(&dir, duration_secs, process, label)
    }
}

#[cfg(windows)]
fn capture_windows(dir: &std::path::Path, duration_secs: u32, process: Option<String>, label: Option<String>) -> serde_json::Value {
    let exe = match locate() {
        Some(e) => e,
        None => {
            return serde_json::json!({ "ok": false,
                "error": "PresentMon is not installed alongside GridLock — capture unavailable." });
        }
    };
    let Some(process) = process.map(|p| p.trim().to_string()).filter(|p| valid_process(p)) else {
        return serde_json::json!({ "ok": false,
            "error": "Enter the game's exe name (for example game.exe) so other apps' frames aren't mixed in." });
    };
    let secs = duration_secs.clamp(5, 600);
    let run_id = format!("run-{}", now_millis());
    let csv = dir.join(format!("pm_capture_{}.csv", now_millis()));
    let csv_str = csv.to_string_lossy().to_string();

    let mut c = crate::windows::clean_command(&exe);
    // PresentMon 1.x uses SINGLE-dash flags (verified against the bundled
    // PresentMon-1.10.0 build — `--output_file` is silently rejected). The Beta
    // `-track_gpu` flag adds the `msGPUActive` column the analyzer needs to
    // classify CPU- vs GPU-bound; without it that column is absent and every
    // capture reports bound="unknown".
    c.args([
        "-output_file",
        &csv_str,
        "-timed",
        &secs.to_string(),
        "-terminate_after_timed",
        "-stop_existing_session",
        "-no_top",
        "-track_gpu",
    ]);
    c.args(["-process_name", &process]);

    let out = match c.output() {
        Ok(o) => o,
        Err(e) => return serde_json::json!({ "ok": false, "error": format!("launch PresentMon: {e}") }),
    };

    let content = match std::fs::read_to_string(&csv) {
        Ok(s) => s,
        Err(_) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return serde_json::json!({ "ok": false,
                "error": format!("PresentMon produced no data{}",
                    if stderr.trim().is_empty() { String::new() } else { format!(": {}", stderr.trim()) }) });
        }
    };
    // Keep the raw capture so the result can be re-checked later.
    let keep_dir = dir.join("pm_captures");
    let kept = std::fs::create_dir_all(&keep_dir).ok().and_then(|_| {
        let dest = keep_dir.join(format!("{run_id}.csv"));
        std::fs::rename(&csv, &dest).ok().map(|_| dest.to_string_lossy().to_string())
    });
    if kept.is_none() {
        let _ = std::fs::remove_file(&csv);
    }
    prune_captures(&keep_dir, 20);

    let frames = parse_csv(&content, &process);
    if frames.is_empty() {
        return serde_json::json!({ "ok": false,
            "error": format!("No frames from {process} — make sure the game is running and in focus during the capture.") });
    }
    let stats = compute_stats(&frames);
    let run = CaptureRun {
        id: run_id,
        captured_at: now_secs(),
        label: label.unwrap_or_else(|| "capture".to_string()),
        process,
        stats: stats.clone(),
        csv: kept,
    };
    store_run(dir, run)
}

/// Pair a baseline run with an after run, tie them to ONE lever, compute the
/// delta + honest verdict, and persist the result as a saved report card —
/// the headline "before/after proof per lever" artifact.
pub fn finalize(p: &Platform, lever: &str, label: &str, baseline_id: &str, after_id: &str) -> serde_json::Value {
    let dir = data_dir(p);
    let runs: Runs = read_json(&dir.join("runs.json"));
    let (lever, label) = (lever.to_string(), label.to_string());
    let find = |id: &str| runs.runs.iter().find(|r| r.id == id).cloned();
    let (b, a) = match (find(baseline_id), find(after_id)) {
        (Some(b), Some(a)) => (b, a),
        _ => {
            return serde_json::json!({ "ok": false,
                "error": "Baseline or after run not found — capture both first." });
        }
    };
    if !b.process.eq_ignore_ascii_case(&a.process) {
        return serde_json::json!({ "ok": false,
            "error": "Baseline and after were captured from different programs — capture both from the same game." });
    }
    let delta = compute_delta(&b.stats, &a.stats);
    let (verdict, summary) = classify_delta(&b.stats, &a.stats);
    let report = LeverReport {
        id: format!("rep-{}", now_millis()),
        created_at: now_secs(),
        lever,
        label,
        process: if a.process.is_empty() { b.process.clone() } else { a.process.clone() },
        baseline: b.stats,
        after: a.stats,
        delta,
        verdict,
        summary,
    };
    let _g = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = dir.join("reports.json");
    let mut reports: Reports = read_json(&f);
    reports.reports.push(report.clone());
    if let Err(e) = write_json(&f, &reports) {
        return serde_json::json!({ "ok": false, "error": e });
    }
    serde_json::json!({ "ok": true, "report": report })
}

/// All saved per-lever reports, newest first.
pub fn list_reports(p: &Platform) -> serde_json::Value {
    let mut reports = read_json::<Reports>(&data_dir(p).join("reports.json")).reports;
    reports.sort_by_key(|r| std::cmp::Reverse(r.created_at)); // newest first
    serde_json::json!({ "ok": true, "reports": reports })
}

/// Drop one saved report by id.
pub fn delete_report(p: &Platform, id: &str) -> serde_json::Value {
    let _g = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = data_dir(p).join("reports.json");
    let mut reports: Reports = read_json(&f);
    let before = reports.reports.len();
    reports.reports.retain(|r| r.id != id);
    if reports.reports.len() == before {
        return serde_json::json!({ "ok": false, "error": "Report not found" });
    }
    match write_json(&f, &reports) {
        Ok(()) => serde_json::json!({ "ok": true }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[cfg(not(windows))]
mod mangohud;

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(ft: f64, gpu: Option<f64>, n: usize, sync: Option<i64>) -> Vec<Frame> {
        (0..n).map(|i| Frame { t: Some(i as f64 * ft / 1000.0), ft_ms: ft, gpu_ms: gpu, sync }).collect()
    }

    #[test]
    fn stats_from_steady_frames() {
        // 10 ms/frame, GPU busy 8 ms ⇒ 100 fps, 80% GPU busy, not GPU-bound.
        let s = compute_stats(&frames(10.0, Some(8.0), 3000, Some(0)));
        assert!((s.avg_fps - 100.0).abs() < 0.001);
        assert!((s.p1_low_fps - 100.0).abs() < 0.001);
        assert!((s.gpu_busy_pct - 80.0).abs() < 0.001);
        assert_eq!(s.bound, "cpu_or_limit");
        assert_eq!(s.frames, 3000);
        assert_eq!(s.window_fps.len(), 6); // 30 s ⇒ six 5-second windows
    }

    #[test]
    fn vsync_is_reported_as_capped_not_cpu_bound() {
        let s = compute_stats(&frames(16.67, Some(6.0), 600, Some(1)));
        assert_eq!(s.bound, "capped");
        assert_eq!(s.sync_interval, Some(1));
        assert_eq!(compute_stats(&frames(10.0, Some(9.8), 600, Some(1))).bound, "gpu");
    }

    #[test]
    fn one_percent_low_tracks_worst_frames() {
        // 99 fast frames + 1 slow (100 ms) ⇒ avg high, 1% low pinned to the spike.
        let mut f = frames(5.0, None, 99, None);
        f.push(Frame { t: Some(1.0), ft_ms: 100.0, gpu_ms: None, sync: None });
        let s = compute_stats(&f);
        assert_eq!(s.bound, "unknown"); // no GPU column
        assert!(s.p1_low_fps <= 10.1, "1% low reflects the 100ms spike: {}", s.p1_low_fps);
        assert!(s.avg_fps > 100.0, "avg dominated by the fast frames: {}", s.avg_fps);
    }

    #[test]
    fn parse_csv_keeps_one_process_and_its_busiest_swapchain() {
        let csv = "Application,ProcessID,SwapChainAddress,SyncInterval,TimeInSeconds,msBetweenPresents,msGPUActive\n\
                   game.exe,1234,0xA,0,0.00,10.0,8.0\n\
                   dwm.exe,99,0xD,1,0.01,16.6,1.0\n\
                   game.exe,1234,0xA,0,0.01,10.0,8.0\n\
                   game.exe,1234,0xB,0,0.02,50.0,1.0\n\
                   GAME.EXE,1234,0xA,0,0.03,10.0,8.0\n";
        let f = parse_csv(csv, "game.exe");
        assert_eq!(f.len(), 3, "only game.exe's main swapchain");
        assert!(f.iter().all(|x| x.ft_ms == 10.0 && x.gpu_ms == Some(8.0) && x.sync == Some(0)));
        assert!(parse_csv(csv, "other.exe").is_empty());
    }

    #[test]
    fn parse_csv_without_gpu_or_app_columns() {
        let csv = "FrameTime\n16.6\n16.6\n";
        let f = parse_csv(csv, "game.exe");
        assert_eq!(f.len(), 2);
        assert!(f.iter().all(|x| x.gpu_ms.is_none()));
    }

    #[test]
    fn process_names_are_validated() {
        assert!(valid_process("game.exe"));
        assert!(valid_process("Cyberpunk2077.exe"));
        assert!(!valid_process(""));
        assert!(!valid_process("-terminate_after_timed"));
        assert_eq!(valid_process("game"), !cfg!(windows), "Linux programs have no .exe");
        assert!(!valid_process("a\"b.exe"));
    }

    // ── Verdict / delta ──────────────────────────────────────
    fn stats(avg: f64, p1: f64, frames: u64, spread: f64) -> CaptureStats {
        CaptureStats {
            avg_fps: avg,
            p1_low_fps: p1,
            p01_low_fps: p1 * 0.9,
            gpu_busy_pct: 50.0,
            frames,
            bound: "cpu_or_limit".to_string(),
            window_fps: vec![avg - spread, avg + spread, avg - spread / 2.0, avg + spread / 2.0, avg, avg],
            sync_interval: Some(0),
        }
    }

    #[test]
    fn verdict_improved_only_beyond_run_variability() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600, 1.0), &stats(112.0, 70.0, 3600, 1.0));
        assert_eq!(v, "improved");
        // Same +12% but windows swing ±20 fps: the interval spans zero ⇒ not a claim.
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600, 20.0), &stats(112.0, 70.0, 3600, 20.0));
        assert_eq!(v, "neutral");
    }

    #[test]
    fn verdict_regressed_when_fps_drops() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600, 1.0), &stats(90.0, 55.0, 3600, 1.0));
        assert_eq!(v, "regressed");
    }

    #[test]
    fn verdict_neutral_within_noise() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600, 0.2), &stats(101.0, 60.5, 3600, 0.2));
        assert_eq!(v, "neutral");
    }

    #[test]
    fn verdict_mixed_when_avg_up_but_lows_collapse() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600, 1.0), &stats(105.0, 48.0, 3600, 1.0));
        assert_eq!(v, "mixed");
    }

    #[test]
    fn capped_captures_never_claim_a_gain() {
        let mut b = stats(100.0, 60.0, 3600, 1.0);
        b.bound = "capped".into();
        let (v, summary) = classify_delta(&b, &stats(112.0, 70.0, 3600, 1.0));
        assert_ne!(v, "improved");
        assert!(summary.contains("capped"));
    }

    #[test]
    fn verdict_inconclusive_on_short_capture() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 10, 1.0), &stats(160.0, 90.0, 3600, 1.0));
        assert_eq!(v, "inconclusive");
        let mut short = stats(100.0, 60.0, 3600, 1.0);
        short.window_fps.truncate(2);
        let (v, _) = classify_delta(&short, &stats(160.0, 90.0, 3600, 1.0));
        assert_eq!(v, "inconclusive");
    }

    #[test]
    fn delta_percentages_are_baseline_relative() {
        let d = compute_delta(&stats(100.0, 50.0, 3600, 1.0), &stats(120.0, 60.0, 3600, 1.0));
        assert!((d.avg_fps - 20.0).abs() < 1e-9);
        assert!((d.avg_fps_pct - 20.0).abs() < 1e-9);
        assert!((d.p1_low_pct - 20.0).abs() < 1e-9);
        let (lo, hi) = (d.ci_low_pct.unwrap(), d.ci_high_pct.unwrap());
        assert!(lo < 20.0 && hi > 20.0 && lo > 0.0);
    }

    #[test]
    fn old_saved_runs_still_load() {
        let old = r#"{"avg_fps":100.0,"p1_low_fps":60.0,"p01_low_fps":50.0,"gpu_busy_pct":80.0,"frames":3000,"bound":"cpu"}"#;
        let s: CaptureStats = serde_json::from_str(old).unwrap();
        assert!(s.window_fps.is_empty() && s.sync_interval.is_none());
    }
}
