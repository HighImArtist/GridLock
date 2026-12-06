//! WireGuard on Linux: configs in a root-owned folder, tunnels via
//! `wg-quick`, kill switch as an nftables table.
//!
//! * Configs live in `/etc/gridlock/vpn/<name>.conf` (folder 0755 so the UI
//!   can list names, files 0600 root so private keys stay private). Every
//!   config is validated on import and again before use: no
//!   PostUp/PreUp/PostDown/PreDown (wg-quick would run them as root).
//! * `wg-quick` only gets a config while its tunnel is connected, as a copy
//!   in its own folder `/etc/wireguard`: distributions with AppArmor (Ubuntu)
//!   let `wg-quick` read configs nowhere else. The copy carries a marker
//!   line; a file there without the marker is someone's own and is never
//!   overwritten or deleted.
//! * Status is read without privileges from `/sys/class/net` (interfaces
//!   whose uevent says `DEVTYPE=wireguard`) and the kill-switch copy in
//!   `/run/gridlock/nft`.
//! * The kill switch is the `inet gridlock_killswitch` table. It is not tied to
//!   the GridLock process: it stays armed if GridLock exits or crashes (fail
//!   closed) and is gone after a reboot, so the machine can't be stranded.

use super::firewall::{KILLSWITCH_TABLE, killswitch_ruleset};
use super::io::{LinuxIo, NFT_RUN_DIR};
use crate::{Interface, VpnStatus};
use gridlock_core::vpn::{Endpoint, pin_endpoints, tunnel_name, validate_config};
use gridlock_core::{SystemIo, Target, Value, killswitch};
use std::fs;
use std::io::Write;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const VPN_DIR: &str = "/etc/gridlock/vpn";
pub const PINNED_DIR: &str = "/run/gridlock/vpn";
pub const WG_QUICK: &str = "/usr/bin/wg-quick";
/// Where `wg-quick` looks for `<name>.conf`, and the only place AppArmor lets it read one.
pub const WG_DIR: &str = "/etc/wireguard";
const STAGED_MARK: &str = "# GridLock: copy of a tunnel imported in GridLock. Made when it connects, removed when it disconnects.";

