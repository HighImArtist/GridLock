// ════════════════════════════════════════════════════════════
// PRESENTMON HARNESS — the proof gate. No tweak ships "proven" without a
// measured positive delta from real frame data.
// ════════════════════════════════════════════════════════════
// We drive Intel's open-source PresentMon CONSOLE exe (MIT; captures without
// admin since 2.3.1) rather than linking the C++ ETW SDK — it matches the
// codebase's existing "spawn a trusted signed exe, parse its output" pattern
// (nvidia-smi) and adds zero build weight. The exe is launched by ABSOLUTE
// path with the no-window creation flag, never a bare name on PATH.
//
// Flow the UI runs per lever: capture(60s) baseline → apply the lever →
// capture(60s) after → compare. We surface avg FPS, 1% / 0.1% lows, and GPU
// Busy% so we know whether a frame was CPU- or GPU-bound and apply the right
// fix instead of a blind tweak. BCD / global timer-resolution are EXCLUDED
// from any FPS claim.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::restore;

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
    /// "gpu" | "cpu" | "unknown" — drives which fix the UI suggests.
    pub bound: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CaptureRun {
    pub id: String,
    pub captured_at: u64,
    pub label: String,
    pub process: String,
    pub stats: CaptureStats,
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
    if ft > 0.0 {
        1000.0 / ft
    } else {
        0.0
    }
}

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        0.0
    } else {
        xs.iter().sum::<f64>() / xs.len() as f64
    }
}

/// Turn per-frame times (ms) and per-frame GPU-busy (ms) into headline stats.
pub fn compute_stats(frametimes_ms: &[f64], gpu_active_ms: &[f64]) -> CaptureStats {
    let valid: Vec<f64> = frametimes_ms.iter().copied().filter(|&t| t > 0.0).collect();
    if valid.is_empty() {
        return CaptureStats {
            avg_fps: 0.0,
            p1_low_fps: 0.0,
            p01_low_fps: 0.0,
            gpu_busy_pct: 0.0,
            frames: 0,
            bound: "unknown".to_string(),
        };
    }
    let mean_ft = mean(&valid);
    let mut sorted = valid.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p1_low_fps = worst_low_fps(&sorted, 1.0);
    let p01_low_fps = worst_low_fps(&sorted, 0.1);

    let (gpu_busy_pct, bound) = if gpu_active_ms.iter().any(|&g| g > 0.0) {
        let pct = (mean(gpu_active_ms) / mean_ft * 100.0).clamp(0.0, 100.0);
        // ≥95% of frame time spent on the GPU ⇒ GPU-bound; otherwise the CPU is
        // the limiter (where MSI/affinity, parking, priority help most).
        let b = if pct >= 95.0 { "gpu" } else { "cpu" };
        (pct, b.to_string())
    } else {
        (0.0, "unknown".to_string())
    };

    CaptureStats {
        avg_fps: 1000.0 / mean_ft,
        p1_low_fps,
        p01_low_fps,
        gpu_busy_pct,
        frames: valid.len() as u64,
        bound,
    }
}

// ── Verdict (pure; unit-tested) ──────────────────────────────
/// % change of `to` relative to `from`; 0 when the baseline is non-positive.
fn pct_change(from: f64, to: f64) -> f64 {
    if from > 0.0 {
        (to - from) / from * 100.0
    } else {
        0.0
    }
}

/// A capture below this frame count is too short to trust ⇒ "inconclusive".
const MIN_REPORT_FRAMES: u64 = 120;
/// Changes within ±this % of baseline are measurement noise, not a result.
const NOISE_PCT: f64 = 2.0;

pub fn compute_delta(b: &CaptureStats, a: &CaptureStats) -> LeverDelta {
    LeverDelta {
        avg_fps: a.avg_fps - b.avg_fps,
        p1_low: a.p1_low_fps - b.p1_low_fps,
        p01_low: a.p01_low_fps - b.p01_low_fps,
        avg_fps_pct: pct_change(b.avg_fps, a.avg_fps),
        p1_low_pct: pct_change(b.p1_low_fps, a.p1_low_fps),
    }
}

