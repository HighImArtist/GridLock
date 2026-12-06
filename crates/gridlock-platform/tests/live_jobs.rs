//! The features that are not a switch, a lever or an action, on a real
//! system: the file scanner, quarantine, the download watcher and the
//! latency test.
//!
//!   GRIDLOCK_LIVE=1 GRIDLOCK_THROWAWAY=yes cargo test -p gridlock-platform --test live_jobs -- --ignored --nocapture --test-threads=1
//!
//! It writes test files into this account's Downloads folder and uses the
//! network, so it belongs on a throwaway machine.

use gridlock_platform::scan::{self, interceptor, quarantine};
use gridlock_platform::{Platform, config_digest};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn live() -> bool {
    std::env::var("GRIDLOCK_LIVE").is_ok_and(|v| v == "1") && std::env::var("GRIDLOCK_THROWAWAY").is_ok_and(|v| v == "yes")
}

/// This account's Downloads folder, made when the machine is too fresh to have one.
fn downloads(p: &Platform) -> PathBuf {
    #[cfg(not(windows))]
    if let Some(home) = std::env::var_os("HOME") {
        let _ = std::fs::create_dir_all(PathBuf::from(home).join("Downloads"));
    }
    interceptor::watch_dirs(p).into_iter().find(|d| d.ends_with("Downloads")).expect("a Downloads folder")
}

/// The harmless test file every antivirus program is built to recognise.
fn eicar() -> String {
    // Kept in two halves so this source file is not itself flagged.
    format!("{}{}", r"X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-", "ANTIVIRUS-TEST-FILE!$H+H*")
}

