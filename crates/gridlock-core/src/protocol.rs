//! What the unprivileged UI may ask the privileged helper to do.
//!
//! Requests are command-line arguments (so the OS consent dialog — polkit or
//! UAC — shows the user exactly what is being asked: `apply-tweak
//! linux.vm.swappiness`). They carry only identifiers; the helper re-derives
//! every target and value itself and never accepts a path or a value to write.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Ping,
    ApplyTweak {
        id: String,
    },
    /// Every admin tweak of a bundle, one consent prompt. Refused tweaks
    /// are skipped and reported; each applied tweak has its own restore point.
    ApplyBundle {
        id: String,
    },
    RollbackTweak {
        id: String,
    },
    RollbackAll,
    /// The config text arrives on stdin (Linux) or through a handoff file
    /// the UI holds open (Windows). `sha256` is the digest of exactly the
    /// text the user approved: the helper refuses any other text, and the
    /// digest is part of the command line the consent prompt shows.
    VpnImport {
        name: String,
        sha256: String,
    },
    VpnUp {
        name: String,
    },
    VpnDown {
        name: String,
    },
    /// Windows: turn WireGuard's own "Block untunneled traffic" on or off in
    /// one imported config (the kill switch there).
    VpnBlockUntunneled {
        name: String,
        on: bool,
    },
    /// Move the connection from one tunnel to another in one consent prompt;
    /// if the new one fails, the old one is brought back.
    VpnSwitch {
        from: String,
        to: String,
    },
    VpnForget {
        name: String,
    },
    KillSwitchArm {
        tunnel: String,
    },
    KillSwitchDisarm,
    /// Ask the system (not GridLock's own record) whether the kill switch
    /// is in force. Changes nothing, except clearing a stale record.
    KillSwitchStatus,
    /// A lever that takes one argument (IRQ cores, a clock offset, a power
    /// limit). The argument is only a short token (`[A-Za-z0-9._,:+-]`); the
    /// helper parses it, re-reads the hardware limits and clamps it.
    ApplyLever {
        id: String,
        arg: String,
    },
    /// One entry of the platform's fixed action catalog (repairs, a curated
    /// package removal). `arg` must name an item of that catalog.
    RunAction {
        id: String,
        arg: Option<String>,
    },
    /// Clear the boot watchdog marker by hand (the change is kept).
    WatchdogDisarm,
    /// Put back every tweak of one bundle that has a saved original.
    RollbackBundle {
        id: String,
    },
}

/// A lever argument: a number, a range or a list (`-150`, `0,2-5`, `1920x1080`).
pub fn valid_arg(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b',' | b':' | b'+' | b'-' | b'_'))
        && !s.contains("..")
}

