//! WireGuard on Windows through the official WireGuard for Windows client.
//!
//! * Configs live in `C:\ProgramData\GridLock\vpn\<name>.conf` (SYSTEM and
//!   Administrators only; users may list names). Validated on import and
//!   before every connect (no script hooks).
//! * Connect / disconnect = `wireguard.exe /installtunnelservice <conf>` /
//!   `/uninstalltunnelservice <name>`, run by the elevated helper.
//! * Status needs no privileges: the adapter named after the tunnel and its
//!   byte counters (`GetIfTable2`).
//! * Kill switch: WireGuard's own "Block untunneled traffic" (per tunnel).
//!   Its filters exist only while that tunnel's service runs, so it does
//!   NOT block while the tunnel is disconnected, and there is a short gap
//!   during a location change or a block on/off restart (the old service
//!   stops before the new one starts; a second tunnel can't start while the
//!   first one's filters block everything else). GridLock validates the new
//!   config before stopping the old tunnel, says so in every answer, and
//!   reports loudly when no tunnel is up afterwards. See STATUS.md.

use super::{data_dir, known_folder};
use crate::{Interface, Platform, VpnStatus};
use ::windows::Win32::Foundation::ERROR_SUCCESS;
use ::windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use ::windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use ::windows::Win32::UI::Shell::FOLDERID_ProgramFiles;
use gridlock_core::protocol::Request;
use gridlock_core::vpn::{tunnel_name, validate_config};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn wireguard_exe() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles).map(|p| p.join("WireGuard").join("wireguard.exe"))
}

fn vpn_dir(p: &Platform) -> PathBuf {
    if p.is_simulated() { p.root().join("ProgramData").join("GridLock").join("vpn") } else { data_dir().join("vpn") }
}

fn sim_up_dir(p: &Platform) -> PathBuf {
    p.root().join("sim").join("wg-up")
}

fn clean(name: &str) -> Result<String, String> {
    tunnel_name(name).filter(|n| n == name).ok_or_else(|| format!("invalid tunnel name {name:?} (letters, digits, - and _, at most 15)"))
}

pub fn configs(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".conf").map(str::to_string))
        .filter(|n| tunnel_name(n).as_deref() == Some(n.as_str()))
        .collect();
    v.sort();
    v
}

/// Adapters that are up and named like one of `names`.
fn adapters(names: &[String]) -> Vec<Interface> {
    let mut out = Vec::new();
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: on success `table` is a MIB table we free with FreeMibTable.
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return out;
    }
    // SAFETY: NumEntries rows follow the header in one allocation.
    let rows = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) };
    for r in rows {
        let end = r.Alias.iter().position(|&c| c == 0).unwrap_or(r.Alias.len());
        let alias = String::from_utf16_lossy(&r.Alias[..end]);
        if r.OperStatus == IfOperStatusUp && names.contains(&alias) && !out.iter().any(|i: &Interface| i.name == alias) {
            out.push(Interface { name: alias, rx_bytes: r.InOctets, tx_bytes: r.OutOctets });
        }
    }
    // SAFETY: allocated by GetIfTable2.
    unsafe { FreeMibTable(table as *const _) };
    out
}

fn interfaces(p: &Platform, names: &[String]) -> Vec<Interface> {
    if p.is_simulated() {
        return configs_up_sim(p)
            .into_iter()
            .filter(|n| names.contains(n))
            .map(|name| Interface { name, rx_bytes: 0, tx_bytes: 0 })
            .collect();
    }
    adapters(names)
}

