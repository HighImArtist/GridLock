// ════════════════════════════════════════════════════════════
// gridlock-svc — BOOT WATCHDOG SERVICE (P1c)
// ════════════════════════════════════════════════════════════
// A minimal LocalSystem, session-0 Windows service. At every boot it asks the
// watchdog brain (shared verbatim with the app via `#[path]`) what to do with a
// pending reboot-to-revert change:
//   • not armed              → exit immediately.
//   • armed, desktop reached → the change is good → DISARM (commit).
//   • armed, N boots without a desktop → replay the undo ops → auto-rollback.
// Because it runs as LocalSystem at boot — exactly when a bricked machine can't
// launch the GUI app — it is the only component that can self-heal a bad lever.
//
// SUBCOMMANDS (run elevated):
//   gridlock-svc install    register the auto-start service (idempotent)
//   gridlock-svc uninstall  stop + remove it
//   gridlock-svc tick       run one watchdog evaluation in the console (debug)
//   gridlock-svc status     print the pending-revert marker (debug)
//   gridlock-svc run        (used by the SCM ImagePath) start the dispatcher
//
// Build:  cargo build --release --features svc --bin gridlock-svc
#![cfg(target_os = "windows")]

// The watchdog brain, shared with the app. It is self-contained (no `crate::`
// refs, no tauri), so including the same source here pulls in zero GUI code.
#[path = "watchdog.rs"]
mod watchdog;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSUserName,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW,
    OpenServiceW, RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    ENUM_SERVICE_TYPE, SC_MANAGER_ALL_ACCESS, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS,
    SERVICE_AUTO_START, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS,
};

const SERVICE_NAME: &str = "GridLockSvc";
const DISPLAY_NAME: &str = "GridLock Boot Watchdog";

// Desktop-watch window: poll every WATCH_INTERVAL_SECS, give up after MAX_WATCH
// iterations (~5 min) and leave the marker armed for the next boot to re-judge.
const WATCH_INTERVAL_SECS: u64 = 3;
const MAX_WATCH_ITERS: u32 = 100;

// Set by the SCM control handler; the work loop polls it to stop promptly.
static STOP: AtomicBool = AtomicBool::new(false);

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("install") => std::process::exit(i32::from(!install())),
        Some("uninstall") => std::process::exit(i32::from(!uninstall())),
        Some("tick") => println!("{:?}", watchdog::boot_tick()),
        Some("status") => println!("{}", watchdog::status_json()),
        // "run" (the registered ImagePath) or launched directly by the SCM.
        _ => run_as_service(),
    }
}

// ── Utilities ────────────────────────────────────────────────
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Append a timestamped line to ProgramData\GridLock\watchdog.log. Best-effort —
/// this is the only diagnostic surface for a session-0 boot service.
fn log_line(msg: &str) {
    use std::io::Write;
    let base = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".to_string());
    let dir = std::path::PathBuf::from(base).join("GridLock");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("watchdog.log")) {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{t}] {msg}");
    }
}

// ── Service install / uninstall ──────────────────────────────
fn install() -> bool {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("current_exe: {e}");
            return false;
        }
    };
    // ImagePath = "<exe>" run  → our main() routes a bare/`run` launch to the SCM.
    let image = wide(&format!("\"{}\" run", exe.display()));
    let name = wide(SERVICE_NAME);
    let disp = wide(DISPLAY_NAME);
    unsafe {
        let scm = match OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("OpenSCManager (need admin): {e}");
                return false;
            }
        };
        // Idempotent: already registered ⇒ success.
        if let Ok(existing) = OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_QUERY_STATUS) {
            let _ = CloseServiceHandle(existing);
            let _ = CloseServiceHandle(scm);
            return true;
        }
        let created = CreateServiceW(
            scm,
            PCWSTR(name.as_ptr()),
            PCWSTR(disp.as_ptr()),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(image.as_ptr()),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(), // lpServiceStartName = null ⇒ LocalSystem
            PCWSTR::null(),
        );
        let ok = match created {
            Ok(svc) => {
                let _ = CloseServiceHandle(svc);
                true
            }
            Err(e) => {
                eprintln!("CreateService: {e}");
                false
            }
        };
        let _ = CloseServiceHandle(scm);
        ok
    }
}

