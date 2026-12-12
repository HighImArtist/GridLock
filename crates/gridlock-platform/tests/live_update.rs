//! Live checks of the updater (1.3.0) on a real machine.
//!
//! * `github_over_https`: GitHub's release downloads work with this system's
//!   TLS (SChannel on Windows, rustls on Linux), and the newest release's
//!   update file is either signed with GridLock's key or, before 1.3.0 is
//!   out, missing (and said so).
//! * Windows, `GRIDLOCK_SETUP=<GridLock-Setup-x86_64.exe built in this run>`:
//!   GridLock's own launch path (save, lock, check, start `/S /RELAUNCH`)
//!   installs it and GridLock comes back up.
//! * Linux, as root, `GRIDLOCK_ARCHIVE=<gridlock-linux-x86_64.tar.gz built in
//!   this run>`: the helper's install path puts every file in place.
//! * `GRIDLOCK_UPDATE_TO=<version>` (after that version is released, on a
//!   build with a lower version): the whole update, download included.
//!
//! Never part of a normal test run (ignored, and a no-op without
//! `GRIDLOCK_LIVE=1`). Run by the live check workflows.

use gridlock_platform::update;

fn live() -> bool {
    std::env::var_os("GRIDLOCK_LIVE").is_some_and(|v| v == "1")
}

#[test]
#[ignore]
fn github_over_https() {
    if !live() {
        return;
    }
    // Every release since 1.0.1 has SHA256SUMS: the redirect to GitHub's
    // download host and the TLS of this system both work.
    let sums = update::release_file("v1.2.0", "SHA256SUMS", 64 * 1024).expect("download SHA256SUMS of v1.2.0");
    let text = String::from_utf8_lossy(&sums);
    println!("LIVE v1.2.0 SHA256SUMS: {} lines", text.lines().count());
    assert!(text.contains("gridlock-linux-x86_64.tar.gz"), "{text}");
    match update::fetch_latest() {
        Ok(m) => {
            println!("LIVE newest release {} is signed with GridLock's key; files: {:?}", m.version, m.files.keys().collect::<Vec<_>>());
            assert!(m.files.contains_key("windows-x86_64") && m.files.contains_key("linux-x86_64"));
        }
        Err(e) => {
            println!("LIVE newest release has no update file yet: {e}");
            assert!(e.contains("releases before 1.3.0"), "{e}");
        }
    }
}

#[cfg(windows)]
fn installed_version() -> Option<String> {
    match gridlock_platform::windows::io::reg_read(
        "HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GridLock",
        "DisplayVersion",
    ) {
        Ok(Some(gridlock_core::Value::Text(v))) => Some(v),
        _ => None,
    }
}

