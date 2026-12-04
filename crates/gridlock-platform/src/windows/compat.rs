//! The small surface the legacy Windows modules expect (`util::ps`,
//! `regcore::is_elevated`, `restore::reg_read_raw`, Tauri's
//! `spawn_blocking`…), implemented once so those modules port with their
//! logic untouched.
//!
//! PowerShell rules: spawned by absolute path from `GetSystemDirectoryW`
//! (never the bare name) with a rebuilt environment (`crate::winenv`), no
//! window, no profile, module path pinned to admin-only folders. Untrusted
//! values reach a script only as `GL_*` environment variables (`ps_env`).

use super::io::reg_read;
use gridlock_core::Value as RV;
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::task::{Context, Poll, Waker};

pub const NO_WINDOW: u32 = 0x0800_0000;

pub static SYS: LazyLock<Mutex<Option<sysinfo::System>>> = LazyLock::new(|| Mutex::new(sysinfo::System::new_all().ok()));

pub fn windows_dir() -> String {
    super::windows_dir()
}

pub fn program_data() -> PathBuf {
    super::program_data()
}

pub fn is_elevated() -> bool {
    super::is_elevated()
}

pub fn cpu_name() -> String {
    let Ok(mut s) = sysinfo::System::new() else { return String::new() };
    s.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
    s.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default()
}

pub use crate::winenv::ps_quote;

pub fn ps(cmd: &str) -> (String, String, bool) {
    ps_env(cmd, &[])
}

/// powershell.exe by absolute path (`GetSystemDirectoryW`), with the clean
/// environment of `crate::winenv` (nothing inherited: no user `PATH`,
/// `PSModulePath`, `SystemRoot` or profiler variables), no profile, no
/// window, and a prologue that pins the module path to admin-only folders
/// and defines `$sys32` / `$win` for absolute tool paths. Untrusted values
/// reach the script only as `GL_*` variables.
pub fn ps_command(cmd: &str, env: &[(&str, &str)]) -> Result<Command, String> {
    let paths = super::win_paths();
    let script = format!("{}{cmd}", crate::winenv::ps_prologue(&paths));
    let mut c = super::clean_command(paths.powershell());
    c.args(crate::winenv::ps_args(&script)).stdin(std::process::Stdio::null());
    for (k, v) in env {
        if !crate::winenv::script_var_ok(k) {
            return Err(format!("refusing script variable {k}"));
        }
        c.env(k, v);
    }
    Ok(c)
}

/// Run a script with untrusted values as `$env:GL_*` variables.
pub fn ps_env(cmd: &str, env: &[(&str, &str)]) -> (String, String, bool) {
    let mut c = match ps_command(cmd, env) {
        Ok(c) => c,
        Err(e) => return (String::new(), e, false),
    };
    match c.output() {
        Ok(o) => (
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
            String::from_utf8_lossy(&o.stderr).trim().to_string(),
            o.status.success(),
        ),
        Err(e) => (String::new(), e.to_string(), false),
    }
}

/// Tauri's `spawn_blocking`, synchronously: GridLock already runs this work on
/// a worker thread.
#[derive(Debug)]
pub struct JoinError;
impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("worker failed")
    }
}

pub fn spawn_blocking<T>(f: impl FnOnce() -> T) -> std::future::Ready<Result<T, JoinError>> {
    std::future::ready(Ok(f()))
}

pub fn blocking(f: impl FnOnce() -> serde_json::Value) -> std::future::Ready<serde_json::Value> {
    std::future::ready(f())
}

/// Drive one of the legacy `async fn`s to completion (they only await
/// already-ready futures).
pub fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// The legacy `restore::RegValue`.
#[derive(Debug, Clone, PartialEq)]
pub enum RegValue {
    Dword(u32),
    Sz(String),
    Raw { ty: u32, bytes: Vec<u8> },
}

fn reg_key(key: &str) -> String {
    // Legacy keys are `HKLM:\…`; the IO layer takes `HKLM\…`.
    key.replacen("HKLM:\\", "HKLM\\", 1).replacen("HKCU:\\", "HKCU\\", 1)
}

pub fn reg_read_raw(key: &str, name: &str) -> Option<RegValue> {
    match reg_read(&reg_key(key), name).ok().flatten()? {
        RV::U32(v) => Some(RegValue::Dword(v)),
        RV::Text(s) => Some(RegValue::Sz(s)),
        RV::Raw { ty, bytes } => Some(RegValue::Raw { ty, bytes }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueProbe {
    Present,
    Absent,
    Error,
}

pub fn reg_value_probe(key: &str, name: &str) -> ValueProbe {
    match reg_read(&reg_key(key), name) {
        Ok(Some(_)) => ValueProbe::Present,
        Ok(None) => ValueProbe::Absent,
        Err(_) => ValueProbe::Error,
    }
}

pub fn reg_subkey_names(key: &str) -> Option<Vec<String>> {
    super::io::subkey_names(&reg_key(key)).ok()
}

pub fn data_dir() -> PathBuf {
    super::data_dir()
}

// ── Power schemes (the legacy `powercore`, read side) ─────────────────
pub const SCHEME_HIGH_PERF: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
pub const SCHEME_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

pub fn parse_guid(s: &str) -> Option<::windows::core::GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(::windows::core::GUID::from_u128)
}

pub fn get_active_scheme() -> Option<String> {
    super::io::active_scheme().ok()
}

pub fn read_index_in(scheme: &str, sub: &str, setting: &str, ac: bool) -> Option<u32> {
    use ::windows::Win32::System::Power::{PowerReadACValueIndex, PowerReadDCValueIndex};
    let scheme = parse_guid(scheme)?;
    let sg = parse_guid(sub)?;
    let pg = parse_guid(setting)?;
    let mut val: u32 = 0;
    // SAFETY: GUIDs and the out value outlive the call.
    let rc: u32 = unsafe {
        if ac {
            PowerReadACValueIndex(None, Some(&scheme), Some(&sg), Some(&pg), &mut val).0
        } else {
            PowerReadDCValueIndex(None, Some(&scheme), Some(&sg), Some(&pg), &mut val)
        }
    };
    (rc == 0).then_some(val)
}
