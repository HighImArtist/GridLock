//! Linux captures from MangoHud frame-time logs. GridLock can't hook a game
//! that is already running, so the user starts MangoHud logging in the game
//! (its log key, Shift+F2 by default) and GridLock picks up the CSV MangoHud
//! writes to its configured `output_folder`. Only files created after the
//! click and named after the chosen program count; only the first
//! `duration` seconds of the log are used.

use super::*;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".config")))
}

/// `output_folder=` from MangoHud.conf text, with `~` / `$HOME` expanded.
pub fn parse_output_folder(conf: &str, home: &Path) -> Option<PathBuf> {
    let v = conf
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("output_folder"))
        .filter_map(|r| r.trim_start().strip_prefix('='))
        .next_back()?;
    let v = v.trim().trim_matches('"');
    let p = if let Some(rest) = v.strip_prefix("~/") {
        home.join(rest)
    } else if let Some(rest) = v.strip_prefix("$HOME/") {
        home.join(rest)
    } else {
        PathBuf::from(v)
    };
    (p.is_absolute() && !v.contains("..")).then_some(p)
}

pub fn output_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let conf = std::fs::read_to_string(config_home()?.join("MangoHud/MangoHud.conf")).ok()?;
    parse_output_folder(&conf, &home)
}

pub fn installed() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if ["/usr/bin/mangohud", "/usr/local/bin/mangohud"].iter().any(|p| Path::new(p).exists()) {
        return true;
    }
    let layers = ["/usr/share/vulkan/implicit_layer.d", "/etc/vulkan/implicit_layer.d"].map(PathBuf::from);
    let has_layer = layers.iter().chain(std::iter::once(&home.join(".local/share/vulkan/implicit_layer.d"))).any(|d| {
        std::fs::read_dir(d)
            .map(|r| r.flatten().any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().contains("mangohud")))
            .unwrap_or(false)
    });
    has_layer
        || [PathBuf::from("/var/lib/flatpak/runtime"), home.join(".local/share/flatpak/runtime")]
            .iter()
            .any(|d| d.join("org.freedesktop.Platform.VulkanLayer.MangoHud").exists())
}

pub fn status() -> Value {
    if !installed() {
        return json!({ "ok": true, "available": false, "tool": TOOL,
            "why": "MangoHud isn't installed. Install it from your distribution (package mangohud) or Flathub, then start games with it (Steam launch option: mangohud %command%)." });
    }
    match output_folder() {
        Some(f) => json!({ "ok": true, "available": true, "tool": TOOL, "folder": f.to_string_lossy() }),
        None => json!({ "ok": true, "available": false, "tool": TOOL,
            "why": "MangoHud is installed but has nowhere to write logs. Add a line like output_folder=~/mangohud-logs to ~/.config/MangoHud/MangoHud.conf (and create that folder), then restart the game." }),
    }
}

/// Frames from a MangoHud CSV: two lines of system info, then a header with
/// `frametime` (ms), usually `gpu_load` (%) and `elapsed` (ns since start).
pub fn parse_log(content: &str, max_secs: f64) -> Vec<Frame> {
    let lines: Vec<&str> = content.lines().collect();
    let Some(h) = lines.iter().position(|l| l.split(',').any(|c| c.trim() == "frametime")) else { return Vec::new() };
    let cols: Vec<&str> = lines[h].split(',').map(str::trim).collect();
    let idx = |n: &str| cols.iter().position(|c| *c == n);
    let (Some(ft_i), gpu_i, el_i) = (idx("frametime"), idx("gpu_load"), idx("elapsed")) else { return Vec::new() };
    let mut out = Vec::new();
    let mut t0: Option<f64> = None;
    let mut acc = 0.0;
    for l in &lines[h + 1..] {
        let f: Vec<&str> = l.split(',').map(str::trim).collect();
        let Some(ft) = f.get(ft_i).and_then(|x| x.parse::<f64>().ok()).filter(|x| *x > 0.0 && *x < 10_000.0) else { continue };
        let t = match el_i.and_then(|i| f.get(i)).and_then(|x| x.parse::<f64>().ok()) {
            Some(ns) => {
                let s = ns / 1e9;
                s - *t0.get_or_insert(s)
            }
            None => {
                acc += ft / 1000.0;
                acc
            }
        };
        if t > max_secs {
            break;
        }
        let gpu_ms = gpu_i.and_then(|i| f.get(i)).and_then(|x| x.parse::<f64>().ok()).map(|pct| ft * pct.clamp(0.0, 100.0) / 100.0);
        out.push(Frame { t: Some(t), ft_ms: ft, gpu_ms, sync: None });
    }
    out
}

