//! The OS layer behind one facade, [`Platform`]. The UI and the privileged
//! helper both use it; the helper's request handling ([`handle_request`])
//! lives here so the simulation mode runs the exact same code in-process.
//!
//! Modes:
//! * **Real** — root `/` (Linux) / the live registry (Windows). Admin changes
//!   go through the privileged helper.
//! * **Simulated** — `GRIDLOCK_SIM_ROOT=<dir>`: every read and write happens
//!   inside that directory tree (Linux), admin requests run in-process. Used
//!   by tests and for trying the UI without touching the machine.

use gridlock_core::protocol::{Request, Response};
use gridlock_core::tweak::Privilege;
use gridlock_core::{SnapshotStore, SystemIo, Tweak, engine};
use gridlock_gpu::{GpuInfo, SysRoot};
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};

pub mod actions;
pub mod cpuinfo;
pub mod debloat;
pub mod display;
pub mod evidence;
pub mod explain;
pub mod games;
pub mod irq;
pub mod latency;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod nvcpl;
pub mod nvdriver;
pub mod proofrun;
pub mod scan;
pub mod troubleshoot;
pub mod update;
pub mod vpnloc;
pub mod wincat;
#[cfg(windows)]
pub mod windows;
pub mod winenv;
pub mod winhandoff;
pub mod winpower;
pub mod winprofile;
pub mod winprograms;
pub mod winreg_policy;
pub mod winscripts;
pub mod winsim;

/// SHA-256 of a VPN config, as `vpn-import` carries it: the helper refuses
/// any text whose digest differs from the one in the request.
pub fn config_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// This user's GridLock settings folder: `%APPDATA%\GridLock` (from the
/// shell, not the environment) or `$XDG_CONFIG_HOME/gridlock`.
pub fn user_config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows::known_folder(&::windows::Win32::UI::Shell::FOLDERID_RoamingAppData).map(|d| d.join("GridLock"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".config")))
            .map(|d| d.join("gridlock"))
    }
}

/// `$XDG_STATE_HOME/gridlock` or `~/.local/state/gridlock`; only absolute
/// paths count. `None` without either (no fallback folder).
pub fn user_state_dir(xdg_state_home: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>) -> Option<PathBuf> {
    xdg_state_home
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(PathBuf::from).filter(|h| h.is_absolute()).map(|h| h.join(".local/state")))
        .map(|d| d.join("gridlock"))
}

/// This user's local GridLock data (quarantine): `%LOCALAPPDATA%\GridLock`
/// or `$XDG_DATA_HOME/gridlock` (`~/.local/share/gridlock`).
pub fn user_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows::known_folder(&::windows::Win32::UI::Shell::FOLDERID_LocalAppData).map(|d| d.join("GridLock"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".local/share")))
            .map(|d| d.join("gridlock"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Pass,
    Warn,
    Fail,
    Unknown,
}

/// One line of a status report (security posture, gaming tools…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    pub detail: String,
}

impl Check {
    pub fn new(name: &str, state: CheckState, detail: &str) -> Self {
        Check { name: name.into(), state, detail: detail.into() }
    }
}

/// The hardening score: pass = 1 point, warn = ½, fail = 0, over the checks
/// whose state is known. Unknown checks are counted separately and never
/// treated as passing (fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Score {
    /// 0–100, `None` when no check could be read.
    pub score: Option<u8>,
    pub pass: usize,
    pub warn: usize,
    pub fail: usize,
    pub unknown: usize,
}

