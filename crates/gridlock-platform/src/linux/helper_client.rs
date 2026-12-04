//! Running the privileged helper through polkit (`pkexec`).
//!
//! The helper must be installed at a fixed root-owned path that the polkit
//! policy names; GridLock never asks pkexec to run a binary from the user's
//! home or the build tree. Not installed ⇒ admin tweaks are unavailable and
//! the UI says so (fail closed).

use gridlock_core::protocol::{Request, Response};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

pub const HELPER_PATH: &str = "/usr/libexec/gridlock/gridlock-helper";
pub const POLKIT_POLICY: &str = "/usr/share/polkit-1/actions/io.github.highimartist.gridlock.policy";
const PKEXEC: &str = "/usr/bin/pkexec";

pub fn installed() -> Result<(), String> {
    for (p, what) in [(HELPER_PATH, "privileged helper"), (POLKIT_POLICY, "polkit policy"), (PKEXEC, "pkexec")] {
        if !Path::new(p).exists() {
            return Err(format!("{what} not installed ({p})"));
        }
    }
    Ok(())
}

pub fn run(req: &Request, stdin: Option<&str>) -> Response {
    if let Err(e) = installed() {
        return Response::err(format!("Admin changes are unavailable: {e}. See packaging/linux/README in the GridLock source."));
    }
    let mut cmd = Command::new(PKEXEC);
    cmd.arg(HELPER_PATH).args(req.to_args()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Response::err(format!("couldn't start pkexec: {e}")),
    };
    if let (Some(text), Some(mut si)) = (stdin, child.stdin.take())
        && let Err(e) = si.write_all(text.as_bytes())
    {
        return Response::err(format!("couldn't pass data to the helper: {e}"));
    }
    let out = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => return Response::err(format!("helper failed: {e}")),
    };
    match out.status.code() {
        // pkexec: 126 = dialog dismissed / not authorized, 127 = auth failed.
        Some(126) | Some(127) => Response::err("Not authorized — nothing was changed."),
        _ => serde_json::from_slice::<Response>(&out.stdout).unwrap_or_else(|_| {
            Response::err(format!("helper gave no answer (exit {:?}): {}", out.status.code(), String::from_utf8_lossy(&out.stderr).trim()))
        }),
    }
}

#[cfg(test)]
mod tests {
    use gridlock_core::protocol::VERBS;

    const POLICY: &str = include_str!("../../../../packaging/linux/io.github.highimartist.gridlock.policy");

    fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
        let i = s.find(a)? + a.len();
        Some(&s[i..i + s[i..].find(b)?])
    }

    /// Finding 3: one polkit action per request kind, each asking for the
    /// admin password every time and naming the exact request; no catch-all.
    #[test]
    fn polkit_policy_has_one_honest_action_per_request() {
        let actions: Vec<&str> = POLICY.split("<action id=\"").skip(1).collect();
        assert_eq!(actions.len(), VERBS.len());
        let mut verbs = Vec::new();
        for a in &actions {
            let verb = between(a, "exec.argv1\">", "<").expect("every action is tied to a first argument");
            assert!(a.starts_with(&format!("io.github.highimartist.gridlock.{verb}\"")), "{a}");
            assert_eq!(between(a, "exec.path\">", "<"), Some(super::HELPER_PATH));
            assert_eq!(between(a, "<allow_active>", "<"), Some("auth_admin"), "{verb}");
            assert_eq!(between(a, "<allow_any>", "<"), Some("no"), "{verb}");
            assert_eq!(between(a, "<allow_inactive>", "<"), Some("no"), "{verb}");
            let msg = between(a, "<message>", "</message>").unwrap();
            assert!(msg.contains("$(command_line)"), "{verb}");
            assert!(!msg.contains('<') && !msg.contains('&'), "{verb}");
            verbs.push(verb);
        }
        let mut want: Vec<&str> = VERBS.to_vec();
        want.sort();
        verbs.sort();
        assert_eq!(verbs, want);
        let msg =
            |v: &str| actions.iter().find(|a| a.contains(&format!("argv1\">{v}<"))).and_then(|a| between(a, "<message>", "<")).unwrap();
        assert!(msg("killswitch-disarm").contains("OFF"));
        assert!(msg("rollback-all").contains("EVERY"));
        assert!(msg("vpn-import").contains("see your traffic"));
    }
}