fn configs_up_sim(p: &Platform) -> Vec<String> {
    std::fs::read_dir(sim_up_dir(p))
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

pub fn status(p: &Platform) -> VpnStatus {
    let installed = p.is_simulated() || wireguard_exe().is_some_and(|e| e.is_file());
    let configs = configs(&vpn_dir(p));
    let interfaces = interfaces(p, &configs);
    VpnStatus {
        missing_tools: (!installed)
            .then(|| "WireGuard for Windows is not installed. Get the official installer from wireguard.com/install.".to_string()),
        // WireGuard's own block for the tunnel that is up, as recorded at
        // import / when GridLock last changed it.
        killswitch: interfaces.iter().find(|i| crate::vpnloc::blocks(p, &i.name) == Some(true)).map(|i| i.name.clone()),
        interfaces,
        configs,
    }
}

fn wireguard(p: &Platform, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    if p.is_simulated() {
        return Ok(());
    }
    let exe = wireguard_exe().filter(|e| e.is_file()).ok_or("WireGuard for Windows is not installed")?;
    let out = super::clean_command(exe).args(args).output().map_err(|e| format!("wireguard.exe: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("wireguard.exe failed: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

/// What a disconnected tunnel means on Windows.
const UNPROTECTED: &str = crate::vpnloc::WIN_UNPROTECTED;
use crate::vpnloc::win_switch_message as switch_message;

/// Stdin for the requests `handle` makes of itself (down/up/switch). A named
/// function, not a closure: a closure inside the generic `handle` is a new
/// type for every instantiation, so recursing with one never ends
/// (rustc: "reached the recursion limit while instantiating").
fn no_input() -> Result<String, String> {
    Err("no input".into())
}

pub fn handle(p: &Platform, req: Request, stdin: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    let dir = vpn_dir(p);
    let conf = |n: &str| dir.join(format!("{n}.conf"));
    let is_up = |n: &str| interfaces(p, &[n.to_string()]).iter().any(|i| i.name == n);
    match req {
        Request::VpnImport { name, sha256 } => {
            let name = clean(&name)?;
            let text = crate::approved_text(stdin()?, &sha256)?;
            validate_config(&text)?;
            if p.is_simulated() {
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            }
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(conf(&name)).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    format!("a tunnel named {name} already exists; forget it first")
                } else {
                    e.to_string()
                }
            })?;
            f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            Ok(format!("Imported {name}"))
        }
        Request::VpnUp { name } => {
            let name = clean(&name)?;
            let path = conf(&name);
            let text = std::fs::read_to_string(&path).map_err(|_| format!("no config imported for {name}"))?;
            validate_config(&text)?;
            if is_up(&name) {
                return Ok(format!("{name} is already up"));
            }
            wireguard(p, &["/installtunnelservice".as_ref(), path.as_os_str()])?;
            if p.is_simulated() {
                std::fs::create_dir_all(sim_up_dir(p))
                    .and_then(|_| std::fs::write(sim_up_dir(p).join(&name), ""))
                    .map_err(|e| e.to_string())?;
            }
            Ok(format!("{name} is up"))
        }
        Request::VpnDown { name } => {
            let name = clean(&name)?;
            if !is_up(&name) {
                return Ok(format!("{name} is not up"));
            }
            wireguard(p, &["/uninstalltunnelservice".as_ref(), name.as_ref()])?;
            if p.is_simulated() {
                let _ = std::fs::remove_file(sim_up_dir(p).join(&name));
            }
            Ok(format!("{name} is down. {UNPROTECTED}"))
        }
        Request::VpnBlockUntunneled { name, on } => {
            let name = clean(&name)?;
            let path = conf(&name);
            let text = std::fs::read_to_string(&path).map_err(|_| format!("no config imported for {name}"))?;
            let new = gridlock_core::vpn::set_block_untunneled(&text, on)?;
            if new != text {
                // Same admin-only folder; replace in one step.
                let tmp = dir.join(format!("{name}.conf.tmp"));
                let _ = std::fs::remove_file(&tmp);
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)
                    .and_then(|mut f| f.write_all(new.as_bytes()))
                    .map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
            }
            let what = if on { "on" } else { "off" };
            if is_up(&name) {
                // WireGuard reads the config when the tunnel starts.
                handle(p, Request::VpnDown { name: name.clone() }, no_input)?;
                handle(p, Request::VpnUp { name: name.clone() }, no_input)
                    .map_err(|e| format!("{e}. {name} is down: {UNPROTECTED}"))?;
                return Ok(format!(
                    "Block untunneled traffic is {what} for {name} (tunnel restarted; traffic was not blocked during the restart)"
                ));
            }
            Ok(format!("Block untunneled traffic is {what} for {name}; it applies when the tunnel connects"))
        }
        Request::VpnSwitch { from, to } => {
            let (from, to) = (clean(&from)?, clean(&to)?);
            if from == to {
                // Reconnect.
                handle(p, Request::VpnDown { name: from }, no_input)?;
                return handle(p, Request::VpnUp { name: to.clone() }, no_input).map(|_| format!("Reconnected {to}"));
            }
            // Check the new config before the old tunnel goes down, so a
            // config that can't work never opens the gap.
            let to_text = std::fs::read_to_string(conf(&to)).map_err(|_| format!("no config imported for {to}"))?;
            validate_config(&to_text).map_err(|e| format!("{to}: {e}; {from} was left connected"))?;
            let from_blocks = std::fs::read_to_string(conf(&from)).is_ok_and(|t| gridlock_core::vpn::blocks_untunneled(&t));
            handle(p, Request::VpnDown { name: from.clone() }, no_input)?;
            match handle(p, Request::VpnUp { name: to.clone() }, no_input) {
                Ok(_) => Ok(switch_message(&from, &to, from_blocks, gridlock_core::vpn::blocks_untunneled(&to_text))),
                Err(e) => {
                    let back = handle(p, Request::VpnUp { name: from.clone() }, no_input).is_ok();
                    Err(format!(
                        "{to} didn't come up: {e}.{}",
                        if back {
                            format!(" {from} is back up.")
                        } else {
                            format!(" {from} could not be restarted either. NO TUNNEL IS UP: {UNPROTECTED}")
                        }
                    ))
                }
            }
        }
        Request::VpnForget { name } => {
            let name = clean(&name)?;
            if is_up(&name) {
                return Err(format!("{name} is up; disconnect it first"));
            }
            std::fs::remove_file(conf(&name)).map_err(|e| format!("{name}: {e}"))?;
            Ok(format!("Forgot {name}"))
        }
        Request::KillSwitchArm { .. } => {
            Err("On Windows the kill switch is WireGuard's own \"Block untunneled traffic\": switch it per tunnel in VPN Manager.".into())
        }
        Request::KillSwitchDisarm => Ok("The GridLock kill switch is not armed on Windows".into()),
        // Read the admin-only configs of the tunnels that are up right now,
        // not GridLock's per-user record.
        Request::KillSwitchStatus => {
            let up: Vec<String> = configs(&dir).into_iter().filter(|n| is_up(n)).collect();
            if up.is_empty() {
                return Ok(format!("No tunnel is up. {UNPROTECTED}"));
            }
            let lines: Vec<String> = up
                .iter()
                .map(|n| match std::fs::read_to_string(conf(n)) {
                    Ok(t) if gridlock_core::vpn::blocks_untunneled(&t) => {
                        format!("{n}: Block untunneled traffic is on in its config (in force while {n} runs)")
                    }
                    Ok(_) => format!("{n}: Block untunneled traffic is OFF in its config"),
                    Err(e) => format!("{n}: config unreadable ({e})"),
                })
                .collect();
            Ok(lines.join("; "))
        }
        other => Err(format!("unexpected request {:?}", other.to_args())),
    }
}