pub fn hardening_score(checks: &[Check]) -> Score {
    let n = |s: CheckState| checks.iter().filter(|c| c.state == s).count();
    let (pass, warn, fail, unknown) = (n(CheckState::Pass), n(CheckState::Warn), n(CheckState::Fail), n(CheckState::Unknown));
    let known = pass + warn + fail;
    let score = (known > 0).then(|| ((pass as f32 + warn as f32 * 0.5) / known as f32 * 100.0).round() as u8);
    Score { score, pass, warn, fail, unknown }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct VpnStatus {
    /// `None` when the WireGuard tools are present; otherwise what's missing.
    pub missing_tools: Option<String>,
    pub configs: Vec<String>,
    pub interfaces: Vec<Interface>,
    /// The tunnel the kill switch permits, when armed.
    pub killswitch: Option<String>,
}

/// A named set of tweaks applied together ("FPS boost"). Each tweak keeps
/// its own restore point; a tweak that is refused on this system is skipped
/// and the reason reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Bundle {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub tweaks: &'static [&'static str],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct BundleReport {
    pub applied: Vec<String>,
    pub already_on: Vec<String>,
    /// (tweak name, why) — refused here, nothing written.
    pub skipped: Vec<(String, String)>,
    /// (tweak name, error) — that tweak undid itself; others are unaffected.
    pub failed: Vec<(String, String)>,
}

impl BundleReport {
    pub fn merge(&mut self, o: BundleReport) {
        self.applied.extend(o.applied);
        self.already_on.extend(o.already_on);
        self.skipped.extend(o.skipped);
        self.failed.extend(o.failed);
    }
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("Applied {}", self.applied.len())];
        if !self.already_on.is_empty() {
            parts.push(format!("{} already on", self.already_on.len()));
        }
        let list = |v: &[(String, String)]| v.iter().map(|(n, w)| format!("{n} ({w})")).collect::<Vec<_>>().join("; ");
        if !self.skipped.is_empty() {
            parts.push(format!("skipped {}: {}", self.skipped.len(), list(&self.skipped)));
        }
        if !self.failed.is_empty() {
            parts.push(format!("FAILED {}: {}", self.failed.len(), list(&self.failed)));
        }
        parts.join(", ")
    }
    pub fn into_response(self) -> Response {
        let ok = self.failed.is_empty();
        let msg = self.summary();
        Response { ok, message: msg, detail: json!({ "bundle": self }) }
    }
}

/// Apply the tweaks of `bundle` that need `privilege`, one by one, through
/// the normal engine (snapshot, write, read back, undo on failure).
/// Put back every tweak of bundle `id` that `store` holds an original for.
pub fn rollback_bundle(p: &Platform, id: &str, store: &SnapshotStore) -> Response {
    let Some(b) = p.bundles().iter().find(|b| b.id == id) else { return Response::err(format!("unknown bundle {id}")) };
    let held: Vec<String> = match store.list() {
        Ok(v) => v.into_iter().map(|e| e.tweak_id).collect(),
        Err(e) => return Response::err(e.to_string()),
    };
    let (mut restored, mut failed) = (0usize, Vec::new());
    for tid in p.bundle_ids(b) {
        if !held.contains(&tid) {
            continue;
        }
        match engine::rollback_tweak(&tid, p.io(), store) {
            Ok(r) if r.failed.is_empty() => restored += r.restored,
            Ok(r) => failed.extend(r.failed),
            Err(e) => failed.push(format!("{tid}: {e}")),
        }
    }
    if failed.is_empty() {
        Response::ok(format!("Reverted {restored} value(s)"), serde_json::Value::Null)
    } else {
        Response::err(format!("Reverted {restored}, failed: {}", failed.join("; ")))
    }
}

pub fn apply_bundle(p: &Platform, bundle: &Bundle, privilege: Privilege, store: &SnapshotStore) -> BundleReport {
    let cat = p.catalog(&p.gpus());
    let io = p.io();
    let mut r = BundleReport::default();
    for id in p.bundle_ids(bundle) {
        let Some(t) = cat.iter().find(|t| t.meta().id == id) else {
            continue; // not offered on this system at all
        };
        let m = t.meta();
        if m.privilege != privilege {
            continue;
        }
        if let gridlock_core::tweak::Detection::Refused { refusal } = t.detect(io) {
            r.skipped.push((m.name.clone(), refusal.to_string()));
            continue;
        }
        match t.apply(io, store) {
            Ok(rep) if rep.already_applied => r.already_on.push(m.name.clone()),
            Ok(_) => r.applied.push(m.name.clone()),
            Err(e) => r.failed.push((m.name.clone(), e.to_string())),
        }
    }
    r
}

