//! gridlock-helper — the only GridLock code that runs as root / Administrator.
//!
//! One request per run, given as arguments (`apply-tweak <id>`,
//! `killswitch-arm <tunnel>`, …), answered with one JSON line on stdout.
//! Linux: started by `pkexec` from `/usr/libexec/gridlock/gridlock-helper`
//! under one polkit action per request kind.
//! Windows: started elevated through UAC with a trailing `--nonce <hex>`;
//! the answer is also written to
//! `%ProgramData%\GridLock\helper\answer-<nonce>.json`.
//!
//! It never takes a path or a value from the caller: requests carry
//! identifiers only, and every target and value is re-derived from the live
//! system and checked against the allowlist. It always runs on the real
//! system — the simulation mode never goes through this binary.

// Windows: no console window. Output goes to the answer file; the only
// window is the confirmation for sensitive requests.
#![cfg_attr(windows, windows_subsystem = "windows")]

use gridlock_core::protocol::{Request, Response};
use gridlock_platform::{Platform, handle_request};

#[cfg(target_os = "linux")]
fn privileged() -> bool {
    gridlock_platform::linux::io::is_root()
}

#[cfg(windows)]
fn privileged() -> bool {
    gridlock_platform::windows::is_elevated()
}

/// The config text of a `vpn-import`, for the request's digest.
fn read_input(sha256: Option<&str>) -> Result<String, String> {
    let sha256 = sha256.ok_or("this request takes no input")?;
    #[cfg(windows)]
    {
        // UAC can't pass stdin: the UI holds the text in a handoff file.
        gridlock_platform::windows::helper_client::take_import(sha256)
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        const MAX_STDIN: u64 = 64 * 1024;
        let mut s = String::new();
        std::io::stdin().take(MAX_STDIN + 1).read_to_string(&mut s).map_err(|e| format!("couldn't read the config: {e}"))?;
        if s.len() as u64 > MAX_STDIN {
            return Err("input larger than 64 KiB".into());
        }
        gridlock_platform::approved_text(s, sha256)
    }
}

fn run(args: &[String]) -> Response {
    if !privileged() {
        return Response::err("gridlock-helper must run as root / Administrator (GridLock starts it through polkit or UAC)");
    }
    let req = match Request::from_args(args) {
        Ok(r) => r,
        Err(e) => return Response::err(format!("refused: {e}")),
    };
    eprintln!("gridlock-helper: {}", req.to_args().join(" "));
    let sha = match &req {
        Request::VpnImport { sha256, .. } => Some(sha256.clone()),
        _ => None,
    };
    #[cfg(windows)]
    {
        // Read an import first, so the confirmation can name its servers.
        let input = sha.as_deref().map(|s| read_input(Some(s)));
        if req.sensitive() && !gridlock_platform::windows::confirm(&confirmation_text(&req, input.as_ref())) {
            return Response::err("Cancelled in GridLock's confirmation — nothing was changed.");
        }
        handle_request(&Platform::real(), req, move || input.unwrap_or_else(|| Err("this request takes no input".into())))
    }
    #[cfg(not(windows))]
    handle_request(&Platform::real(), req, move || read_input(sha.as_deref()))
}

/// What the Windows confirmation says: the request in plain words, plus the
/// servers of a config about to be imported.
#[cfg(windows)]
fn confirmation_text(req: &Request, input: Option<&Result<String, String>>) -> String {
    use gridlock_core::vpn::{Endpoint, validate_config};
    let mut text = req.describe();
    if let Some(Ok(conf)) = input
        && let Ok(parsed) = validate_config(conf)
    {
        let eps: Vec<String> = parsed
            .endpoints
            .iter()
            .map(|e| match e {
                Endpoint::Addr(a) => a.to_string(),
                Endpoint::Host { host, port } => format!("{host}:{port}"),
            })
            .collect();
        text.push_str(&format!("\n\nVPN server(s): {}", if eps.is_empty() { "none listed".into() } else { eps.join(", ") }));
    }
    text
}

fn main() {
    #[cfg(windows)]
    gridlock_platform::windows::harden_dll_search();
    // Nothing from the caller's environment reaches the privileged code or a
    // tool it starts (an elevated process inherits HKCU\Environment).
    // SAFETY: first statements of main; no other thread exists yet.
    #[cfg(windows)]
    unsafe {
        gridlock_platform::windows::sanitize_process_env()
    };
    // SAFETY: as above.
    #[cfg(target_os = "linux")]
    unsafe {
        gridlock_platform::linux::sanitize_process_env()
    };
    let all: Vec<String> = std::env::args().skip(1).collect();
    let (nonce, resp) = match gridlock_core::protocol::split_nonce(&all) {
        Ok((nonce, args)) => (nonce, run(args)),
        Err(e) => (None, Response::err(format!("refused: {e}"))),
    };
    let line = serde_json::to_string(&resp).unwrap_or_else(|_| r#"{"ok":false,"message":"encode error"}"#.into());
    #[cfg(windows)]
    if let Some(n) = &nonce {
        gridlock_platform::windows::helper_client::write_answer(n, &resp);
    }
    #[cfg(not(windows))]
    let _ = nonce;
    println!("{line}");
    std::process::exit(if resp.ok { 0 } else { 1 });
}