fn read_u64(p: PathBuf) -> u64 {
    fs::read_to_string(p).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub fn interfaces(root: &Path) -> Vec<Interface> {
    let Ok(rd) = fs::read_dir(root.join("sys/class/net")) else { return Vec::new() };
    let mut v: Vec<Interface> = rd
        .filter_map(|e| e.ok())
        .filter(|e| fs::read_to_string(e.path().join("uevent")).is_ok_and(|u| u.lines().any(|l| l.trim() == "DEVTYPE=wireguard")))
        .map(|e| Interface {
            name: e.file_name().to_string_lossy().into_owned(),
            rx_bytes: read_u64(e.path().join("statistics/rx_bytes")),
            tx_bytes: read_u64(e.path().join("statistics/tx_bytes")),
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

pub fn configs(root: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(root.join(VPN_DIR.trim_start_matches('/'))) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".conf").map(str::to_string))
        .filter(|n| tunnel_name(n).as_deref() == Some(n.as_str()))
        .collect();
    v.sort();
    v
}

/// The tunnel a kill-switch ruleset permits (GridLock's text or `nft list`
/// output: both print `oifname "wg0" accept`).
pub fn armed_tunnel(ruleset: &str) -> Option<String> {
    ruleset.lines().filter_map(|l| l.trim().strip_prefix("oifname \"")?.strip_suffix("\" accept")).find(|n| *n != "lo").map(str::to_string)
}

/// The armed tunnel according to GridLock's record of what it loaded
/// (`/run/gridlock/nft`). This is all an unprivileged process can see: a
/// `nft flush ruleset` or a firewall reload removes the table without
/// touching the record, so the UI calls it a record and offers a live check
/// ([`killswitch_check`]).
pub fn killswitch_state(root: &Path) -> Option<String> {
    let text = fs::read_to_string(root.join(format!("{}/{KILLSWITCH_TABLE}.nft", NFT_RUN_DIR.trim_start_matches('/')))).ok()?;
    armed_tunnel(&text)
}

/// The armed tunnel according to the kernel (the helper, as root). If the
/// kernel can't be asked, the record decides (fail closed: an armed switch
/// is assumed armed).
pub fn killswitch_live(io: &LinuxIo) -> Option<String> {
    match io.nft_live("inet", KILLSWITCH_TABLE) {
        Ok(table) => table.as_deref().and_then(armed_tunnel),
        Err(_) => killswitch_state(io.root()),
    }
}

/// `killswitch-status`: what the kernel has loaded, compared with GridLock's
/// record. A stale record (table gone) is removed so the UI stops showing
/// an armed switch that isn't there.
pub fn killswitch_check(io: &LinuxIo) -> Result<String, String> {
    let live = io.nft_live("inet", KILLSWITCH_TABLE)?;
    let record = killswitch_state(io.root());
    match (live.as_deref().map(armed_tunnel), record) {
        (Some(Some(t)), _) => Ok(format!("Kill switch armed for {t}: checked with the kernel just now")),
        (Some(None), _) => Err("A gridlock_killswitch table is loaded but permits no tunnel; arm the switch again".into()),
        (None, Some(t)) => {
            let _ = fs::remove_file(io.nft_record_path(KILLSWITCH_TABLE));
            Err(format!(
                "The kill switch is NOT in force: GridLock armed it for {t}, but the kernel has no such table any more (a firewall reload or `nft flush ruleset` removes it). Traffic is not blocked; arm it again."
            ))
        }
        (None, None) => Ok("Kill switch is off: checked with the kernel just now".into()),
    }
}

pub fn status(root: &Path, simulated: bool) -> VpnStatus {
    let missing_tools = if simulated || root.join(WG_QUICK.trim_start_matches('/')).exists() {
        None
    } else {
        Some("wireguard-tools is not installed (wg-quick missing). Install it with your package manager, e.g. `sudo apt install wireguard-tools`.".into())
    };
    VpnStatus { missing_tools, configs: configs(root), interfaces: interfaces(root), killswitch: killswitch_state(root) }
}

fn conf_path(io: &LinuxIo, name: &str) -> PathBuf {
    io.resolve(&format!("{VPN_DIR}/{name}.conf"))
}

fn clean(name: &str) -> Result<String, String> {
    tunnel_name(name).filter(|n| n == name).ok_or_else(|| format!("invalid tunnel name {name:?} (letters, digits, - and _, at most 15)"))
}

/// The kill switch permits traffic by interface name, so a tunnel must
/// never be named like `lo` or an existing interface that isn't a WireGuard
/// one (`enp5s0`): arming for it would permit everything that card sends.
pub fn name_free_for_tunnel(root: &Path, name: &str) -> Result<(), String> {
    if name.eq_ignore_ascii_case("lo") {
        return Err("\"lo\" is the loopback interface; pick another tunnel name".into());
    }
    let dev = root.join("sys/class/net").join(name);
    if fs::symlink_metadata(&dev).is_ok() {
        let wg = fs::read_to_string(dev.join("uevent")).is_ok_and(|u| u.lines().any(|l| l.trim() == "DEVTYPE=wireguard"));
        if !wg {
            return Err(format!("{name} is a network interface on this PC that isn't a WireGuard tunnel; pick another tunnel name"));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
    }
    let mut f =
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// Is `<dir>/<name>.conf` free for GridLock's copy: not there, or a copy
/// GridLock made earlier?
fn stage_free(dir: &Path, name: &str) -> Result<(), String> {
    let path = dir.join(format!("{name}.conf"));
    match fs::symlink_metadata(&path) {
        Err(_) => Ok(()),
        Ok(m) if m.is_file() && fs::read_to_string(&path).is_ok_and(|t| t.starts_with(STAGED_MARK)) => Ok(()),
        Ok(_) => Err(format!(
            "{} already exists and was not made by GridLock. Import this tunnel under another name; GridLock leaves that file alone.",
            path.display()
        )),
    }
}

/// Put a tunnel's config where `wg-quick` reads it.
#[cfg(unix)]
fn stage(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    stage_free(dir, name)?;
    if !dir.exists() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let path = dir.join(format!("{name}.conf"));
    let _ = fs::remove_file(&path);
    let mut f =
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(format!("{STAGED_MARK}\n{text}").as_bytes()).map_err(|e| e.to_string())
}

/// Take GridLock's copy away again; anyone else's file stays.
fn unstage(dir: &Path, name: &str) {
    if stage_free(dir, name).is_ok() {
        let _ = fs::remove_file(dir.join(format!("{name}.conf")));
    }
}

pub fn import(io: &LinuxIo, name: &str, text: &str) -> Result<String, String> {
    let name = clean(name)?;
    name_free_for_tunnel(io.root(), &name)?;
    stage_free(&io.resolve(WG_DIR), &name)?;
    validate_config(text)?;
    let path = conf_path(io, &name);
    if path.exists() {
        return Err(format!("a tunnel named {name} already exists; forget it first"));
    }
    write_private(&path, text)?;
    Ok(format!("Imported {name}"))
}

fn wg_quick(io: &LinuxIo, verb: &str, name: &str, conf: &Path) -> Result<(), String> {
    if io.is_simulated() {
        let dir = io.resolve(&format!("/sys/class/net/{name}"));
        if verb == "up" {
            fs::create_dir_all(dir.join("statistics")).map_err(|e| e.to_string())?;
            fs::write(dir.join("uevent"), "DEVTYPE=wireguard\nINTERFACE=x\n").map_err(|e| e.to_string())?;
        } else {
            fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    if !Path::new(WG_QUICK).exists() {
        return Err("wireguard-tools is not installed (wg-quick missing)".into());
    }
    // wg-quick is called by name, with the config staged in its own folder.
    let dir = Path::new(WG_DIR);
    let text = fs::read_to_string(conf).map_err(|e| format!("{}: {e}", conf.display()))?;
    stage(dir, name, &text)?;
    let out = Command::new(WG_QUICK).arg(verb).arg(name).env_clear().envs(super::HELPER_ENV.iter().copied()).output();
    let ok = out.as_ref().is_ok_and(|o| o.status.success());
    // The copy stays only while the tunnel is up: "down" reads it again.
    if verb != "up" || !ok {
        unstage(dir, name);
    }
    let out = out.map_err(|e| format!("wg-quick: {e}"))?;
    if ok { Ok(()) } else { Err(format!("wg-quick {verb} failed: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

pub fn up(io: &LinuxIo, name: &str) -> Result<String, String> {
    let name = clean(name)?;
    let conf = conf_path(io, &name);
    let text = fs::read_to_string(&conf).map_err(|_| format!("no config imported for {name}"))?;
    validate_config(&text)?;
    if interfaces(io.root()).iter().any(|i| i.name == name) {
        return Ok(format!("{name} is already up"));
    }
    // Armed kill switch + host-name endpoint: use the copy pinned to the
    // address the switch permits (DNS is blocked until the tunnel is up).
    let pinned = io.resolve(&format!("{PINNED_DIR}/{name}.conf"));
    let use_conf = if killswitch_live(io).is_some() && pinned.exists() { pinned } else { conf };
    wg_quick(io, "up", &name, &use_conf)?;
    Ok(format!("{name} is up"))
}

pub fn down(io: &LinuxIo, name: &str) -> Result<String, String> {
    let name = clean(name)?;
    if !interfaces(io.root()).iter().any(|i| i.name == name) {
        return Ok(format!("{name} is not up"));
    }
    let pinned = io.resolve(&format!("{PINNED_DIR}/{name}.conf"));
    let conf = if pinned.exists() { pinned } else { conf_path(io, &name) };
    wg_quick(io, "down", &name, &conf)?;
    let note = if killswitch_live(io).is_some() { " — the kill switch is still armed, so traffic stays blocked" } else { "" };
    Ok(format!("{name} is down{note}"))
}

/// Move the connection to another tunnel. An armed kill switch is re-armed
/// for the new tunnel first (while the old one still carries DNS), so traffic
/// stays blocked outside a tunnel during the move. If the new tunnel fails,
/// the old one (and its kill switch) is put back.
pub fn switch(io: &LinuxIo, from: &str, to: &str) -> Result<String, String> {
    let (from, to) = (clean(from)?, clean(to)?);
    if from == to {
        // Reconnect.
        down(io, &from)?;
        return up(io, &to).map(|_| format!("Reconnected {to}"));
    }
    if !configs(io.root()).contains(&to) {
        return Err(format!("no config imported for {to}"));
    }
    let armed = killswitch_live(io).is_some();
    if armed {
        killswitch_arm(io, &to)?;
    }
    down(io, &from)?;
    match up(io, &to) {
        Ok(_) => Ok(format!("Moved the tunnel from {from} to {to}{}", if armed { "; the kill switch now permits it" } else { "" })),
        Err(e) => {
            if armed {
                let _ = killswitch_arm(io, &from);
            }
            let back = up(io, &from).is_ok();
            Err(format!(
                "{to} didn't come up: {e}.{}",
                if back { format!(" {from} is back up.") } else { format!(" {from} could not be restarted either.") }
            ))
        }
    }
}

pub fn forget(io: &LinuxIo, name: &str) -> Result<String, String> {
    let name = clean(name)?;
    if interfaces(io.root()).iter().any(|i| i.name == name) {
        return Err(format!("{name} is up; disconnect it first"));
    }
    fs::remove_file(conf_path(io, &name)).map_err(|e| format!("{name}: {e}"))?;
    let _ = fs::remove_file(io.resolve(&format!("{PINNED_DIR}/{name}.conf")));
    unstage(&io.resolve(WG_DIR), &name);
    Ok(format!("Forgot {name}"))
}

fn resolver(simulated: bool) -> impl Fn(&str, u16) -> Result<Vec<IpAddr>, String> {
    move |host: &str, port: u16| {
        if simulated {
            // Never touch DNS in simulation: TEST-NET-1.
            return Ok(vec!["192.0.2.1".parse().expect("literal")]);
        }
        (host, port).to_socket_addrs().map(|it| it.map(|a| a.ip()).collect()).map_err(|e| e.to_string())
    }
}

pub fn killswitch_arm(io: &LinuxIo, tunnel: &str) -> Result<String, String> {
    let tunnel = clean(tunnel)?;
    name_free_for_tunnel(io.root(), &tunnel)?;
    let names = configs(io.root());
    if !names.contains(&tunnel) {
        return Err(format!("no config imported for {tunnel}"));
    }
    let mut parsed = Vec::new();
    let mut texts = Vec::new();
    for n in &names {
        let text = fs::read_to_string(conf_path(io, n)).map_err(|e| format!("{n}: {e}"))?;
        parsed.push(validate_config(&text).map_err(|e| format!("{n}: {e}"))?);
        texts.push((n.clone(), text));
    }
    // Resolve before block: every lookup happens now, while DNS still works.
    let resolve = resolver(io.is_simulated());
    let plan = killswitch::plan(&tunnel, &parsed, &resolve)?;
    // Pinned copies for host-name configs, pointing at permitted addresses.
    for (n, text) in &texts {
        let p = validate_config(text)?;
        if p.endpoints.iter().any(|e| matches!(e, Endpoint::Host { .. })) {
            let pinned = pin_endpoints(text, |h, port| {
                resolve(h, port).ok()?.into_iter().find(|ip| plan.endpoints.contains(&std::net::SocketAddr::new(*ip, port)))
            })?;
            let path = io.resolve(&format!("{PINNED_DIR}/{n}.conf"));
            let _ = fs::remove_file(&path);
            write_private(&path, &pinned)?;
        }
    }
    let target = Target::NftTable { family: "inet".into(), name: KILLSWITCH_TABLE.into() };
    io.check(&target).map_err(|e| e.to_string())?;
    io.write(&target, Some(&Value::text(killswitch_ruleset(&plan))))?;
    Ok(format!("Kill switch armed: only {tunnel} and {} VPN endpoint address(es) can reach the network", plan.endpoints.len()))
}

pub fn killswitch_disarm(io: &LinuxIo) -> Result<String, String> {
    let target = Target::NftTable { family: "inet".into(), name: KILLSWITCH_TABLE.into() };
    io.write(&target, None)?;
    Ok("Kill switch off".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";

    fn conf(ep: &str, extra: &str) -> String {
        format!(
            "[Interface]\nPrivateKey = {KEY}\nAddress = 10.0.0.2/32\n{extra}\n[Peer]\nPublicKey = {KEY}\nAllowedIPs = 0.0.0.0/0\nEndpoint = {ep}\n"
        )
    }

    /// wg-quick gets its copy in /etc/wireguard; a config someone else put
    /// there is neither overwritten nor deleted.
    #[test]
    fn the_copy_for_wg_quick_never_touches_someone_elses_config() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("wireguard");
        stage(&dir, "home", "[Interface]\n").unwrap();
        let copy = dir.join("home.conf");
        assert_eq!(fs::read_to_string(&copy).unwrap(), format!("{STAGED_MARK}\n[Interface]\n"));
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600, "the private key stays private");
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        // A copy left behind by a crash is replaced.
        stage(&dir, "home", "[Interface]\n# new\n").unwrap();
        assert!(fs::read_to_string(&copy).unwrap().ends_with("# new\n"));
        unstage(&dir, "home");
        assert!(!copy.exists());
        unstage(&dir, "home");

        let own = dir.join("work.conf");
        fs::write(&own, "[Interface]\nPrivateKey = mine\n").unwrap();
        let e = stage(&dir, "work", "[Interface]\n").unwrap_err();
        assert!(e.contains("was not made by GridLock"), "{e}");
        unstage(&dir, "work");
        assert_eq!(fs::read_to_string(&own).unwrap(), "[Interface]\nPrivateKey = mine\n");
        // A link is not followed either.
        std::os::unix::fs::symlink(&own, dir.join("link.conf")).unwrap();
        assert!(stage(&dir, "link", "x").is_err());
        assert!(own.exists());
    }

    #[test]
    fn import_connect_killswitch_disconnect_forget() {
        let t = tempfile::tempdir().unwrap();
        let io = LinuxIo::simulated(t.path());
        assert!(import(&io, "../evil", &conf("1.2.3.4:51820", "")).is_err());
        assert!(import(&io, "home", &conf("1.2.3.4:51820", "PostUp = id")).is_err());
        import(&io, "home", &conf("vpn.example.com:51820", "")).unwrap();
        assert!(import(&io, "home", &conf("1.2.3.4:51820", "")).is_err(), "no silent overwrite");
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(t.path().join("etc/gridlock/vpn/home.conf")).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);

        let st = status(t.path(), true);
        assert_eq!(st.configs, vec!["home"]);
        assert_eq!(st.killswitch, None);

        killswitch_arm(&io, "home").unwrap();
        assert_eq!(status(t.path(), true).killswitch.as_deref(), Some("home"));
        let pinned = fs::read_to_string(t.path().join("run/gridlock/vpn/home.conf")).unwrap();
        assert!(pinned.contains("Endpoint = 192.0.2.1:51820"), "{pinned}");

        up(&io, "home").unwrap();
        assert_eq!(status(t.path(), true).interfaces.len(), 1);
        assert!(forget(&io, "home").is_err(), "can't forget a live tunnel");
        assert!(down(&io, "home").unwrap().contains("still armed"));
        killswitch_disarm(&io).unwrap();
        assert_eq!(status(t.path(), true).killswitch, None);
        forget(&io, "home").unwrap();
        assert!(status(t.path(), true).configs.is_empty());
    }

    /// Finding 5: a config named like the network card (or `lo`) can be
    /// neither imported nor armed, so the switch can't permit the card.
    #[test]
    fn tunnel_names_of_real_interfaces_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let io = LinuxIo::simulated(t.path());
        fs::create_dir_all(t.path().join("sys/class/net/enp5s0")).unwrap();
        fs::write(t.path().join("sys/class/net/enp5s0/uevent"), "INTERFACE=enp5s0\nIFINDEX=2\n").unwrap();
        let c = conf("1.2.3.4:51820", "");
        assert!(import(&io, "enp5s0", &c).unwrap_err().contains("isn't a WireGuard tunnel"));
        assert!(import(&io, "lo", &c).is_err());
        // Configs that got there some other way still can't be armed.
        for n in ["enp5s0", "lo"] {
            fs::create_dir_all(t.path().join("etc/gridlock/vpn")).unwrap();
            fs::write(t.path().join(format!("etc/gridlock/vpn/{n}.conf")), &c).unwrap();
            assert!(killswitch_arm(&io, n).is_err(), "{n}");
        }
        assert_eq!(status(t.path(), true).killswitch, None);
        // A live WireGuard interface of that name is fine (reconnect / re-arm).
        import(&io, "wg0", &c).unwrap();
        up(&io, "wg0").unwrap();
        assert!(name_free_for_tunnel(t.path(), "wg0").is_ok());
        killswitch_arm(&io, "wg0").unwrap();
    }

    /// Finding 7: the live check reports what is loaded, and a record whose
    /// table vanished is reported (and cleared) instead of shown as armed.
    #[test]
    fn live_check_tells_a_record_from_a_loaded_table() {
        let t = tempfile::tempdir().unwrap();
        let io = LinuxIo::simulated(t.path());
        import(&io, "home", &conf("1.2.3.4:51820", "")).unwrap();
        assert!(killswitch_check(&io).unwrap().contains("off"));
        killswitch_arm(&io, "home").unwrap();
        assert!(killswitch_check(&io).unwrap().contains("armed for home"));
        assert_eq!(
            armed_tunnel("table inet gridlock_killswitch {\n\tchain output {\n\t\toifname \"lo\" accept\n\t\toifname \"home\" accept\n"),
            Some("home".into())
        );
        // Real, unprivileged: the kernel can't be asked, so no fake answer.
        assert!(crate::linux::io::is_root() || LinuxIo::real().nft_live("inet", KILLSWITCH_TABLE).is_err());
    }

    #[test]
    fn arm_refuses_unknown_tunnel() {
        let t = tempfile::tempdir().unwrap();
        let io = LinuxIo::simulated(t.path());
        assert!(killswitch_arm(&io, "nope").is_err());
        assert!(status(t.path(), true).killswitch.is_none());
    }
}