/// A SHA-256 digest as 64 lowercase hex digits.
pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A request nonce: 32 lowercase hex digits.
pub fn valid_nonce(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A fresh nonce that ties one helper run to its answer (Windows, where the
/// answer comes back through a file). Unique, not secret: the answer folder
/// is admin-written, so a nonce only has to keep two runs apart.
pub fn new_nonce() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut out = String::with_capacity(32);
    for half in 0u8..2 {
        // RandomState is seeded from the OS RNG.
        let mut h = RandomState::new().build_hasher();
        h.write_u128(t);
        h.write_u32(std::process::id());
        h.write_u64(n);
        h.write_u8(half);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// The trailing `--nonce <hex>` the Windows UI appends to a request.
/// Returns the nonce (if any) and the request arguments before it.
pub fn split_nonce(args: &[String]) -> Result<(Option<String>, &[String]), String> {
    match args {
        [rest @ .., flag, n] if flag == "--nonce" => {
            if valid_nonce(n) {
                Ok((Some(n.clone()), rest))
            } else {
                Err("invalid nonce".into())
            }
        }
        _ if args.iter().any(|a| a == "--nonce") => Err("misplaced --nonce".into()),
        _ => Ok((None, args)),
    }
}

/// One helper answer as written to its own file: the response plus the
/// nonce of the request it answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub nonce: String,
    pub response: Response,
}

pub fn encode_answer(nonce: &str, response: &Response) -> String {
    serde_json::to_string(&Answer { nonce: nonce.to_string(), response: response.clone() })
        .unwrap_or_else(|_| r#"{"nonce":"","response":{"ok":false,"message":"encode error"}}"#.into())
}

/// The response, only if `bytes` is an answer to the request with `nonce`.
pub fn decode_answer(bytes: &[u8], nonce: &str) -> Option<Response> {
    serde_json::from_slice::<Answer>(bytes).ok().filter(|a| a.nonce == nonce && valid_nonce(nonce)).map(|a| a.response)
}

/// One argument on a Windows command line built for the helper: only the
/// characters requests are made of (`[A-Za-z0-9._,:+-]`), so nothing needs
/// quoting or escaping (no spaces, quotes, backslashes, `%`, `^`, `&`). The
/// helper re-parses the result with [`Request::from_args`], which applies
/// the stricter per-position grammar.
pub fn command_line_arg_ok(a: &str) -> bool {
    !a.is_empty() && a.len() <= 128 && a.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b',' | b':' | b'+' | b'-' | b'_'))
}

/// The helper's command line: arguments joined by single spaces.
pub fn command_line(args: &[String]) -> Result<String, String> {
    match args.iter().find(|a| !command_line_arg_ok(a)) {
        Some(bad) => Err(format!("refusing to pass {bad:?} to the helper")),
        None => Ok(args.join(" ")),
    }
}

/// Tweak ids and tunnel names: short, lowercase-ish identifiers only.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 96 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')) && !s.contains("..")
}

/// Every request kind, as its first argument. Linux has one polkit action
/// per verb (`packaging/linux/…policy`, matched on `exec.argv1`), so the
/// consent prompt names what is being asked; a test keeps both lists equal.
pub const VERBS: &[&str] = &[
    "ping",
    "apply-tweak",
    "apply-bundle",
    "rollback-tweak",
    "rollback-all",
    "vpn-import",
    "vpn-up",
    "vpn-down",
    "vpn-block",
    "vpn-switch",
    "vpn-forget",
    "killswitch-arm",
    "killswitch-disarm",
    "killswitch-status",
    "apply-lever",
    "run-action",
    "watchdog-disarm",
    "rollback-bundle",
];

/// Actions that switch a protection off or weaken it.
pub const WEAKENING_ACTIONS: &[&str] = &["win.policy-guard.disarm", "win.policy-guard.audit", "win.defender.booster-off"];