#[test]
#[ignore]
fn scanner_and_quarantine() {
    if !live() {
        return;
    }
    let p = Platform::real();
    let dir = downloads(&p).join("gl-live-jobs");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // A plain text file: scanned, nothing wrong, checksum compared.
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let v = scan::scan_file(&p, &notes.to_string_lossy(), None);
    println!("LIVE scan notes.txt: level={} engine={} headline={}", v["level"], v["engine_name"], v["headline"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["sha256"], config_digest("hello"));
    assert!(!matches!(v["level"].as_str(), Some("suspicious" | "malicious")), "a text file is not a threat: {v}");
    let v = scan::scan_file(&p, &notes.to_string_lossy(), Some(&config_digest("hello")));
    println!("LIVE checksum that matches: {}", v["checksum"]);
    let wrong = scan::scan_file(&p, &notes.to_string_lossy(), Some(&config_digest("something else")));
    println!("LIVE checksum that does not match: {} level={}", wrong["checksum"], wrong["level"]);
    assert_ne!(v["checksum"], wrong["checksum"], "a wrong checksum is told apart from a right one");
    assert_ne!(v["level"], wrong["level"], "a wrong checksum changes the verdict");
    assert_eq!(scan::scan_file(&p, "notes.txt", None)["ok"], false, "a path that is not complete is refused");
    assert_eq!(scan::scan_file(&p, &notes.to_string_lossy(), Some("abc"))["ok"], false, "a checksum that is not one is refused");

    // The antivirus test file. Windows' own protection may take it away first.
    let test_virus = dir.join("gl-eicar-test.com");
    match std::fs::write(&test_virus, eicar()) {
        Err(e) => println!("LIVE the antivirus test file could not even be written (the system's own protection): {e}"),
        Ok(()) => {
            let v = scan::scan_file(&p, &test_virus.to_string_lossy(), None);
            println!("LIVE scan of the antivirus test file: level={} headline={} engine={}", v["level"], v["headline"], v["defender"]);
            if v["ok"] == true {
                let found = v["defender"].to_string().to_lowercase().contains("eicar")
                    || v["headline"].to_string().to_lowercase().contains("eicar");
                assert!(found || v["level"] != "clean", "the antivirus test file must not come back clean: {v}");
            } else {
                println!("LIVE the file was gone before the scan (the system's own protection): {}", v["error"]);
            }
            let _ = std::fs::remove_file(&test_virus);
        }
    }

    // Quarantine: away, listed, back with the same content, away again, deleted.
    let tool = dir.join("gl-sample-tool.exe");
    let body = "MZ this is not a real program, only a test file for GridLock's quarantine";
    std::fs::write(&tool, body).unwrap();
    let ids = |p: &Platform| -> Vec<String> {
        let v = quarantine::list(p);
        v["entries"]
            .as_array()
            .or(v["items"].as_array())
            .or(v.as_array())
            .map(|a| a.iter().filter_map(|e| e["id"].as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    let before = ids(&p);
    let r = quarantine::quarantine_file(&p, &tool.to_string_lossy(), "warn", "live test");
    println!("LIVE quarantine: ok={} {}", r.ok, r.message);
    assert!(r.ok && !tool.exists(), "{}", r.message);
    let after = ids(&p);
    let id = after.iter().find(|i| !before.contains(i)).expect("the file is listed in quarantine").clone();
    let stored = quarantine::store_dir(&p).unwrap();
    let readable = walk(&stored).iter().any(|f| std::fs::read(f).is_ok_and(|b| b.starts_with(body.as_bytes())));
    assert!(!readable, "a quarantined file is not kept in a form that can be run");
    let r = quarantine::restore(&p, &id);
    println!("LIVE restore: ok={} {}", r.ok, r.message);
    assert!(r.ok && std::fs::read_to_string(&tool).is_ok_and(|t| t == body), "{}", r.message);
    assert!(!ids(&p).contains(&id));
    let r = quarantine::quarantine_file(&p, &tool.to_string_lossy(), "warn", "live test");
    assert!(r.ok, "{}", r.message);
    let id = ids(&p).into_iter().find(|i| !before.contains(i)).expect("listed again");
    assert!(!quarantine::restore(&p, "../../etc/passwd").ok, "an id that is not one is refused");
    let r = quarantine::delete(&p, &id);
    println!("LIVE delete from quarantine: ok={} {}", r.ok, r.message);
    assert!(r.ok && !ids(&p).contains(&id) && !tool.exists(), "{}", r.message);
    let _ = std::fs::remove_dir_all(&dir);
    println!("LIVE scanner and quarantine passed");
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().is_dir() { out.extend(walk(&e.path())) } else { out.push(e.path()) }
        }
    }
    out
}

/// The watcher notices a program that appears in Downloads, without being told.
#[test]
#[ignore]
fn the_watcher_sees_a_new_download() {
    if !live() {
        return;
    }
    let p = Arc::new(Platform::real());
    let dir = downloads(&p);
    let file = dir.join("gl-live-watch-test.exe");
    let _ = std::fs::remove_file(&file);
    let r = interceptor::start(p.clone());
    println!("LIVE watcher on: ok={} {}", r.ok, r.message);
    assert!(r.ok && interceptor::is_running(), "{}", r.message);
    let _ = interceptor::drain();
    // Give it one round to learn what is already there.
    std::thread::sleep(Duration::from_secs(4));
    std::fs::write(&file, "MZ not a real program: a test file for GridLock's download watcher").unwrap();
    let started = Instant::now();
    let mut seen = None;
    while started.elapsed() < Duration::from_secs(90) && seen.is_none() {
        std::thread::sleep(Duration::from_secs(1));
        seen = interceptor::drain()
            .into_iter()
            .find(|e| e.detail.contains("gl-live-watch-test") || e.verdict.as_ref().is_some_and(|v| v.name.contains("gl-live-watch-test")));
    }
    let r = interceptor::stop();
    println!("LIVE watcher off: ok={} {}", r.ok, r.message);
    let _ = std::fs::remove_file(&file);
    let e = seen.expect("the watcher reported the new file within 90 s");
    println!("LIVE the watcher reported it after {:?}: {} / {} ({})", started.elapsed(), e.action, e.detail, e.level);
    assert!(r.ok && !interceptor::is_running());
}

/// The bufferbloat test against the real internet.
#[test]
#[ignore]
fn the_latency_test_measures_this_connection() {
    if !live() {
        return;
    }
    let p = Platform::real();
    let v = gridlock_platform::latency::saved::run_and_record(&p);
    let last = &v["last"];
    println!(
        "LIVE latency test: error={} grade={} idle={} ms, download={} Mbit/s, upload={} Mbit/s",
        v["error"], last["grade"], last["idle_ms"], last["down_mbps"], last["up_mbps"]
    );
    println!(
        "LIVE latency test, everything it kept: {}",
        serde_json::to_string(last).unwrap_or_default().chars().take(600).collect::<String>()
    );
    // A data-centre address shared with many others is often turned away by
    // the speed-test server. GridLock has to say so and stop; there is
    // nothing to measure then.
    if v["error"].as_str().is_some_and(|e| e.contains("HTTP 429")) {
        println!("LIVE SKIP: the speed-test server limits this address; GridLock stopped and said so");
        return;
    }
    assert!(v["error"].is_null(), "{}", v["error"]);
    assert!(last.is_object(), "a result was kept: {v}");
    assert!(v["history"].as_array().is_some_and(|h| !h.is_empty()), "the result is in the history");
}
