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

/// VPN Manager on real Windows with WireGuard for Windows: import, connect
/// (the tunnel service runs), disconnect, forget. The server in the config
/// does not exist, so no traffic flows; "Block untunneled traffic" is left
/// off here because it would cut this machine off from the network.
#[test]
#[ignore]
fn vpn_tunnel_round_trip() {
    use gridlock_core::protocol::Request;
    use gridlock_platform::{config_digest, handle_request};
    if std::env::var_os("GRIDLOCK_LIVE").is_none_or(|v| v != "1") {
        return;
    }
    if !gridlock_platform::windows::vpn::wireguard_exe().is_some_and(|e| e.is_file()) {
        println!("LIVE SKIP: WireGuard for Windows is not installed here");
        return;
    }
    let p = Platform::real();
    const NAME: &str = "gltest";
    // The sample keys from WireGuard's own documentation.
    const KEY: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
    const PEER: &str = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";
    let conf = |extra: &str| {
        format!(
            "[Interface]\nPrivateKey = {KEY}\nAddress = 10.88.0.2/24\n{extra}\n[Peer]\nPublicKey = {PEER}\nEndpoint = 192.0.2.1:51820\nAllowedIPs = 10.88.0.0/24\n"
        )
    };
    let ask = |req: Request, input: Option<String>| handle_request(&p, req, move || input.ok_or_else(|| "no input".to_string()));
    let service = || {
        let out = std::process::Command::new("sc.exe").args(["query", &format!("WireGuardTunnel${NAME}")]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let wait_for = |what: &str, done: &dyn Fn() -> bool| {
        for _ in 0..30 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        panic!("{what}: not within 30 s\n{}", service());
    };
    // Left over from an earlier run.
    let _ = ask(Request::VpnDown { name: NAME.into() }, None);
    let _ = ask(Request::VpnForget { name: NAME.into() }, None);

    // A config that would run a command is refused and not stored.
    let evil = conf("PostUp = cmd /c echo owned > C:\\gl-owned.txt");
    let r = ask(Request::VpnImport { name: "glevil".into(), sha256: config_digest(&evil) }, Some(evil));
    println!("LIVE import with PostUp: ok={} {}", r.ok, r.message);
    assert!(!r.ok && !p.vpn_status().configs.iter().any(|c| c == "glevil"));
    // A config that changed after it was approved is refused too.
    let r = ask(Request::VpnImport { name: NAME.into(), sha256: config_digest("something else") }, Some(conf("")));
    assert!(!r.ok && r.message.contains("digest"), "{}", r.message);

    let text = conf("");
    let r = ask(Request::VpnImport { name: NAME.into(), sha256: config_digest(&text) }, Some(text));
    println!("LIVE import: ok={} {}", r.ok, r.message);
    assert!(r.ok, "{}", r.message);
    assert!(p.vpn_status().configs.iter().any(|c| c == NAME), "the imported tunnel is listed");

    let r = ask(Request::VpnUp { name: NAME.into() }, None);
    println!("LIVE connect: ok={} {}", r.ok, r.message);
    assert!(r.ok, "{}", r.message);
    wait_for("the tunnel service runs", &|| service().contains("RUNNING"));
    wait_for("GridLock shows the tunnel as up", &|| p.vpn_status().interfaces.iter().any(|i| i.name == NAME));
    println!("LIVE tunnel service: RUNNING, and VPN Manager lists it as up");
    let r = ask(Request::VpnForget { name: NAME.into() }, None);
    assert!(!r.ok, "a connected tunnel can't be forgotten: {}", r.message);

    let r = ask(Request::VpnDown { name: NAME.into() }, None);
    println!("LIVE disconnect: ok={} {}", r.ok, r.message);
    assert!(r.ok, "{}", r.message);
    wait_for("the tunnel service is gone", &|| !service().contains("SERVICE_NAME"));
    wait_for("GridLock shows the tunnel as down", &|| !p.vpn_status().interfaces.iter().any(|i| i.name == NAME));

    let r = ask(Request::VpnForget { name: NAME.into() }, None);
    println!("LIVE forget: ok={} {}", r.ok, r.message);
    assert!(r.ok && !p.vpn_status().configs.iter().any(|c| c == NAME), "{}", r.message);
    assert!(!std::path::Path::new("C:\\gl-owned.txt").exists());
    println!("LIVE VPN round trip passed");
}
