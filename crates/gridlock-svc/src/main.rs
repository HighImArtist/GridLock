//! gridlock-svc — the Windows boot-watchdog service (legacy `gridlock-svc.rs`).
//!
//! A minimal LocalSystem, session-0 service. At every boot it asks the
//! watchdog brain (`gridlock_core::watchdog`) what to do with a pending
//! reboot-to-revert change (MSI mode is the lever that arms it):
//!
//! * not armed → exit at once;
//! * armed, the desktop is reached → the change is good → disarm (commit);
//! * armed, `threshold` boots without a desktop → replay the undo writes
//!   (through the same allowlisted Windows IO the helper uses) → disarm.
//!
//! It runs at boot as LocalSystem, exactly when a machine a bad lever broke
//! can't start the app, so it's the only part that can self-heal one. Before
//! reading the marker it (re)creates GridLock's ProgramData folders locked to
//! SYSTEM + Administrators; if that fails it does nothing (a marker a standard
//! user could write must never be replayed as SYSTEM).
//!
//! Subcommands (elevated): `install`, `uninstall`, `tick` (one evaluation in
//! the console, for debugging), `status`; the SCM starts it with `run`. The
//! app registers it only from Program Files (`ensure_watchdog_service`).
//! Linux needs no service: every Linux admin change is runtime state.

#[cfg(not(windows))]
fn main() {
    eprintln!("gridlock-svc is the Windows boot-watchdog service; Linux needs none (admin changes there reset on reboot).");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    win::main();
}