/// Classify a before/after pair into an HONEST verdict + one-line summary using
/// only the measured numbers. "improved" requires avg OR 1% low to rise above
/// noise WITHOUT the other falling below it; a drop on either surfaces as
/// "regressed" (or "mixed" when one rises and one falls). Too-short captures are
/// "inconclusive" — we never upgrade a thin sample into a claim.
pub fn classify_delta(b: &CaptureStats, a: &CaptureStats) -> (String, String) {
    if b.frames < MIN_REPORT_FRAMES || a.frames < MIN_REPORT_FRAMES {
        return (
            "inconclusive".to_string(),
            "Not enough frames captured to draw a conclusion — capture longer with the game in focus.".to_string(),
        );
    }
    let d = compute_delta(b, a);
    let up = d.avg_fps_pct >= NOISE_PCT || d.p1_low_pct >= NOISE_PCT;
    let down = d.avg_fps_pct <= -NOISE_PCT || d.p1_low_pct <= -NOISE_PCT;
    let verdict = if up && down {
        "mixed"
    } else if up {
        "improved"
    } else if down {
        "regressed"
    } else {
        "neutral"
    };
    let tail = match verdict {
        "improved" => "measured gain.",
        "regressed" => "measured regression — consider reverting.",
        "mixed" => "avg and 1% low moved in opposite directions.",
        _ => "no change beyond measurement noise.",
    };
    let summary = format!(
        "Avg {:+.1}% ({:.0}->{:.0} fps), 1% low {:+.1}% ({:.0}->{:.0} fps) — {tail}",
        d.avg_fps_pct, b.avg_fps, a.avg_fps, d.p1_low_pct, b.p1_low_fps, a.p1_low_fps
    );
    (verdict.to_string(), summary)
}

/// Parse a PresentMon CSV into (frametimes_ms, gpu_active_ms). Column names
/// vary across PresentMon versions, so we resolve by header NAME (priority
/// order), not a fixed index, and skip rows that don't parse.
fn parse_csv(content: &str) -> (Vec<f64>, Vec<f64>) {
    let mut lines = content.lines().filter(|l| !l.trim().is_empty());
    let header = match lines.next() {
        Some(h) => h,
        None => return (Vec::new(), Vec::new()),
    };
    let cols: Vec<String> = header.split(',').map(|c| c.trim().to_ascii_lowercase()).collect();
    let find = |names: &[&str]| -> Option<usize> {
        names.iter().find_map(|n| cols.iter().position(|c| c == n))
    };
    // Frametime: 2.x "msbetweenpresents"; older "frametime"; fall back to CPU-side.
    let ft_idx = find(&["msbetweenpresents", "frametime", "cpuframetime"]);
    let gpu_idx = find(&["msgpuactive", "gpubusy", "gputime", "msgpurender"]);
    let ft_idx = match ft_idx {
        Some(i) => i,
        None => return (Vec::new(), Vec::new()),
    };

    let mut ft = Vec::new();
    let mut gpu = Vec::new();
    for line in lines {
        let cells: Vec<&str> = line.split(',').collect();
        if let Some(v) = cells.get(ft_idx).and_then(|c| c.trim().parse::<f64>().ok()) {
            ft.push(v);
            if let Some(gi) = gpu_idx {
                if let Some(g) = cells.get(gi).and_then(|c| c.trim().parse::<f64>().ok()) {
                    gpu.push(g);
                }
            }
        }
    }
    (ft, gpu)
}