impl Request {
    pub fn verb(&self) -> &'static str {
        match self {
            Request::Ping => "ping",
            Request::ApplyTweak { .. } => "apply-tweak",
            Request::ApplyBundle { .. } => "apply-bundle",
            Request::RollbackTweak { .. } => "rollback-tweak",
            Request::RollbackAll => "rollback-all",
            Request::VpnImport { .. } => "vpn-import",
            Request::VpnUp { .. } => "vpn-up",
            Request::VpnDown { .. } => "vpn-down",
            Request::VpnBlockUntunneled { .. } => "vpn-block",
            Request::VpnSwitch { .. } => "vpn-switch",
            Request::VpnForget { .. } => "vpn-forget",
            Request::KillSwitchArm { .. } => "killswitch-arm",
            Request::KillSwitchDisarm => "killswitch-disarm",
            Request::KillSwitchStatus => "killswitch-status",
            Request::ApplyLever { .. } => "apply-lever",
            Request::RunAction { .. } => "run-action",
            Request::WatchdogDisarm => "watchdog-disarm",
            Request::RollbackBundle { .. } => "rollback-bundle",
        }
    }

    /// Requests that lower protection or decide where traffic goes. They
    /// have their own consent wording on Linux, and on Windows the helper
    /// asks again in its own (elevated, so not clickable by other programs)
    /// confirmation before acting.
    pub fn sensitive(&self) -> bool {
        match self {
            Request::RollbackAll
            | Request::RollbackBundle { .. }
            | Request::VpnImport { .. }
            | Request::VpnUp { .. }
            | Request::VpnDown { .. }
            | Request::VpnSwitch { .. }
            | Request::VpnForget { .. }
            | Request::VpnBlockUntunneled { on: false, .. }
            | Request::KillSwitchDisarm
            | Request::WatchdogDisarm => true,
            Request::RunAction { id, .. } => WEAKENING_ACTIONS.contains(&id.as_str()),
            _ => false,
        }
    }

    /// What this request does, in plain words, for a consent prompt.
    pub fn describe(&self) -> String {
        match self {
            Request::Ping => "Check that GridLock's helper works. Nothing is changed.".into(),
            Request::ApplyTweak { id } => format!("Apply the system setting {id}. The original is saved first and can be undone."),
            Request::ApplyBundle { id } => {
                format!("Apply every administrator setting of the bundle {id}. Each original is saved first and can be undone.")
            }
            Request::ApplyLever { id, arg } => format!("Set {id} to {arg}. The original is saved first and can be undone."),
            Request::RollbackTweak { id } => format!("Undo GridLock's change {id}: put the saved original back."),
            Request::RollbackBundle { id } => format!("Undo every change of the bundle {id}, including any security hardening in it."),
            Request::RollbackAll => "Undo EVERY system change GridLock made, including security hardening and the inbound firewall.".into(),
            Request::VpnImport { name, sha256 } => format!(
                "Store a new VPN tunnel \"{name}\" (config SHA-256 {}…). Once connected, whoever runs its server can see your traffic. Approve only if you just imported it in GridLock.",
                &sha256[..sha256.len().min(16)]
            ),
            Request::VpnUp { name } => format!("Connect the VPN tunnel \"{name}\": the traffic it carries goes to that server."),
            Request::VpnDown { name } => {
                format!("Disconnect the VPN tunnel \"{name}\". Unless a kill switch blocks it, traffic then goes out without the VPN.")
            }
            Request::VpnSwitch { from, to } => format!("Move the VPN connection from \"{from}\" to \"{to}\"."),
            Request::VpnBlockUntunneled { name, on: true } => {
                format!("Turn on WireGuard's \"Block untunneled traffic\" for \"{name}\" (a running tunnel restarts).")
            }
            Request::VpnBlockUntunneled { name, on: false } => format!(
                "Turn OFF WireGuard's \"Block untunneled traffic\" for \"{name}\": if the tunnel drops, traffic goes out unprotected."
            ),
            Request::VpnForget { name } => format!("Delete the stored VPN config \"{name}\"."),
            Request::KillSwitchArm { tunnel } => {
                format!(
                    "Arm the VPN kill switch for \"{tunnel}\": all traffic outside that tunnel is blocked until it is turned off or the PC restarts."
                )
            }
            Request::KillSwitchDisarm => "Turn the VPN kill switch OFF: traffic is no longer blocked when the tunnel drops.".into(),
            Request::KillSwitchStatus => "Check with the system whether the VPN kill switch is in force. Nothing is changed.".into(),
            Request::RunAction { id, arg: None } => format!("Run the maintenance action {id}."),
            Request::RunAction { id, arg: Some(a) } => format!("Run the maintenance action {id} for {a}."),
            Request::WatchdogDisarm => {
                "Disarm the boot watchdog: the pending reboot-to-revert change is kept and no longer undone automatically.".into()
            }
        }
    }

    pub fn to_args(&self) -> Vec<String> {
        let v = |a: &str, b: &str| vec![a.to_string(), b.to_string()];
        match self {
            Request::Ping => vec!["ping".into()],
            Request::ApplyTweak { id } => v("apply-tweak", id),
            Request::ApplyBundle { id } => v("apply-bundle", id),
            Request::RollbackTweak { id } => v("rollback-tweak", id),
            Request::RollbackAll => vec!["rollback-all".into()],
            Request::VpnImport { name, sha256 } => vec!["vpn-import".into(), name.clone(), sha256.clone()],
            Request::VpnUp { name } => v("vpn-up", name),
            Request::VpnDown { name } => v("vpn-down", name),
            Request::VpnBlockUntunneled { name, on } => vec!["vpn-block".into(), name.clone(), if *on { "on" } else { "off" }.into()],
            Request::VpnSwitch { from, to } => vec!["vpn-switch".into(), from.clone(), to.clone()],
            Request::VpnForget { name } => v("vpn-forget", name),
            Request::KillSwitchArm { tunnel } => v("killswitch-arm", tunnel),
            Request::KillSwitchDisarm => vec!["killswitch-disarm".into()],
            Request::KillSwitchStatus => vec!["killswitch-status".into()],
            Request::ApplyLever { id, arg } => vec!["apply-lever".into(), id.clone(), arg.clone()],
            Request::RunAction { id, arg } => {
                let mut v = vec!["run-action".to_string(), id.clone()];
                v.extend(arg.clone());
                v
            }
            Request::WatchdogDisarm => vec!["watchdog-disarm".into()],
            Request::RollbackBundle { id } => vec!["rollback-bundle".into(), id.clone()],
        }
    }

    pub fn from_args(args: &[String]) -> Result<Request, String> {
        let arg = |i: usize| -> Result<String, String> {
            let a = args.get(i).ok_or("missing argument")?;
            if valid_id(a) { Ok(a.clone()) } else { Err(format!("invalid identifier {a:?}")) }
        };
        let (req, used) = match args.first().map(String::as_str) {
            Some("ping") => (Request::Ping, 1),
            Some("apply-tweak") => (Request::ApplyTweak { id: arg(1)? }, 2),
            Some("apply-bundle") => (Request::ApplyBundle { id: arg(1)? }, 2),
            Some("rollback-tweak") => (Request::RollbackTweak { id: arg(1)? }, 2),
            Some("rollback-all") => (Request::RollbackAll, 1),
            Some("vpn-import") => {
                let sha = args.get(2).ok_or("missing argument")?;
                if !valid_sha256(sha) {
                    return Err("vpn-import needs the config's SHA-256 (64 lowercase hex digits)".into());
                }
                (Request::VpnImport { name: arg(1)?, sha256: sha.clone() }, 3)
            }
            Some("vpn-up") => (Request::VpnUp { name: arg(1)? }, 2),
            Some("vpn-down") => (Request::VpnDown { name: arg(1)? }, 2),
            Some("vpn-block") => match args.get(2).map(String::as_str) {
                Some("on") => (Request::VpnBlockUntunneled { name: arg(1)?, on: true }, 3),
                Some("off") => (Request::VpnBlockUntunneled { name: arg(1)?, on: false }, 3),
                _ => return Err("vpn-block needs on or off".into()),
            },
            Some("vpn-switch") => (Request::VpnSwitch { from: arg(1)?, to: arg(2)? }, 3),
            Some("vpn-forget") => (Request::VpnForget { name: arg(1)? }, 2),
            Some("killswitch-arm") => (Request::KillSwitchArm { tunnel: arg(1)? }, 2),
            Some("killswitch-disarm") => (Request::KillSwitchDisarm, 1),
            Some("killswitch-status") => (Request::KillSwitchStatus, 1),
            Some("apply-lever") => {
                let a = args.get(2).ok_or("missing argument")?;
                if !valid_arg(a) {
                    return Err(format!("invalid argument {a:?}"));
                }
                (Request::ApplyLever { id: arg(1)?, arg: a.clone() }, 3)
            }
            Some("run-action") => match args.len() {
                2 => (Request::RunAction { id: arg(1)?, arg: None }, 2),
                _ => {
                    let a = args.get(2).ok_or("missing argument")?;
                    if !valid_arg(a) {
                        return Err(format!("invalid argument {a:?}"));
                    }
                    (Request::RunAction { id: arg(1)?, arg: Some(a.clone()) }, 3)
                }
            },
            Some("watchdog-disarm") => (Request::WatchdogDisarm, 1),
            Some("rollback-bundle") => (Request::RollbackBundle { id: arg(1)? }, 2),
            Some(other) => return Err(format!("unknown request {other:?}")),
            None => return Err("no request".into()),
        };
        if args.len() != used {
            return Err("unexpected extra arguments".into());
        }
        Ok(req)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub detail: serde_json::Value,
}

