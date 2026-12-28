//! Live checks on a real Windows machine.
//!
//! `program_remove_round_trip`: the DeBloater's "Installed programs" (every
//! program in Settings > Apps) and its Remove, through GridLock's own action.
//! It adds throwaway entries whose "uninstaller" deletes the entry again: one
//! for this user, one for the whole PC (started with an admin request), one
//! that hands off to a child process and exits at once (as NSIS and Inno
//! Setup uninstallers do), and one whose uninstaller fails.
//!
//! Never part of a normal test run (ignored, and a no-op without
//! `GRIDLOCK_LIVE=1`). Run by the "Windows live check" workflow:
//!
//! `GRIDLOCK_LIVE=1 cargo test -p gridlock-platform --test live_windows -- --ignored --nocapture`
#![cfg(windows)]

use gridlock_platform::{Platform, actions, winprograms};

const REMOVE: &str = "win.debloat.uninstall";
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

fn reg(args: &[&str]) {
    let ok = std::process::Command::new(format!("{}\\reg.exe", gridlock_platform::windows::system_dir()))
        .args(args)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "reg {args:?}");
}

/// A throwaway Settings > Apps entry.
fn fake(root: &str, key: &str, name: &str, uninstall: &str) {
    let k = format!("{root}\\{UNINSTALL}\\{key}");
    for (v, d) in [("DisplayName", name), ("UninstallString", uninstall), ("Publisher", "GridLock live test"), ("DisplayVersion", "1.0")] {
        reg(&["add", &k, "/v", v, "/t", "REG_SZ", "/d", d, "/f", "/reg:64"]);
    }
}

fn listed_id(p: &Platform, name: &str) -> Option<String> {
    let v = winprograms::list(p);
    v["programs"].as_array()?.iter().find(|x| x["name"] == name).and_then(|x| x["id"].as_str()).map(str::to_string)
}

fn remove(p: &Platform, name: &str) -> gridlock_core::protocol::Response {
    let id = listed_id(p, name).unwrap_or_else(|| panic!("{name} is not in the list"));
    let t = std::time::Instant::now();
    let r = actions::run(p, REMOVE, Some(&id), false);
    println!("LIVE remove {name}: ok={} {} ({:.1} s)", r.ok, r.message, t.elapsed().as_secs_f32());
    r
}

#[test]
#[ignore]
fn program_remove_round_trip() {
    if std::env::var_os("GRIDLOCK_LIVE").is_none_or(|v| v != "1") {
        return;
    }
    let p = Platform::real();
    let sys = gridlock_platform::windows::system_dir();
    let v = winprograms::list(&p);
    let names: Vec<String> = v["programs"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap_or_default().to_string()).collect();
    println!("LIVE Settings > Apps: {} removable programs, e.g. {:?}", names.len(), names.iter().take(8).collect::<Vec<_>>());
    assert!(!names.is_empty(), "no programs listed on a machine full of them");
    // Runtimes, Edge, GridLock and friends are never offered.
    let entries = winprograms::read_entries();
    let kept: Vec<&winprograms::Entry> = entries.iter().filter(|e| winprograms::kept(&e.name)).collect();
    println!("LIVE kept and hidden: {} entries, e.g. {:?}", kept.len(), kept.iter().take(4).map(|e| &e.name).collect::<Vec<_>>());
    assert!(names.iter().all(|n| !winprograms::kept(n)));
    if let Some(k) = kept.iter().find(|e| e.hive.is_some()) {
        let id = winprograms::id_for(k.hive.unwrap(), &k.key);
        assert!(!actions::run(&p, REMOVE, Some(&id), false).ok, "{} must not be removable", k.name);
    }
    assert!(!actions::run(&p, REMOVE, Some("m64-00000000000000000000"), false).ok);
    assert!(!actions::run(&p, REMOVE, Some("C:\\Windows\\System32\\cmd.exe"), false).ok);

    // 1. This user's program: runs as the user, quoted path.
    let name = "Zz GridLock test (user)";
    fake("HKCU", "ZzGlUser", name, &format!("\"{sys}\\reg.exe\" delete \"HKCU\\{UNINSTALL}\\ZzGlUser\" /f"));
    let r = remove(&p, name);
    assert!(r.ok && r.message.starts_with("Removed"), "{}", r.message);
    assert!(listed_id(&p, name).is_none());

    // 2. A whole-PC program: started with an admin request, unquoted path.
    let name = "Zz GridLock test (machine)";
    fake("HKLM", "ZzGlMachine", name, &format!("{sys}\\reg.exe delete HKLM\\{UNINSTALL}\\ZzGlMachine /f /reg:64"));
    let r = remove(&p, name);
    assert!(r.ok && r.message.starts_with("Removed"), "{}", r.message);
    assert!(listed_id(&p, name).is_none());

    // 3. Hands off and exits at once; the child removes the entry 20 s later,
    // well past GridLock's 10 s grace after the first process exits.
    let dir = std::env::temp_dir().join("gridlock-live-uninstall");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("handoff.cmd");
    std::fs::write(
        &script,
        format!("@echo off\r\nstart \"\" /b cmd /c \"ping -n 21 127.0.0.1 >nul & reg delete HKCU\\{UNINSTALL}\\ZzGlHandoff /f\"\r\n"),
    )
    .unwrap();
    let name = "Zz GridLock test (hand-off)";
    fake("HKCU", "ZzGlHandoff", name, &format!("\"{}\"", script.display()));
    let t = std::time::Instant::now();
    let r = remove(&p, name);
    assert!(r.ok && r.message.starts_with("Removed"), "{}", r.message);
    assert!(t.elapsed() >= std::time::Duration::from_secs(15), "returned before the hand-off finished");
    assert!(listed_id(&p, name).is_none());

    // 4. An uninstaller that fails: GridLock says it is still installed.
    let name = "Zz GridLock test (fails)";
    fake("HKCU", "ZzGlFails", name, &format!("\"{sys}\\cmd.exe\" /c exit 1"));
    let r = remove(&p, name);
    assert!(!r.ok && r.message.contains("still installed"), "{}", r.message);
    assert!(listed_id(&p, name).is_some());
    reg(&["delete", &format!("HKCU\\{UNINSTALL}\\ZzGlFails"), "/f", "/reg:64"]);
    let _ = std::fs::remove_dir_all(&dir);
    println!("LIVE program remove round trip passed");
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