/// A log for `process` created after `since`, or None.
fn newest_log(folder: &Path, process: &str, since: SystemTime) -> Option<(PathBuf, u64)> {
    let want = process.to_ascii_lowercase();
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let m = e.metadata().ok()?;
            let fresh = m.modified().ok()? >= since;
            (m.is_file() && fresh && name.ends_with(".csv") && !name.ends_with("_summary.csv") && name.starts_with(&want))
                .then(|| (e.path(), m.len(), m.modified().ok()))
        })
        .max_by_key(|x| x.2)
        .map(|(p, len, _)| (p, len))
}

pub fn capture(dir: &Path, duration_secs: u32, process: Option<String>, label: Option<String>) -> Value {
    let Some(process) = process.map(|p| p.trim().to_string()).filter(|p| valid_process(p)) else {
        return json!({ "ok": false, "error": "Enter the game's program name as MangoHud logs it (for example cs2, or Cyberpunk2077.exe for a Proton game)." });
    };
    let Some(folder) = output_folder() else {
        return json!({ "ok": false, "error": "MangoHud has no output_folder set, so there's no log to read." });
    };
    let secs = duration_secs.clamp(5, 600);
    let since = SystemTime::now();
    let deadline = Instant::now() + Duration::from_secs(secs as u64 + 120);
    // Wait for a log to appear and stop growing (MangoHud writes as it goes).
    let mut last: Option<(PathBuf, u64)> = None;
    let mut steady = 0;
    let found = loop {
        if Instant::now() > deadline {
            break last.map(|l| l.0);
        }
        std::thread::sleep(Duration::from_secs(1));
        let cur = newest_log(&folder, &process, since);
        match (&cur, &last) {
            (Some(c), Some(l)) if c == l => {
                steady += 1;
                if steady >= 3 {
                    break Some(c.0.clone());
                }
            }
            _ => steady = 0,
        }
        last = cur;
    };
    let Some(log) = found else {
        return json!({ "ok": false, "error": format!("No MangoHud log for {process} appeared in {}. In the game, press MangoHud's log key (Shift+F2 by default) to start logging, wait about {secs} seconds, and press it again.", folder.display()) });
    };
    let Ok(content) = std::fs::read_to_string(&log) else {
        return json!({ "ok": false, "error": "Couldn't read the MangoHud log." });
    };
    let frames = parse_log(&content, secs as f64);
    if frames.is_empty() {
        return json!({ "ok": false, "error": format!("The MangoHud log for {process} has no frame times.") });
    }
    let run_id = format!("run-{}", now_millis());
    let keep_dir = dir.join("pm_captures");
    let kept = std::fs::create_dir_all(&keep_dir).ok().and_then(|_| {
        let dest = keep_dir.join(format!("{run_id}.csv"));
        std::fs::copy(&log, &dest).ok().map(|_| dest.to_string_lossy().to_string())
    });
    prune_captures(&keep_dir, 20);
    let run = CaptureRun {
        id: run_id,
        captured_at: now_secs(),
        label: label.unwrap_or_else(|| "capture".into()),
        process,
        stats: compute_stats(&frames),
        csv: kept,
    };
    store_run(dir, run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_mangohud_logs() {
        let home = Path::new("/home/u");
        assert_eq!(parse_output_folder("# c\noutput_folder = ~/logs\n", home), Some(PathBuf::from("/home/u/logs")));
        assert_eq!(parse_output_folder("output_folder=/tmp/x\n", home), Some(PathBuf::from("/tmp/x")));
        assert_eq!(parse_output_folder("#output_folder=/tmp/x\n", home), None);
        assert_eq!(parse_output_folder("output_folder=rel/x\n", home), None);
        let mut csv = String::from(
            "os,cpu,gpu,ram,kernel,driver,cpu_scheduler\nArch,i5,RTX,32,6.9,nvidia,\nfps,frametime,cpu_load,gpu_load,cpu_temp,gpu_temp,elapsed\n",
        );
        for i in 0..1200u64 {
            // 100 fps steady, GPU at 97%, 10 ms apart.
            csv.push_str(&format!("100,10.0,40,97,60,70,{}\n", 1_000_000_000 + i * 10_000_000));
        }
        let frames = parse_log(&csv, 6.0);
        assert!(frames.len() > 590 && frames.len() <= 601, "{}", frames.len());
        let s = compute_stats(&frames);
        assert!((s.avg_fps - 100.0).abs() < 0.5);
        assert_eq!(s.bound, "gpu");
        assert!(parse_log("no header here\n1,2,3\n", 60.0).is_empty());
    }
}