impl Response {
    pub fn ok(message: impl Into<String>, detail: serde_json::Value) -> Self {
        Response { ok: true, message: message.into(), detail }
    }
    pub fn err(message: impl Into<String>) -> Self {
        Response { ok: false, message: message.into(), detail: serde_json::Value::Null }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_roundtrip() {
        let all = [
            Request::Ping,
            Request::ApplyTweak { id: "linux.vm.swappiness".into() },
            Request::ApplyBundle { id: "linux.bundle.gaming".into() },
            Request::RollbackTweak { id: "x".into() },
            Request::RollbackAll,
            Request::VpnImport { name: "wg0".into(), sha256: "ab".repeat(32) },
            Request::VpnUp { name: "wg0".into() },
            Request::VpnDown { name: "wg0".into() },
            Request::VpnSwitch { from: "wg0".into(), to: "nl-ams".into() },
            Request::VpnBlockUntunneled { name: "wg0".into(), on: true },
            Request::VpnBlockUntunneled { name: "wg0".into(), on: false },
            Request::VpnForget { name: "wg0".into() },
            Request::KillSwitchArm { tunnel: "wg0".into() },
            Request::KillSwitchDisarm,
            Request::ApplyLever { id: "linux.irq.affinity.42".into(), arg: "0,2-3".into() },
            Request::ApplyLever { id: "gpu.nv.core-offset".into(), arg: "-150".into() },
            Request::RunAction { id: "linux.repair.journal-vacuum".into(), arg: None },
            Request::RunAction { id: "linux.debloat.flatpak-remove".into(), arg: Some("org.example.App".into()) },
            Request::WatchdogDisarm,
        ];
        for r in all {
            assert_eq!(Request::from_args(&r.to_args()).unwrap(), r);
        }
    }

    #[test]
    fn verbs_cover_every_request_and_nothing_else() {
        let all = [
            Request::Ping,
            Request::ApplyTweak { id: "a".into() },
            Request::ApplyBundle { id: "a".into() },
            Request::RollbackTweak { id: "a".into() },
            Request::RollbackAll,
            Request::VpnImport { name: "a".into(), sha256: "ab".repeat(32) },
            Request::VpnUp { name: "a".into() },
            Request::VpnDown { name: "a".into() },
            Request::VpnBlockUntunneled { name: "a".into(), on: false },
            Request::VpnSwitch { from: "a".into(), to: "b".into() },
            Request::VpnForget { name: "a".into() },
            Request::KillSwitchArm { tunnel: "a".into() },
            Request::KillSwitchDisarm,
            Request::KillSwitchStatus,
            Request::ApplyLever { id: "a".into(), arg: "1".into() },
            Request::RunAction { id: "a".into(), arg: None },
            Request::WatchdogDisarm,
            Request::RollbackBundle { id: "a".into() },
        ];
        assert_eq!(all.len(), VERBS.len());
        for r in &all {
            assert_eq!(r.to_args()[0], r.verb());
            assert!(VERBS.contains(&r.verb()));
            assert!(!r.describe().is_empty());
        }
        // Finding 3: the requests that lower protection are told apart.
        for r in [
            Request::KillSwitchDisarm,
            Request::RollbackAll,
            Request::VpnImport { name: "a".into(), sha256: "ab".repeat(32) },
            Request::VpnUp { name: "a".into() },
            Request::VpnDown { name: "a".into() },
            Request::RunAction { id: "win.policy-guard.disarm".into(), arg: None },
        ] {
            assert!(r.sensitive(), "{r:?}");
        }
        for r in [Request::ApplyTweak { id: "linux.vm.swappiness".into() }, Request::KillSwitchArm { tunnel: "a".into() }, Request::Ping] {
            assert!(!r.sensitive(), "{r:?}");
        }
        assert!(Request::KillSwitchDisarm.describe().contains("OFF"));
    }

    #[test]
    fn rejects_paths_and_extras() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(Request::from_args(&s(&["apply-tweak", "../../etc/shadow"])).is_err());
        assert!(Request::from_args(&s(&["apply-tweak", "/etc/passwd"])).is_err());
        assert!(Request::from_args(&s(&["apply-tweak", "a", "b"])).is_err());
        assert!(Request::from_args(&s(&["apply-tweak", "a b"])).is_err());
        assert!(Request::from_args(&s(&["rm"])).is_err());
        assert!(Request::from_args(&[]).is_err());
        assert!(Request::from_args(&s(&["apply-lever", "x", "1;rm"])).is_err());
        assert!(Request::from_args(&s(&["apply-lever", "x", "../a"])).is_err());
        assert!(Request::from_args(&s(&["apply-lever", "x"])).is_err());
        assert!(Request::from_args(&s(&["run-action", "x", "a b"])).is_err());
        assert!(Request::from_args(&s(&["run-action", "x", "a", "b"])).is_err());
        assert!(Request::from_args(&s(&["vpn-import", "wg0"])).is_err(), "digest required");
        assert!(Request::from_args(&s(&["vpn-import", "wg0", &"AB".repeat(32)])).is_err());
        assert!(Request::from_args(&s(&["vpn-import", "wg0", &"ab".repeat(31)])).is_err());
    }