fn uninstall() -> bool {
    let name = wide(SERVICE_NAME);
    unsafe {
        let scm = match OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("OpenSCManager (need admin): {e}");
                return false;
            }
        };
        let svc = match OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(h) => h,
            Err(_) => {
                // Not installed ⇒ already in the desired state.
                let _ = CloseServiceHandle(scm);
                return true;
            }
        };
        let mut st = SERVICE_STATUS::default();
        let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st); // best-effort
        let ok = DeleteService(svc).is_ok();
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        ok
    }
}

// ── SCM dispatcher ───────────────────────────────────────────
fn run_as_service() {
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(), // null terminator
    ];
    // Blocks until the service stops. Fails fast if we weren't launched by the SCM
    // (e.g. someone double-clicked the exe) — print usage instead of hanging.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.is_err() {
        eprintln!("gridlock-svc is a Windows service. Use: install | uninstall | tick | status");
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    // SECURITY (S6): lock the data dir to SYSTEM+Admins before we read and replay
    // the pending-revert marker it holds (we run as LocalSystem at boot, so a
    // standard-user-writable marker here would be a direct path to SYSTEM).
    watchdog::harden_data_dir();
    let name = wide(SERVICE_NAME);
    let handle = match RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(handler), None) {
        Ok(h) => h,
        Err(_) => return,
    };
    set_status(handle, SERVICE_START_PENDING, 0, 1, 3000);
    set_status(handle, SERVICE_RUNNING, SERVICE_ACCEPT_STOP, 0, 0);
    log_line("service started");

    do_work();

    set_status(handle, SERVICE_STOPPED, 0, 0, 0);
}

// SCM control callback (own thread). We only need STOP/SHUTDOWN to break the
// desktop-watch loop; ServiceMain reports SERVICE_STOPPED once `do_work` returns.
unsafe extern "system" fn handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    if control == SERVICE_CONTROL_STOP || control == SERVICE_CONTROL_SHUTDOWN {
        STOP.store(true, Ordering::SeqCst);
    }
    0 // NO_ERROR
}

fn set_status(
    handle: SERVICE_STATUS_HANDLE,
    state: SERVICE_STATUS_CURRENT_STATE,
    accept: u32,
    checkpoint: u32,
    wait_hint: u32,
) {
    let status = SERVICE_STATUS {
        dwServiceType: ENUM_SERVICE_TYPE(SERVICE_WIN32_OWN_PROCESS.0),
        dwCurrentState: state,
        dwControlsAccepted: accept,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: checkpoint,
        dwWaitHint: wait_hint,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &status);
    }
}

// ── The watchdog duty ────────────────────────────────────────
fn do_work() {
    match watchdog::boot_tick() {
        watchdog::Tick::Idle => log_line("not armed — idle"),
        watchdog::Tick::RolledBack { count, reverted, errors } => {
            log_line(&format!(
                "AUTO-ROLLBACK after {count} desktop-less boot(s): {reverted} op(s) reverted, {} error(s)",
                errors.len()
            ));
            for e in &errors {
                log_line(&format!("  rollback error: {e}"));
            }
        }
        watchdog::Tick::Watching { count, threshold } => {
            log_line(&format!("armed (failed boot {count}/{threshold}) — watching for desktop"));
            for _ in 0..MAX_WATCH_ITERS {
                if STOP.load(Ordering::SeqCst) {
                    log_line("stop requested while watching — leaving armed");
                    return;
                }
                if desktop_reached() {
                    match watchdog::confirm_healthy() {
                        watchdog::Confirm::Committed => {
                            log_line("desktop reached — change committed (disarmed)")
                        }
                        other => log_line(&format!("desktop reached — confirm: {other:?}")),
                    }
                    return;
                }
                std::thread::sleep(Duration::from_secs(WATCH_INTERVAL_SECS));
            }
            log_line("desktop not reached within watch window — leaving armed for next boot");
        }
    }
}

/// True once a user is logged into the physical console — i.e. the desktop was
/// reached. The logon screen has an active console session but an EMPTY user
/// name, so this stays false until an actual sign-in.
fn desktop_reached() -> bool {
    unsafe {
        let sid = WTSGetActiveConsoleSessionId();
        if sid == 0xFFFF_FFFF {
            return false; // no session attached to the console
        }
        let mut buf = PWSTR::null();
        let mut bytes = 0u32;
        if WTSQuerySessionInformationW(Some(HANDLE::default()), sid, WTSUserName, &mut buf, &mut bytes)
            .is_err()
        {
            return false;
        }
        let reached = !buf.is_null() && *buf.as_ptr() != 0;
        if !buf.is_null() {
            WTSFreeMemory(buf.as_ptr() as *mut c_void);
        }
        reached
    }
}
