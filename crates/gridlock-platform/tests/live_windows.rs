//! Live check on a real Windows machine: the DeBloater's "Remove package"
//! (winget) from install to gone, through GridLock's own actions.
//!
//! It installs Notepad++ with GridLock's installer action, checks that the
//! "Installed programs" list shows it, removes it with the remove action and
//! checks that it is gone. A PC that already has Notepad++ is left alone.
//!
//! Never part of a normal test run (ignored, and a no-op without
//! `GRIDLOCK_LIVE=1`). Run by the "Windows live check" workflow:
//!
//! `GRIDLOCK_LIVE=1 cargo test -p gridlock-platform --test live_windows -- --ignored --nocapture`
#![cfg(windows)]

use gridlock_platform::windows::apps::winget_installed;
use gridlock_platform::{Platform, actions, debloat};

const KEY: &str = "notepadpp";
const PACKAGE: &str = "notepad++.notepad++";
const REMOVE: &str = "win.debloat.winget-remove";

#[test]
#[ignore]
fn winget_remove_round_trip() {
    if std::env::var_os("GRIDLOCK_LIVE").is_none_or(|v| v != "1") {
        return;
    }
    assert_eq!(debloat::winget_package(KEY).map(|(p, _)| p.to_ascii_lowercase()).as_deref(), Some(PACKAGE));
    let p = Platform::real();
    let before = match winget_installed() {
        Ok(ids) => ids,
        Err(e) => {
            println!("LIVE SKIP: winget can't list installed programs here: {e}");
            return;
        }
    };
    println!("LIVE winget lists {} installed programs", before.len());
    if before.iter().any(|id| id == PACKAGE) {
        println!("LIVE SKIP: Notepad++ is already installed on this PC; not removing a program that was here first");
        return;
    }

    let r = actions::run(&p, "win.debloat.install", Some(KEY), false);
    println!("LIVE install: ok={} {}", r.ok, r.message);
    assert!(r.ok, "{}", r.message);
    let installed = winget_installed().expect("list after install");
    assert!(installed.iter().any(|id| id == PACKAGE), "winget does not list Notepad++ after installing it");
    let listed = debloat::programs(&p);
    println!("LIVE installed programs: {}", listed["programs"]);
    assert!(listed["programs"].as_array().is_some_and(|a| a.iter().any(|x| x["id"] == KEY)), "{listed}");

    let r = actions::run(&p, REMOVE, Some(KEY), false);
    println!("LIVE remove: ok={} {}", r.ok, r.message);
    assert!(r.ok && r.message.starts_with("Removed"), "{}", r.message);
    let after = winget_installed().expect("list after remove");
    assert!(!after.iter().any(|id| id == PACKAGE), "Notepad++ is still listed after removing it");

    // Removing what is not there says so instead of failing.
    let r = actions::run(&p, REMOVE, Some(KEY), false);
    println!("LIVE remove again: ok={} {}", r.ok, r.message);
    assert!(r.ok && r.message.contains("not installed"), "{}", r.message);

    // What may not be named is refused before winget is started.
    for bad in ["vcredist64", "Notepad++.Notepad++", "nope"] {
        assert!(!actions::run(&p, REMOVE, Some(bad), false).ok, "{bad}");
    }
    println!("LIVE winget remove round trip passed");
}