    /// Finding 14: lever arguments with `:` `,` `+` (CPU tune `1:90`, IRQ
    /// pinning `0,2-3`, MSI `1:2-3`) reach the helper on Windows; anything
    /// that would need quoting is still refused before UAC.
    #[test]
    fn windows_command_line_carries_lever_args_and_nothing_else() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        for r in [
            Request::ApplyLever { id: "win.cpu.tune".into(), arg: "1:90".into() },
            Request::ApplyLever { id: "win.irq.pin.dev1".into(), arg: "0,2-3".into() },
            Request::ApplyLever { id: "win.msi.dev1".into(), arg: "1:2-3".into() },
            Request::ApplyLever { id: "gpu.nv.core-offset".into(), arg: "-150".into() },
            Request::ApplyLever { id: "gpu.nv.mem-offset".into(), arg: "+500".into() },
            Request::VpnImport { name: "home".into(), sha256: "0f".repeat(32) },
        ] {
            let mut args = r.to_args();
            args.extend(s(&["--nonce", &"1".repeat(32)]));
            let line = command_line(&args).unwrap();
            // What CommandLineToArgvW gives back for a line with no quotes,
            // backslashes or tabs: the space-separated words.
            let back: Vec<String> = line.split(' ').map(str::to_string).collect();
            let (nonce, rest) = split_nonce(&back).unwrap();
            assert_eq!(nonce.as_deref(), Some("1".repeat(32).as_str()));
            assert_eq!(Request::from_args(rest).unwrap(), r);
        }
        for bad in ["a b", "a\"b", "a\\b", "%PATH%", "a^b", "a&b", "a|b", "", "a\tb", "\u{e9}"] {
            assert!(command_line(&s(&["apply-lever", "x", bad])).is_err(), "{bad:?}");
        }
    }

    /// Finding 13: an answer is only taken for the request that asked.
    #[test]
    fn answers_match_by_nonce() {
        let (a, b) = (new_nonce(), new_nonce());
        assert!(valid_nonce(&a) && valid_nonce(&b) && a != b);
        let ok = Response::ok("done", serde_json::Value::Null);
        let text = encode_answer(&a, &ok);
        assert_eq!(decode_answer(text.as_bytes(), &a), Some(ok));
        assert_eq!(decode_answer(text.as_bytes(), &b), None, "another run's answer");
        assert_eq!(decode_answer(br#"{"ok":true,"message":"x"}"#, &a), None, "a bare response has no nonce");
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let args = s(&["ping", "--nonce", &a]);
        assert_eq!(split_nonce(&args).unwrap(), (Some(a.clone()), &args[..1]));
        assert!(split_nonce(&s(&["ping", "--nonce", "xyz"])).is_err());
        assert!(split_nonce(&s(&["--nonce", &a, "ping"])).is_err());
        assert_eq!(split_nonce(&s(&["ping"])).unwrap().0, None);
    }
}