// ── Locate the PresentMon exe ────────────────────────────────
// Bundled next to the GridLock exe (Tauri `resources`), or overridable, or on
// PATH as a last resort. Absolute path only — never trust a bare name.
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
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.to_path_buf());
            roots.push(dir.join("resources"));
        }
    }
    for root in roots {
        for n in names {
            let cand = root.join(n);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn runs_path() -> PathBuf {
    restore::data_dir().join("presentmon_runs.json")
}

fn read_runs() -> Runs {
    match std::fs::read(runs_path()) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => Runs::default(),
    }
}

fn write_runs(r: &Runs) -> Result<(), String> {
    let path = runs_path();
    let tmp = path.with_extension("tmp");
    let data = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn reports_path() -> PathBuf {
    restore::data_dir().join("presentmon_reports.json")
}

fn read_reports() -> Reports {
    match std::fs::read(reports_path()) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => Reports::default(),
    }
}

fn write_reports(r: &Reports) -> Result<(), String> {
    let path = reports_path();
    let tmp = path.with_extension("tmp");
    let data = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

// ── Commands ─────────────────────────────────────────────────
/// Whether a usable PresentMon exe is present, so the UI can disable the proof
/// flow gracefully instead of failing a capture.
#[tauri::command]
pub fn pm_available() -> serde_json::Value {
    match locate() {
        Some(p) => serde_json::json!({ "ok": true, "available": true, "path": p.to_string_lossy() }),
        None => serde_json::json!({ "ok": true, "available": false }),
    }
}

/// Capture `duration_secs` of frame data for `process` (an exe name like
/// "game.exe"; None = all processes) and store the run. Blocking work runs off
/// the UI thread.
#[tauri::command]
pub async fn pm_capture(
    duration_secs: u32,
    process: Option<String>,
    label: Option<String>,
) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || capture_blocking(duration_secs, process, label))
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[cfg(target_os = "windows")]
fn capture_blocking(
    duration_secs: u32,
    process: Option<String>,
    label: Option<String>,
) -> serde_json::Value {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let exe = match locate() {
        Some(e) => e,
        None => {
            return serde_json::json!({ "ok": false,
                "error": "PresentMon is not installed alongside GridLock — capture unavailable." })
        }
    };
    let secs = duration_secs.clamp(5, 600);
    let csv = restore::data_dir().join(format!("pm_capture_{}.csv", now_millis()));
    let csv_str = csv.to_string_lossy().to_string();

    let mut c = Command::new(&exe);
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
    if let Some(p) = process.as_deref() {
        c.args(["-process_name", p]);
    }
    c.creation_flags(crate::util::NO_WINDOW);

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
    let _ = std::fs::remove_file(&csv);

    let (ft, gpu) = parse_csv(&content);
    if ft.is_empty() {
        return serde_json::json!({ "ok": false,
            "error": "No frames captured — make sure the game is running and in focus during the capture." });
    }
    let stats = compute_stats(&ft, &gpu);
    let run = CaptureRun {
        id: format!("run-{}", now_millis()),
        captured_at: now_secs(),
        label: label.unwrap_or_else(|| "capture".to_string()),
        process: process.unwrap_or_default(),
        stats: stats.clone(),
    };
    let mut runs = read_runs();
    runs.runs.push(run.clone());
    let _ = write_runs(&runs);
    serde_json::json!({ "ok": true, "run": run })
}

#[cfg(not(target_os = "windows"))]
fn capture_blocking(_: u32, _: Option<String>, _: Option<String>) -> serde_json::Value {
    serde_json::json!({ "ok": false, "error": "PresentMon capture is Windows-only" })
}

#[tauri::command]
pub fn pm_list_runs() -> serde_json::Value {
    serde_json::json!({ "ok": true, "runs": read_runs().runs })
}

/// Δ between a baseline and an after run — the number that lets a lever claim
/// "proven". Positive `avg_fps_delta` / `p1_low_delta` = a real win.
#[tauri::command]
pub fn pm_compare(baseline_id: String, after_id: String) -> serde_json::Value {
    let runs = read_runs();
    let find = |id: &str| runs.runs.iter().find(|r| r.id == id).cloned();
    let (b, a) = match (find(&baseline_id), find(&after_id)) {
        (Some(b), Some(a)) => (b, a),
        _ => return serde_json::json!({ "ok": false, "error": "Run not found" }),
    };
    serde_json::json!({
        "ok": true,
        "avg_fps_delta": a.stats.avg_fps - b.stats.avg_fps,
        "p1_low_delta": a.stats.p1_low_fps - b.stats.p1_low_fps,
        "p01_low_delta": a.stats.p01_low_fps - b.stats.p01_low_fps,
        "baseline": b,
        "after": a,
    })
}

/// Pair a baseline run with an after run, tie them to ONE lever, compute the
/// delta + honest verdict, and persist the result as a saved report card —
/// the headline "before/after proof per lever" artifact.
#[tauri::command]
pub fn pm_report_finalize(
    lever: String,
    label: String,
    baseline_id: String,
    after_id: String,
) -> serde_json::Value {
    let runs = read_runs();
    let find = |id: &str| runs.runs.iter().find(|r| r.id == id).cloned();
    let (b, a) = match (find(&baseline_id), find(&after_id)) {
        (Some(b), Some(a)) => (b, a),
        _ => {
            return serde_json::json!({ "ok": false,
                "error": "Baseline or after run not found — capture both first." })
        }
    };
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
    let mut reports = read_reports();
    reports.reports.push(report.clone());
    let _ = write_reports(&reports);
    serde_json::json!({ "ok": true, "report": report })
}

/// All saved per-lever reports, newest first.
#[tauri::command]
pub fn pm_list_reports() -> serde_json::Value {
    let mut reports = read_reports().reports;
    reports.sort_by_key(|r| std::cmp::Reverse(r.created_at)); // newest first
    serde_json::json!({ "ok": true, "reports": reports })
}

/// Drop one saved report by id.
#[tauri::command]
pub fn pm_report_delete(id: String) -> serde_json::Value {
    let mut reports = read_reports();
    let before = reports.reports.len();
    reports.reports.retain(|r| r.id != id);
    if reports.reports.len() == before {
        return serde_json::json!({ "ok": false, "error": "Report not found" });
    }
    match write_reports(&reports) {
        Ok(()) => serde_json::json!({ "ok": true }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_from_steady_frames() {
        // 10 ms/frame, GPU busy 8 ms ⇒ 100 fps, 80% GPU busy, CPU-bound.
        let ft = vec![10.0; 100];
        let gpu = vec![8.0; 100];
        let s = compute_stats(&ft, &gpu);
        assert!((s.avg_fps - 100.0).abs() < 0.001);
        assert!((s.p1_low_fps - 100.0).abs() < 0.001);
        assert!((s.gpu_busy_pct - 80.0).abs() < 0.001);
        assert_eq!(s.bound, "cpu");
        assert_eq!(s.frames, 100);
    }

    #[test]
    fn one_percent_low_tracks_worst_frames() {
        // 99 fast frames + 1 slow (100 ms) ⇒ avg high, 1% low pinned to the spike.
        let mut ft = vec![5.0; 99];
        ft.push(100.0);
        let s = compute_stats(&ft, &[]);
        assert_eq!(s.bound, "unknown"); // no GPU column
        assert!(s.p1_low_fps <= 10.1, "1% low reflects the 100ms spike: {}", s.p1_low_fps);
        assert!(s.avg_fps > 100.0, "avg dominated by the fast frames: {}", s.avg_fps);
    }

    #[test]
    fn parse_csv_resolves_columns_by_name() {
        let csv = "Application,ProcessID,msBetweenPresents,msGPUActive\n\
                   game.exe,1234,10.0,8.0\n\
                   game.exe,1234,10.0,8.0\n";
        let (ft, gpu) = parse_csv(csv);
        assert_eq!(ft, vec![10.0, 10.0]);
        assert_eq!(gpu, vec![8.0, 8.0]);
    }

    #[test]
    fn parse_csv_without_gpu_column() {
        let csv = "Application,FrameTime\ngame.exe,16.6\ngame.exe,16.6\n";
        let (ft, gpu) = parse_csv(csv);
        assert_eq!(ft, vec![16.6, 16.6]);
        assert!(gpu.is_empty());
    }

    // ── Verdict / delta (the "proven, don't claim" gate) ──────
    fn stats(avg: f64, p1: f64, frames: u64) -> CaptureStats {
        CaptureStats {
            avg_fps: avg,
            p1_low_fps: p1,
            p01_low_fps: p1 * 0.9,
            gpu_busy_pct: 50.0,
            frames,
            bound: "cpu".to_string(),
        }
    }

    #[test]
    fn verdict_improved_on_real_gain() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600), &stats(112.0, 70.0, 3600));
        assert_eq!(v, "improved");
    }

    #[test]
    fn verdict_regressed_when_fps_drops() {
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600), &stats(90.0, 55.0, 3600));
        assert_eq!(v, "regressed");
    }

    #[test]
    fn verdict_neutral_within_noise() {
        // +1% avg, +0.8% low — both under the 2% noise floor.
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600), &stats(101.0, 60.5, 3600));
        assert_eq!(v, "neutral");
    }

    #[test]
    fn verdict_mixed_when_avg_up_but_lows_collapse() {
        // avg +5% but 1% low -20% ⇒ not a clean win, never reported as "improved".
        let (v, _) = classify_delta(&stats(100.0, 60.0, 3600), &stats(105.0, 48.0, 3600));
        assert_eq!(v, "mixed");
    }

    #[test]
    fn verdict_inconclusive_on_short_capture() {
        // A thin baseline can never be upgraded into a claim, however big the delta.
        let (v, _) = classify_delta(&stats(100.0, 60.0, 10), &stats(160.0, 90.0, 3600));
        assert_eq!(v, "inconclusive");
    }

    #[test]
    fn delta_percentages_are_baseline_relative() {
        let d = compute_delta(&stats(100.0, 50.0, 3600), &stats(120.0, 60.0, 3600));
        assert!((d.avg_fps - 20.0).abs() < 1e-9);
        assert!((d.avg_fps_pct - 20.0).abs() < 1e-9);
        assert!((d.p1_low_pct - 20.0).abs() < 1e-9);
    }
}
