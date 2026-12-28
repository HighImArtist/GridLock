//! NVIDIA driver updates against the real thing: NVIDIA's look-up service,
//! its download servers, Windows' signature check and the installer itself.
//!
//!   GRIDLOCK_LIVE=1 cargo test -p gridlock-platform --test live_nvidia -- --ignored --nocapture
//!
//! The Windows test downloads about 1 GB and opens NVIDIA's installer: it
//! also needs GRIDLOCK_THROWAWAY=yes, and belongs on a throwaway machine.

use gridlock_platform::nvdriver;

fn live() -> bool {
    std::env::var("GRIDLOCK_LIVE").is_ok_and(|v| v == "1")
}

/// Read-only: what the Drivers page would show on this PC.
#[test]
#[ignore = "asks NVIDIA; needs GRIDLOCK_LIVE=1"]
fn status_of_this_pc() {
    if !live() {
        return;
    }
    let p = gridlock_platform::Platform::real();
    println!("STATUS {}", serde_json::to_string_pretty(&nvdriver::status(&p, true)).unwrap());
}

/// NVIDIA knows a driver for cards old and new, on both systems.
#[test]
#[ignore = "asks NVIDIA; needs GRIDLOCK_LIVE=1"]
fn nvidia_answers_for_real_cards() {
    if !live() {
        return;
    }
    for (card, os, ext) in [
        ("NVIDIA GeForce RTX 5060 Ti", nvdriver::OS_WINDOWS_11, ".exe"),
        ("NVIDIA GeForce RTX 4070 SUPER", nvdriver::OS_WINDOWS_11, ".exe"),
        ("NVIDIA GeForce RTX 3060", nvdriver::OS_WINDOWS_10, ".exe"),
        ("NVIDIA GeForce GTX 1060 6GB", nvdriver::OS_WINDOWS_10, ".exe"),
        ("NVIDIA GeForce RTX 4070 Laptop GPU", nvdriver::OS_WINDOWS_11, ".exe"),
        ("GB206 [GeForce RTX 5060 Ti]", nvdriver::OS_LINUX, ".run"),
        ("NVIDIA GeForce RTX 3060", nvdriver::OS_LINUX, ".run"),
    ] {
        let o = nvdriver::lookup(card, os).unwrap_or_else(|e| panic!("{card} on {os}: {e}"));
        println!("{card} / os {os}: {} · {} · {} · {}", o.version, o.date, o.size, o.url);
        assert!(!nvdriver::version_key(&o.version).is_empty(), "{card}: version {:?}", o.version);
        assert!(nvdriver::download_allowed(&o.url, ext), "{card}: {}", o.url);
    }
    let err = nvdriver::lookup("Microsoft Basic Display Adapter", nvdriver::OS_WINDOWS_11).unwrap_err();
    println!("unknown card: {err}");
    assert!(err.contains("not on NVIDIA's list"));
}

/// The Windows update, step by step, on a machine without an NVIDIA card:
/// download, signature, a changed copy is refused, the installer starts.
#[cfg(windows)]
#[test]
#[ignore = "downloads 1 GB and opens NVIDIA's installer; needs GRIDLOCK_LIVE=1 and GRIDLOCK_THROWAWAY=yes"]
fn windows_download_is_checked_and_the_installer_opens() {
    use std::io::{Seek, SeekFrom, Write};
    if !live() || std::env::var("GRIDLOCK_THROWAWAY").as_deref() != Ok("yes") {
        return;
    }
    let offer = nvdriver::lookup("NVIDIA GeForce RTX 5060 Ti", nvdriver::this_os()).expect("lookup");
    println!("offer: {} ({}) {}", offer.version, offer.size, offer.url);
    let dir = std::env::temp_dir().join("gridlock-nvidia-live");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("older-driver.exe"), b"left over").unwrap();

    let started = std::time::Instant::now();
    let path = nvdriver::download(&offer, &dir, ".exe").expect("download");
    let size = std::fs::metadata(&path).unwrap().len();
    println!("downloaded {} ({}) in {:?}", path.display(), nvdriver::human(size), started.elapsed());
    assert!(size > 300 * 1024 * 1024, "an NVIDIA driver is hundreds of MB, this is {size} bytes");
    assert!(!dir.join("older-driver.exe").exists(), "the earlier download is cleared away");
    assert!(nvdriver::progress().is_none(), "no progress is shown once the download is over");

    // A second call finds the file and does not fetch it again.
    let again = std::time::Instant::now();
    assert_eq!(nvdriver::download(&offer, &dir, ".exe").expect("second call"), path);
    assert!(again.elapsed().as_secs() < 5);

    let lock = nvdriver::verify_nvidia(&path).expect("NVIDIA's own file passes");
    // While GridLock holds the file, nobody can change it.
    assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err(), "the checked file can't be written to");
    drop(lock);
    println!("signature: valid, signed by NVIDIA Corporation");

    // One changed byte in a copy: Windows no longer trusts it.
    let copy = dir.join("changed.exe");
    std::fs::copy(&path, &copy).unwrap();
    let mut f = std::fs::OpenOptions::new().write(true).open(&copy).unwrap();
    f.seek(SeekFrom::Start(size / 2)).unwrap();
    f.write_all(b"GridLock was here").unwrap();
    drop(f);
    let refused = nvdriver::verify_nvidia(&copy).expect_err("a changed file is refused");
    println!("changed copy: {refused}");
    // A program that is signed, but not by NVIDIA.
    let other = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32").join("notepad.exe");
    let refused = nvdriver::verify_nvidia(&other).expect_err("someone else's program is refused");
    println!("notepad.exe: {refused}");
    assert!(refused.contains("not by NVIDIA"), "{refused}");
    // No card in this machine: the action says so and fetches nothing.
    let p = gridlock_platform::Platform::real();
    if nvdriver::card(&p).is_none() {
        let r = gridlock_platform::actions::run(&p, "win.nvidia.driver-install", None, false);
        println!("action without a card: {}", r.message);
        assert!(!r.ok && r.message.contains("No NVIDIA graphics card"));
    }

    // NVIDIA's installer really starts.
    let pid = nvdriver::start_program(&path).expect("the installer starts");
    println!("installer started, pid {pid}");
    std::thread::sleep(std::time::Duration::from_secs(20));
    let list = std::process::Command::new("tasklist").args(["/FO", "CSV", "/NH"]).output().unwrap();
    let list = String::from_utf8_lossy(&list.stdout).to_lowercase();
    let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
    let running = list.contains(&name[..name.len().min(20)]) || list.contains("setup.exe");
    println!("installer running after 20 s: {running}");
    let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
    let _ = std::process::Command::new("taskkill").args(["/IM", "setup.exe", "/T", "/F"]).output();
    assert!(pid != 0 && running, "NVIDIA's installer should be running");
    let _ = std::fs::remove_dir_all(&dir);
}