#[cfg(windows)]
mod win {
    use gridlock_core::watchdog::TickOutcome;
    use gridlock_platform::Platform;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSUserName};
    use windows::Win32::System::Services::{
        CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, RegisterServiceCtrlHandlerExW,
        SC_MANAGER_ALL_ACCESS, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
        SERVICE_ERROR_NORMAL, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE,
        SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
        StartServiceCtrlDispatcherW,
    };
    use windows::core::{PCWSTR, PWSTR};

    const SERVICE_NAME: &str = gridlock_platform::windows::WATCHDOG_SERVICE;
    const DISPLAY_NAME: &str = "GridLock Boot Watchdog";
    /// Desktop watch: every 3 s for up to ~5 min, then leave the marker armed
    /// for the next boot to judge.
    const WATCH_INTERVAL: Duration = Duration::from_secs(3);
    const MAX_WATCH_ITERS: u32 = 100;

    /// Set by the SCM control handler; the watch loop stops promptly.
    static STOP: AtomicBool = AtomicBool::new(false);

    pub fn main() {
        gridlock_platform::windows::harden_dll_search();
        // SAFETY: first statements of main; no other thread exists yet.
        unsafe { gridlock_platform::windows::sanitize_process_env() };
        match std::env::args().nth(1).as_deref() {
            Some("install") => std::process::exit(i32::from(!install())),
            Some("uninstall") => std::process::exit(i32::from(!uninstall())),
            Some("tick") => {
                let p = Platform::real();
                println!("{:?}", p.watchdog().on_boot(&gridlock_platform::windows::boot_id(), p.io()));
            }
            Some("status") => match Platform::real().watchdog().status() {
                Ok(s) => println!("{}", serde_json_text(&s)),
                Err(e) => println!("error: {e}"),
            },
            // "run" (the registered ImagePath) or launched directly by the SCM.
            _ => run_as_service(),
        }
    }

    fn serde_json_text(s: &Option<gridlock_core::watchdog::PendingRevert>) -> String {
        match s {
            None => "not armed".into(),
            Some(p) => format!("armed: {} (failed boots {}/{}, {} undo write(s))", p.label, p.failed_boots, p.threshold, p.undo.len()),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Append a line to ProgramData\GridLock\watchdog.log (the only diagnostic
    /// surface of a session-0 boot service). Best-effort.
    fn log_line(msg: &str) {
        use std::io::Write;
        let f = gridlock_platform::windows::data_dir().join("watchdog.log");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = writeln!(f, "[{t}] {msg}");
        }
    }

    fn install() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        // A LocalSystem service whose binary a standard user can replace
        // would hand them SYSTEM at the next boot: only a copy in
        // Program Files\GridLock (FOLDERID_ProgramFiles) is registered.
        let pf = gridlock_platform::windows::known_folder(&windows::Win32::UI::Shell::FOLDERID_ProgramFiles);
        let in_place =
            pf.as_ref().is_some_and(|pf| gridlock_platform::winenv::in_install_dir(&exe.to_string_lossy(), &pf.to_string_lossy()));
        let linked = |p: &std::path::Path| gridlock_platform::windows::is_reparse_point(p);
        if !in_place || linked(&exe) || exe.parent().is_some_and(linked) {
            eprintln!(
                "gridlock-svc install: only a copy in Program Files\\GridLock can be registered (this one runs from {})",
                exe.display()
            );
            return false;
        }
        if let Some(actual) = gridlock_platform::windows::watchdog_image_path() {
            let want = gridlock_platform::windows::expected_watchdog_image_path().unwrap_or_default();
            if !gridlock_platform::winenv::same_image_path(&actual, &want) {
                eprintln!("gridlock-svc install: a {SERVICE_NAME} service already exists for another program ({actual}); not touching it");
                return false;
            }
        }
        // ImagePath = "<exe>" run → main() hands a `run` launch to the SCM.
        let image = wide(&format!("\"{}\" run", exe.display()));
        let (name, disp) = (wide(SERVICE_NAME), wide(DISPLAY_NAME));
        // SAFETY: every pointer is a live, NUL-terminated buffer owned here;
        // handles are closed on every path.
        unsafe {
            let scm = match OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("OpenSCManager (needs admin): {e}");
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
                PCWSTR::null(), // no account ⇒ LocalSystem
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
        // SAFETY: as in install().
        unsafe {
            let scm = match OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("OpenSCManager (needs admin): {e}");
                    return false;
                }
            };
            let Ok(svc) = OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) else {
                // Not installed ⇒ already in the wanted state.
                let _ = CloseServiceHandle(scm);
                return true;
            };
            let mut st = SERVICE_STATUS::default();
            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
            let ok = DeleteService(svc).is_ok();
            let _ = CloseServiceHandle(svc);
            let _ = CloseServiceHandle(scm);
            ok
        }
    }

    fn run_as_service() {
        let mut name = wide(SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
            SERVICE_TABLE_ENTRYW::default(),
        ];
        // Blocks until the service stops; fails fast when not started by the
        // SCM (someone double-clicked the exe).
        // SAFETY: `table` and `name` outlive the dispatcher call.
        if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.is_err() {
            eprintln!("gridlock-svc is a Windows service. Use: install | uninstall | tick | status");
        }
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
        let name = wide(SERVICE_NAME);
        // SAFETY: `name` is NUL-terminated; the handler is a static fn.
        let Ok(handle) = (unsafe { RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(handler), None) }) else { return };
        set_status(handle, SERVICE_START_PENDING, 0, 1, 3000);
        set_status(handle, SERVICE_RUNNING, SERVICE_ACCEPT_STOP, 0, 0);
        do_work();
        set_status(handle, SERVICE_STOPPED, 0, 0, 0);
    }

    /// SCM control callback (its own thread): STOP/SHUTDOWN end the watch loop.
    unsafe extern "system" fn handler(control: u32, _event: u32, _data: *mut c_void, _ctx: *mut c_void) -> u32 {
        if control == SERVICE_CONTROL_STOP || control == SERVICE_CONTROL_SHUTDOWN {
            STOP.store(true, Ordering::SeqCst);
        }
        0
    }

    fn set_status(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, accept: u32, checkpoint: u32, wait_hint: u32) {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: accept,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: checkpoint,
            dwWaitHint: wait_hint,
        };
        // SAFETY: a valid handle from RegisterServiceCtrlHandlerExW.
        unsafe {
            let _ = SetServiceStatus(handle, &status);
        }
    }

    fn do_work() {
        // Fail closed: only a SYSTEM/Administrators-only folder is trusted.
        if let Err(e) = gridlock_platform::windows::ensure_data_dirs() {
            log_line(&format!("data folder not trusted, doing nothing: {e}"));
            return;
        }
        let p = Platform::real();
        let wd = p.watchdog();
        match wd.on_boot(&gridlock_platform::windows::boot_id(), p.io()) {
            TickOutcome::NotArmed | TickOutcome::Committed => log_line("not armed — idle"),
            TickOutcome::SameBoot => log_line("already evaluated this boot"),
            TickOutcome::RolledBack { failed } if failed.is_empty() => {
                log_line("AUTO-ROLLBACK: the undo writes were replayed and verified")
            }
            TickOutcome::RolledBack { failed } => {
                log_line(&format!("rollback had {} problem(s); marker left for a person", failed.len()));
                for e in &failed {
                    log_line(&format!("  {e}"));
                }
            }
            TickOutcome::Counting { failed_boots, threshold } => {
                log_line(&format!("armed (failed boots {failed_boots}/{threshold}) — watching for a desktop"));
                for _ in 0..MAX_WATCH_ITERS {
                    if STOP.load(Ordering::SeqCst) {
                        log_line("stop requested while watching — leaving armed");
                        return;
                    }
                    if desktop_reached() {
                        match wd.on_desktop() {
                            TickOutcome::Committed => log_line("desktop reached — change committed (disarmed)"),
                            other => log_line(&format!("desktop reached — {other:?}")),
                        }
                        return;
                    }
                    std::thread::sleep(WATCH_INTERVAL);
                }
                log_line("no desktop within the watch window — leaving armed for the next boot");
            }
        }
    }

    /// True once a user is signed in on the physical console. The logon screen
    /// has a console session with an EMPTY user name, so it stays false there.
    fn desktop_reached() -> bool {
        // SAFETY: WTS calls with out-pointers we own; the buffer is freed.
        unsafe {
            let sid = WTSGetActiveConsoleSessionId();
            if sid == 0xFFFF_FFFF {
                return false;
            }
            let mut buf = PWSTR::null();
            let mut bytes = 0u32;
            if WTSQuerySessionInformationW(Some(HANDLE::default()), sid, WTSUserName, &mut buf, &mut bytes).is_err() {
                return false;
            }
            let reached = !buf.is_null() && *buf.as_ptr() != 0;
            if !buf.is_null() {
                WTSFreeMemory(buf.as_ptr() as *mut c_void);
            }
            reached
        }
    }
}