#[cfg(windows)]
fn gridlock_running() -> bool {
    let out = std::process::Command::new(format!("{}\\tasklist.exe", gridlock_platform::windows::system_dir()))
        .args(["/FI", "IMAGENAME eq gridlock.exe", "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase())
        .unwrap_or_default();
    out.contains("gridlock.exe")
}

/// Wait for the Setup to finish and GridLock to start again, then close it.
#[cfg(windows)]
fn wait_installed_and_relaunched(version: &str) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while installed_version().as_deref() != Some(version) {
        assert!(std::time::Instant::now() < end, "Settings > Apps never showed GridLock {version} (now {:?})", installed_version());
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    println!("LIVE installed: GridLock {version}");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while !gridlock_running() {
        assert!(std::time::Instant::now() < end, "GridLock did not start again after the update");
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    println!("LIVE GridLock started again after the update");
    let _ = std::process::Command::new(format!("{}\\taskkill.exe", gridlock_platform::windows::system_dir()))
        .args(["/F", "/IM", "gridlock.exe"])
        .status();
}

#[cfg(windows)]
#[test]
#[ignore]
fn setup_started_by_gridlock_installs_and_relaunches() {
    if !live() {
        return;
    }
    let Some(setup) = std::env::var_os("GRIDLOCK_SETUP") else { return };
    let bytes = std::fs::read(&setup).expect("read the Setup");
    let sha = update::sha256_hex(&bytes);
    // A checksum that doesn't match: refused, nothing started.
    let r = update::run_setup(&bytes, &"0".repeat(64), update::current());
    println!("LIVE wrong checksum: ok={} {}", r.ok, r.message);
    assert!(!r.ok);
    assert!(installed_version().is_none(), "GridLock is installed before the test: {:?}", installed_version());
    let r = update::run_setup(&bytes, &sha, update::current());
    println!("LIVE start: ok={} {}", r.ok, r.message);
    assert!(r.ok && r.detail["quit_for_update"] == true, "{}", r.message);
    wait_installed_and_relaunched(update::current());
    println!("LIVE Setup started by GridLock passed");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore]
fn helper_installs_a_release_archive() {
    use std::os::unix::fs::PermissionsExt;
    if !live() {
        return;
    }
    let Some(archive) = std::env::var_os("GRIDLOCK_ARCHIVE") else { return };
    assert!(gridlock_platform::linux::io::is_root(), "run this test as root");
    let bytes = std::fs::read(&archive).expect("read the archive");
    // A cut-off archive is refused and leaves nothing half-installed.
    let before = std::fs::metadata("/usr/bin/gridlock").ok().map(|m| m.len());
    assert!(update::install_linux_archive("gridlock-linux-x86_64.tar.gz", &bytes[..bytes.len() / 2]).is_err());
    assert_eq!(std::fs::metadata("/usr/bin/gridlock").ok().map(|m| m.len()), before, "a failed update changed /usr/bin/gridlock");
    assert!(update::install_linux_archive("../x.tar.gz", &bytes).is_err());
    update::install_linux_archive("gridlock-linux-x86_64.tar.gz", &bytes).expect("install");
    for (path, mode) in [
        ("/usr/bin/gridlock", 0o755),
        ("/usr/libexec/gridlock/gridlock-helper", 0o755),
        ("/usr/share/polkit-1/actions/io.github.highimartist.gridlock.policy", 0o644),
        ("/usr/share/applications/gridlock.desktop", 0o644),
        ("/usr/share/doc/gridlock/LICENSE", 0o644),
    ] {
        let m = std::fs::symlink_metadata(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(m.is_file(), "{path}");
        assert_eq!(m.permissions().mode() & 0o7777, mode, "{path}");
        use std::os::unix::fs::MetadataExt;
        assert_eq!((m.uid(), m.gid()), (0, 0), "{path} is not root's");
    }
    assert!(!std::path::Path::new("/var/lib/gridlock/update").exists(), "the work folder was left behind");
    let out = std::process::Command::new("/usr/bin/gridlock").arg("--version").output().expect("run gridlock --version");
    let v = String::from_utf8_lossy(&out.stdout);
    println!("LIVE installed: {}", v.trim());
    assert_eq!(v.trim(), format!("gridlock {}", update::current()));
    println!("LIVE helper install from archive passed");
}

/// The whole update from GitHub, on a build whose version is lower than the
/// newest release: Windows through `win.update.install`, Linux through the
/// helper (this test runs as root, as the helper does).
#[test]
#[ignore]
fn update_from_github() {
    if !live() {
        return;
    }
    let Some(to) = std::env::var("GRIDLOCK_UPDATE_TO").ok() else { return };
    println!("LIVE updating {} -> {to}", update::current());
    let p = gridlock_platform::Platform::real();
    let id = if cfg!(windows) { "win.update.install" } else { "linux.update.install" };
    // An older or equal version is refused before anything is downloaded.
    assert!(!gridlock_platform::actions::run(&p, id, Some(update::current()), true).ok);
    #[cfg(windows)]
    {
        let r = gridlock_platform::actions::run(&p, id, Some(&to), false);
        println!("LIVE update: ok={} {}", r.ok, r.message);
        assert!(r.ok, "{}", r.message);
        wait_installed_and_relaunched(&to);
    }
    #[cfg(target_os = "linux")]
    {
        let r = gridlock_platform::actions::run(&p, id, Some(&to), true);
        println!("LIVE update: ok={} {}", r.ok, r.message);
        assert!(r.ok, "{}", r.message);
        let out = std::process::Command::new("/usr/bin/gridlock").arg("--version").output().expect("run gridlock --version");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("gridlock {to}"));
    }
    println!("LIVE update from GitHub passed");
}