pub struct Platform {
    root: PathBuf,
    simulated: bool,
    #[cfg(target_os = "linux")]
    io: linux::io::LinuxIo,
    #[cfg(windows)]
    io: windows::io::WinIo,
}

pub const SIM_ENV: &str = "GRIDLOCK_SIM_ROOT";

impl Platform {
    /// Real unless `GRIDLOCK_SIM_ROOT` names a directory.
    pub fn from_env() -> Self {
        match std::env::var_os(SIM_ENV) {
            Some(r) if !r.is_empty() => Platform::simulated(PathBuf::from(r)),
            _ => Platform::real(),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn real() -> Self {
        Platform { root: PathBuf::from("/"), simulated: false, io: linux::io::LinuxIo::real() }
    }
    #[cfg(target_os = "linux")]
    pub fn simulated(root: PathBuf) -> Self {
        Platform { io: linux::io::LinuxIo::simulated(&root), root, simulated: true }
    }

    #[cfg(windows)]
    pub fn real() -> Self {
        Platform { root: PathBuf::from("C:\\"), simulated: false, io: windows::io::WinIo::real() }
    }
    #[cfg(windows)]
    pub fn simulated(root: PathBuf) -> Self {
        Platform { io: windows::io::WinIo::simulated(&root), root, simulated: true }
    }

    pub fn os_name(&self) -> &'static str {
        if cfg!(windows) { "Windows" } else { "Linux" }
    }
    pub fn is_simulated(&self) -> bool {
        self.simulated
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn io(&self) -> &dyn SystemIo {
        &self.io
    }
    pub fn sys_root(&self) -> SysRoot {
        SysRoot(self.root.clone())
    }

    /// GPUs. In simulation only the fake sysfs is read (no NVML).
    pub fn gpus(&self) -> Vec<GpuInfo> {
        if self.simulated {
            #[cfg(target_os = "linux")]
            return gridlock_gpu::sysfs_gpus(&self.sys_root());
            #[cfg(not(target_os = "linux"))]
            return Vec::new();
        }
        gridlock_gpu::detect(&self.sys_root())
    }

    /// Every tweak for this OS plus the GPU tweaks for `gpus`.
    pub fn catalog(&self, gpus: &[GpuInfo]) -> Vec<Box<dyn Tweak>> {
        #[cfg(target_os = "linux")]
        let mut v = linux::tweaks::catalog(&self.root);
        #[cfg(windows)]
        let mut v = {
            let mut v = wincat::catalog(self.io.power_schemes());
            v.extend(winpower::tweaks(&self.cpu_name(), windows::has_battery()));
            v.extend(windows::amd::tweaks());
            v.extend(latency::detect::win_catalog().0);
            v
        };
        #[cfg(target_os = "linux")]
        v.extend(linux::cpu::tweaks(&self.root));
        #[cfg(target_os = "linux")]
        v.extend(latency::detect::linux_catalog(self).0);
        v.extend(gridlock_gpu::tweaks(&self.sys_root(), gpus));
        v.extend(nvcpl::catalog(self, gpus).0);
        v
    }

    /// The tweak ids of a bundle on this machine. Windows' "Boost everything"
    /// is every FPS Boost switch, minus what a dual-CCD X3D CPU needs left alone.
    pub fn bundle_ids(&self, b: &Bundle) -> Vec<String> {
        if b.id == "win.bundle.fps" {
            return wincat::fps_bundle_ids(winpower::x3d_kind(&self.cpu_name()) == winpower::X3dKind::DualCcd);
        }
        b.tweaks.iter().map(|s| s.to_string()).collect()
    }

    /// The CPU's marketing name (`AMD Ryzen 7 7800X3D 8-Core Processor`).
    pub fn cpu_name(&self) -> String {
        let Ok(mut sys) = sysinfo::System::new() else { return String::new() };
        sys.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default()
    }

    /// Tweaks that take an argument (GPU clocks/fans, CPU tuning, IRQ
    /// affinity…), for this OS and these GPUs.
    pub fn levers(&self, gpus: &[GpuInfo]) -> Vec<Box<dyn gridlock_core::lever::Lever>> {
        let mut v = gridlock_gpu::levers(gpus);
        #[cfg(windows)]
        v.extend(winpower::levers());
        #[cfg(windows)]
        v.extend(latency::detect::win_catalog().1);
        #[cfg(target_os = "linux")]
        v.extend(latency::detect::linux_catalog(self).1);
        #[cfg(target_os = "linux")]
        v.extend(linux::cpu::levers(&self.root));
        v.extend(irq::levers(self));
        v.extend(nvcpl::catalog(self, gpus).1);
        v
    }

    pub fn bundles(&self) -> &'static [Bundle] {
        #[cfg(target_os = "linux")]
        return linux::tweaks::BUNDLES;
        #[cfg(windows)]
        return wincat::BUNDLES;
    }

    /// The boot watchdog marker (Windows: armed only for reboot-to-revert
    /// levers such as MSI mode; Linux never needs it).
    pub fn watchdog(&self) -> gridlock_core::watchdog::Watchdog {
        #[cfg(windows)]
        if !self.simulated {
            return gridlock_core::watchdog::Watchdog::new(windows::data_dir().join("watchdog").join("pending.json"));
        }
        gridlock_core::watchdog::Watchdog::new(self.root.join("var/lib/gridlock/watchdog/pending.json"))
    }

    /// Whether the boot watchdog can act: the Windows service is registered.
    /// Linux needs none (every Linux admin change is runtime state).
    pub fn watchdog_service_ready(&self) -> bool {
        #[cfg(windows)]
        if !self.simulated {
            return windows::watchdog_service_installed();
        }
        self.simulated
    }

    /// The root/SYSTEM-owned store the helper writes (world-readable).
    pub fn admin_store(&self) -> SnapshotStore {
        #[cfg(windows)]
        if !self.simulated {
            // Derived from the Windows directory, not %ProgramData% (user-steerable).
            return SnapshotStore::open(windows::data_dir().join("snapshots.json"));
        }
        SnapshotStore::open(self.root.join("var/lib/gridlock/snapshots.json"))
    }

    /// The per-user store for changes that need no admin rights: this
    /// user's state folder (folder 0700, files 0600). Without a home folder
    /// there is no store — never a shared fallback such as /tmp, where
    /// another user could plant one.
    pub fn user_store(&self) -> SnapshotStore {
        if self.simulated {
            return SnapshotStore::open_private(self.root.join("home/state/gridlock/snapshots.json"));
        }
        #[cfg(windows)]
        let dir = windows::known_folder(&::windows::Win32::UI::Shell::FOLDERID_LocalAppData).map(|d| d.join("GridLock"));
        #[cfg(not(windows))]
        let dir = user_state_dir(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"));
        match dir {
            Some(d) => SnapshotStore::open_private(d.join("snapshots.json")),
            None => SnapshotStore::unavailable(
                "no home folder, so GridLock has nowhere private to keep restore points; per-user changes are off",
            ),
        }
    }

    pub fn security_checks(&self) -> Vec<Check> {
        #[cfg(target_os = "linux")]
        return linux::security::checks(&self.root);
        #[cfg(windows)]
        return wincat::security_checks(&|k: &str, n: &str| self.io.reg(k, n));
    }

    /// Gaming helpers present on the system.
    pub fn gaming_checks(&self) -> Vec<Check> {
        #[cfg(target_os = "linux")]
        return games::readiness(self);
        #[cfg(windows)]
        return wincat::gaming_checks(&|k: &str, n: &str| self.io.reg(k, n));
    }

    pub fn vpn_status(&self) -> VpnStatus {
        #[cfg(target_os = "linux")]
        return linux::vpn::status(&self.root, self.simulated);
        #[cfg(windows)]
        return windows::vpn::status(self);
    }

    /// Whether admin requests can run (helper installed, or simulation).
    pub fn helper_ready(&self) -> Result<(), String> {
        if self.simulated {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        return linux::helper_client::installed();
        #[cfg(windows)]
        return windows::helper_client::installed();
    }

    /// Run a request with admin rights: in simulation in-process (the same
    /// handler the helper uses), otherwise through the OS consent prompt.
    pub fn run_admin(&self, req: Request, stdin: Option<&str>) -> Response {
        if self.simulated {
            let input = stdin.map(str::to_string);
            return handle_request(self, req, move || input.ok_or_else(|| "no input".to_string()));
        }
        #[cfg(target_os = "linux")]
        return linux::helper_client::run(&req, stdin);
        #[cfg(windows)]
        return windows::helper_client::run(&req, stdin);
    }
}

/// The privileged side. Takes identifiers only and re-derives everything
/// from the live system; the caller is never trusted for a target or value.
pub fn handle_request(p: &Platform, req: Request, stdin: impl FnOnce() -> Result<String, String>) -> Response {
    // Windows: GridLock's ProgramData folders must exist and be locked down
    // before any state in them is trusted (fail closed).
    #[cfg(windows)]
    if !p.is_simulated()
        && let Err(e) = windows::ensure_data_dirs()
    {
        return Response::err(e);
    }
    let io = p.io();
    let store = p.admin_store();
    let vpn = |r: Result<String, String>| match r {
        Ok(m) => Response::ok(m, serde_json::Value::Null),
        Err(e) => Response::err(e),
    };
    match req {
        Request::Ping => Response::ok("ready", json!({ "simulated": p.is_simulated(), "os": p.os_name() })),
        Request::ApplyTweak { id } => {
            let gpus = p.gpus();
            let cat = p.catalog(&gpus);
            let Some(t) = cat.iter().find(|t| t.meta().id == id) else {
                return Response::err(format!("unknown tweak {id}"));
            };
            if t.meta().privilege != Privilege::Admin {
                return Response::err("this change doesn't need admin rights; GridLock applies it without the helper");
            }
            match t.apply(io, &store) {
                Ok(r) if r.already_applied => Response::ok("Already on — nothing changed", json!({ "report": r })),
                Ok(r) => Response::ok(
                    format!("Applied: {} change(s), each read back and verified", r.changed),
                    json!({ "report": r, "verify": t.verify(io) }),
                ),
                Err(e) => Response::err(e.to_string()),
            }
        }
        Request::ApplyBundle { id } => match p.bundles().iter().find(|b| b.id == id) {
            Some(b) => apply_bundle(p, b, Privilege::Admin, &store).into_response(),
            None => Response::err(format!("unknown bundle {id}")),
        },
        Request::RollbackTweak { id } => rollback_response(engine::rollback_tweak(&id, io, &store)),
        Request::RollbackAll => rollback_response(engine::rollback_all(io, &store)),
        Request::ApplyLever { id, arg } => {
            let gpus = p.gpus();
            let levers = p.levers(&gpus);
            let Some(l) = levers.iter().find(|l| l.meta().id == id) else {
                return Response::err(format!("unknown lever {id}"));
            };
            if l.meta().privilege != Privilege::Admin {
                return Response::err("this change doesn't need admin rights; GridLock applies it without the helper");
            }
            let t = gridlock_core::lever::WithArg { lever: l.as_ref(), arg };
            // Reboot-to-revert levers arm the boot watchdog first; if the
            // apply then fails (and was undone), a marker this call created is
            // removed again.
            let was_armed = p.watchdog().status().ok().flatten().is_some();
            let r = irq::before_apply(p, &t).and_then(|armed| {
                t.apply(io, &store).map_err(|e| {
                    if armed && !was_armed {
                        let _ = p.watchdog().disarm();
                    }
                    e.to_string()
                })
            });
            match r {
                Ok(r) if r.already_applied => Response::ok("Already set — nothing changed", json!({ "report": r })),
                Ok(r) => {
                    let mut msg = format!("Applied: {} change(s), each read back and verified", r.changed);
                    if let Some(note) = irq::after_apply(p, &t) {
                        msg.push_str(&note);
                    }
                    Response::ok(msg, json!({ "report": r, "verify": t.verify(io) }))
                }
                Err(e) => Response::err(e),
            }
        }
        Request::RunAction { id, arg } => actions::run(p, &id, arg.as_deref(), true),
        Request::RollbackBundle { id } => rollback_bundle(p, &id, &store),
        Request::WatchdogDisarm => match p.watchdog().disarm() {
            Ok(()) => {
                Response::ok("Boot watchdog disarmed — the change is kept; it can still be put back under Undo", serde_json::Value::Null)
            }
            Err(e) => Response::err(e),
        },
        #[cfg(target_os = "linux")]
        Request::VpnImport { name, sha256 } => match stdin().and_then(|t| approved_text(t, &sha256)) {
            Ok(text) => vpn(linux::vpn::import(&p.io, &name, &text)),
            Err(e) => Response::err(e),
        },
        #[cfg(target_os = "linux")]
        Request::VpnUp { name } => vpn(linux::vpn::up(&p.io, &name)),
        #[cfg(target_os = "linux")]
        Request::VpnDown { name } => vpn(linux::vpn::down(&p.io, &name)),
        #[cfg(target_os = "linux")]
        Request::VpnSwitch { from, to } => vpn(linux::vpn::switch(&p.io, &from, &to)),
        #[cfg(target_os = "linux")]
        Request::VpnBlockUntunneled { .. } => {
            Response::err("WireGuard's block-untunneled setting is a Windows feature; on Linux use GridLock's kill switch")
        }
        #[cfg(target_os = "linux")]
        Request::VpnForget { name } => vpn(linux::vpn::forget(&p.io, &name)),
        #[cfg(target_os = "linux")]
        Request::KillSwitchArm { tunnel } => vpn(linux::vpn::killswitch_arm(&p.io, &tunnel)),
        #[cfg(target_os = "linux")]
        Request::KillSwitchDisarm => vpn(linux::vpn::killswitch_disarm(&p.io)),
        #[cfg(target_os = "linux")]
        Request::KillSwitchStatus => vpn(linux::vpn::killswitch_check(&p.io)),
        #[cfg(windows)]
        other => vpn(windows::vpn::handle(p, other, stdin)),
    }
}

/// The import text, only if it is exactly what the request's digest names.
pub fn approved_text(text: String, sha256: &str) -> Result<String, String> {
    if config_digest(&text) == sha256 {
        Ok(text)
    } else {
        Err("the config changed after it was approved (digest mismatch); nothing was imported".into())
    }
}

fn rollback_response(r: Result<gridlock_core::tweak::RollbackReport, gridlock_core::TweakError>) -> Response {
    match r {
        Ok(rep) if rep.failed.is_empty() && rep.restored == 0 => Response::ok("Nothing to restore", json!({ "report": rep })),
        Ok(rep) if rep.failed.is_empty() => {
            Response::ok(format!("Restored {} value(s), each verified", rep.restored), json!({ "report": rep }))
        }
        Ok(rep) => Response {
            ok: false,
            message: format!("Restored {}, {} failed: {}", rep.restored, rep.failed.len(), rep.failed.join("; ")),
            detail: json!({ "report": rep }),
        },
        Err(e) => Response::err(e.to_string()),
    }
}

#[cfg(test)]
mod score_tests {
    use super::*;

    /// Finding 11: no shared temp folder when there is no home. (XDG paths:
    /// Linux only; Windows uses known folders.)
    #[test]
    #[cfg(not(windows))]
    fn user_state_dir_never_falls_back_to_temp() {
        let s = |v: &str| Some(std::ffi::OsString::from(v));
        assert_eq!(user_state_dir(None, None), None);
        assert_eq!(user_state_dir(s("relative"), s("also/relative")), None);
        assert_eq!(user_state_dir(None, s("/home/u")), Some(PathBuf::from("/home/u/.local/state/gridlock")));
        assert_eq!(user_state_dir(s("/x/state"), s("/home/u")), Some(PathBuf::from("/x/state/gridlock")));
    }

    #[test]
    fn score_ignores_unknown_and_halves_warnings() {
        let c = |s| Check::new("x", s, "");
        let s = hardening_score(&[c(CheckState::Pass), c(CheckState::Warn), c(CheckState::Fail), c(CheckState::Unknown)]);
        assert_eq!(s.score, Some(50));
        assert_eq!((s.pass, s.warn, s.fail, s.unknown), (1, 1, 1, 1));
        assert_eq!(hardening_score(&[c(CheckState::Unknown)]).score, None);
        assert_eq!(hardening_score(&[c(CheckState::Pass), c(CheckState::Pass)]).score, Some(100));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn helper_handler_applies_and_rolls_back_in_simulation() {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, s: &str| {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        w("proc/sys/vm/swappiness", "60\n");
        let p = Platform::simulated(t.path().to_path_buf());
        let r = p.run_admin(Request::ApplyTweak { id: "linux.vm.swappiness".into() }, None);
        assert!(r.ok, "{}", r.message);
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/swappiness")).unwrap(), "10");
        let r = p.run_admin(Request::ApplyTweak { id: "nope".into() }, None);
        assert!(!r.ok);
        let r = p.run_admin(Request::ApplyTweak { id: "linux.power.profile-performance".into() }, None);
        assert!(!r.ok, "user-level tweaks never go through the helper");
        let r = p.run_admin(Request::RollbackAll, None);
        assert!(r.ok, "{}", r.message);
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/swappiness")).unwrap(), "60");
    }

    #[test]
    fn bundle_applies_admin_part_and_reports_skips() {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, s: &str| {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        w("proc/sys/vm/swappiness", "60\n");
        w("proc/sys/vm/max_map_count", "65530\n");
        // split_lock_mitigate missing: that tweak is refused and skipped.
        let p = Platform::simulated(t.path().to_path_buf());
        let r = p.run_admin(Request::ApplyBundle { id: "linux.bundle.gaming".into() }, None);
        assert!(r.ok, "{}", r.message);
        // Swappiness has no measured FPS gain, so the bundle leaves it alone.
        assert!(r.message.starts_with("Applied 1"), "{}", r.message);
        assert!(r.message.contains("skipped 1"), "{}", r.message);
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/max_map_count")).unwrap(), "1048576");
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/swappiness")).unwrap(), "60\n");
        assert!(p.admin_store().entries_for("linux.vm.max-map-count").unwrap().len() == 1);
        assert!(!p.run_admin(Request::ApplyBundle { id: "nope".into() }, None).ok);
        let r = p.run_admin(Request::RollbackAll, None);
        assert!(r.ok, "{}", r.message);
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/max_map_count")).unwrap(), "65530");
    }

    #[test]
    fn kde_switches_change_one_line_and_restore_it() {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, s: &str| {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        let kwinrc = "[Compositing]\nAllowTearing=true\n\n[Plugins]\nblurEnabled=true\n\n[Xwayland]\nScale=1\n";
        w("home/.config/kwinrc", kwinrc);
        let p = Platform::simulated(t.path().to_path_buf());
        // Without Plasma the switches are not offered at all.
        assert!(!p.catalog(&[]).iter().any(|t| t.meta().id.starts_with("linux.kde.")));
        w("usr/bin/plasmashell", "");
        let cat = p.catalog(&[]);
        let get = |id: &str| cat.iter().find(|t| t.meta().id == id).unwrap_or_else(|| panic!("{id}"));
        let rd = |f: &str| std::fs::read_to_string(t.path().join("home/.config").join(f)).unwrap();

        let blur = get("linux.kde.blur-off");
        assert!(matches!(blur.detect(p.io()), gridlock_core::tweak::Detection::NotApplied { .. }));
        blur.apply(p.io(), &p.user_store()).unwrap();
        assert_eq!(rd("kwinrc"), kwinrc.replace("blurEnabled=true", "blurEnabled=false"));
        assert!(matches!(blur.detect(p.io()), gridlock_core::tweak::Detection::Applied));

        // A file that does not exist yet is created with just that setting.
        let splash = get("linux.kde.splash-off");
        splash.apply(p.io(), &p.user_store()).unwrap();
        assert_eq!(rd("ksplashrc"), "[KSplash]\nEngine=none\nTheme=None\n");
        get("linux.kde.baloo-off").apply(p.io(), &p.user_store()).unwrap();
        assert_eq!(rd("baloofilerc"), "[Basic Settings]\nIndexing-Enabled=false\n");

        blur.rollback(p.io(), &p.user_store()).unwrap();
        splash.rollback(p.io(), &p.user_store()).unwrap();
        assert_eq!(rd("kwinrc"), kwinrc);
        assert_eq!(rd("ksplashrc"), "[KSplash]\n", "the keys are gone again");

        // A key the administrator locked is left alone.
        w("home/.config/kdeglobals", "[KDE]\nAnimationDurationFactor[$i]=1\n");
        assert!(get("linux.kde.animations-instant").apply(p.io(), &p.user_store()).is_err());
        assert_eq!(rd("kdeglobals"), "[KDE]\nAnimationDurationFactor[$i]=1\n");
        // Other files in ~/.config are outside the allowlist.
        let other = gridlock_core::Target::UserIni { file: "kwinrc".into(), group: "Plugins".into(), key: "evilEnabled".into() };
        assert!(p.io().check(&other).is_err());
        assert!(p.io().write(&other, Some(&gridlock_core::Value::text("true"))).is_err());
    }

    #[test]
    fn vpn_import_via_handler_reads_stdin() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let key = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
        let conf = format!("[Interface]\nPrivateKey = {key}\n[Peer]\nPublicKey = {key}\nEndpoint = 1.2.3.4:51820\n");
        // Finding 2: text other than the approved one is refused.
        let swapped = conf.replace("1.2.3.4", "6.6.6.6");
        let r = p.run_admin(Request::VpnImport { name: "home".into(), sha256: config_digest(&conf) }, Some(&swapped));
        assert!(!r.ok && r.message.contains("digest"), "{}", r.message);
        assert!(p.vpn_status().configs.is_empty());
        let r = p.run_admin(Request::VpnImport { name: "home".into(), sha256: config_digest(&conf) }, Some(&conf));
        assert!(r.ok, "{}", r.message);
        assert_eq!(p.vpn_status().configs, vec!["home"]);
        assert_eq!(config_digest("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod amd_sim_tests {
    use super::*;

    /// AMD levers end to end through the real Linux IO on a fake sysfs:
    /// selector-file emulation, allowlist, snapshot, rollback.
    #[test]
    fn amd_card_in_simulation() {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, s: &str| {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        let d = "sys/class/drm/card0/device";
        w(&format!("{d}/vendor"), "0x1002\n");
        w(&format!("{d}/device"), "0x73bf\n");
        w(&format!("{d}/uevent"), "DRIVER=amdgpu\n");
        w(&format!("{d}/power_dpm_force_performance_level"), "auto\n");
        w(
            &format!("{d}/pp_power_profile_mode"),
            "NUM        MODE_NAME\n  0 BOOTUP_DEFAULT*:\n  1 3D_FULL_SCREEN :\n  2   POWER_SAVING :\n",
        );
        w(&format!("{d}/hwmon/hwmon2/power1_cap"), "255000000\n");
        w(&format!("{d}/hwmon/hwmon2/power1_cap_max"), "293000000\n");
        let p = Platform::simulated(t.path().to_path_buf());
        let gpus = p.gpus();
        assert_eq!(gpus.len(), 1);
        let ids: Vec<String> =
            p.catalog(&gpus).iter().filter(|x| x.meta().id.starts_with("gpu.amd")).map(|x| x.meta().id.clone()).collect();
        assert_eq!(ids.len(), 3);
        for id in &ids {
            let r = p.run_admin(Request::ApplyTweak { id: id.clone() }, None);
            assert!(r.ok, "{id}: {}", r.message);
        }
        let table = std::fs::read_to_string(t.path().join(format!("{d}/pp_power_profile_mode"))).unwrap();
        assert!(table.contains("3D_FULL_SCREEN*"), "{table}");
        let r = p.run_admin(Request::RollbackAll, None);
        assert!(r.ok, "{}", r.message);
        let table = std::fs::read_to_string(t.path().join(format!("{d}/pp_power_profile_mode"))).unwrap();
        assert!(table.contains("BOOTUP_DEFAULT*"), "{table}");
        assert_eq!(std::fs::read_to_string(t.path().join(format!("{d}/hwmon/hwmon2/power1_cap"))).unwrap().trim(), "255000000");
    }
}
