//! Windows backend: registry / power-scheme / NVML IO, the UAC helper
//! client, WireGuard for Windows, and the locked-down data folder.
//!
//! Only this module calls Win32. The catalog, the registry policy and the
//! posture rules are platform-neutral (`wincat`, `winreg_policy`, `winsim`)
//! and tested on every OS. Everything in here is compile-checked on Linux
//! (`cargo check --target x86_64-pc-windows-gnu`) but has not been run on
//! Windows yet — see STATUS.md.

pub mod actions;
pub mod amd;
pub mod anticheat;
pub mod apps;
pub mod capability;
pub mod compat;
pub mod comsec;
pub mod defense;
pub mod diagnose;
pub mod display;
pub mod drivers;
pub mod helper_client;
pub mod io;
pub mod malwarebytes;
pub mod msimode;
pub mod nvapi;
pub mod policy_guard;
pub mod vpn;

use ::windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, LocalFree};
use ::windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use ::windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use ::windows::Win32::Storage::FileSystem::CreateDirectoryW;
use ::windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
use ::windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use ::windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use ::windows::core::{GUID, PCWSTR};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Load DLLs from System32 only (no app folder, no current directory, no
/// PATH). First thing in `main` of the app and the helper.
pub fn harden_dll_search() {
    // SAFETY: process-wide loader setting with a valid flag.
    let _ = unsafe {
        ::windows::Win32::System::LibraryLoader::SetDefaultDllDirectories(
            ::windows::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
}

/// A plain message window. For the one case where GridLock has no window of
/// its own to say something in: it could not open one.
pub fn notice(title: &str, text: &str) {
    use ::windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    let (t, c) = (wide(text), wide(title));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}

/// The elevated helper's own confirmation for a request that lowers
/// protection or moves traffic (`Request::sensitive`). UAC only shows the
/// program and its command line; this says what will happen. The window
/// belongs to an elevated process, so programs at normal rights can't click
/// it (UIPI). Cancel is the default button.
pub fn confirm(text: &str) -> bool {
    use ::windows::Win32::UI::WindowsAndMessaging::{
        IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };
    let body = format!(
        "{text}\n\nThis question comes from GridLock's administrator helper. Choose OK only if you asked GridLock for this just now."
    );
    let (t, c) = (wide(&body), wide("GridLock: confirm this change"));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let r = unsafe {
        MessageBoxW(
            None,
            PCWSTR(t.as_ptr()),
            PCWSTR(c.as_ptr()),
            MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    r == IDOK
}

/// NUL-terminated UTF-16 for a Win32 call.
pub(crate) fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// True when `p` is a symlink, junction or other reparse point.
pub fn is_reparse_point(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

pub fn windows_dir() -> String {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer outlives the call; the return value is the length written.
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    if n > 0 && n < buf.len() { String::from_utf16_lossy(&buf[..n]) } else { "C:\\Windows".into() }
}

/// `GetSystemDirectoryW` (`C:\Windows\System32`), never `%SystemRoot%`.
pub fn system_dir() -> String {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer outlives the call; the return value is the length written.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n > 0 && n < buf.len() { String::from_utf16_lossy(&buf[..n]) } else { format!("{}\\System32", windows_dir()) }
}

/// The folders a child process may need, from API calls only (see
/// `crate::winenv`). Elevated: temp files go to an admin-only folder.
pub fn win_paths() -> crate::winenv::WinPaths {
    use ::windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramFiles, FOLDERID_RoamingAppData};
    let windows = windows_dir();
    let s = |p: Option<PathBuf>| p.map(|p| p.to_string_lossy().into_owned());
    let local_app_data = s(known_folder(&FOLDERID_LocalAppData));
    let temp = if is_elevated() {
        let t = data_dir().join("helper").join("tmp");
        if t.is_dir() && !is_reparse_point(&t) { t.to_string_lossy().into_owned() } else { format!("{windows}\\Temp") }
    } else {
        local_app_data.as_ref().map(|l| format!("{l}\\Temp")).unwrap_or_else(|| format!("{windows}\\Temp"))
    };
    crate::winenv::WinPaths {
        system32: system_dir(),
        program_data: program_data().to_string_lossy().into_owned(),
        program_files: s(known_folder(&FOLDERID_ProgramFiles)),
        local_app_data,
        roaming_app_data: s(known_folder(&FOLDERID_RoamingAppData)),
        profile: s(known_folder(&FOLDERID_Profile)),
        temp,
        windows,
    }
}

/// A program by absolute path with GridLock's clean environment (nothing
/// inherited), System32 as working folder and no console window.
pub fn clean_command(exe: impl AsRef<OsStr>) -> Command {
    let p = win_paths();
    let mut c = Command::new(exe);
    c.env_clear().envs(crate::winenv::child_env(&p)).current_dir(&p.system32).creation_flags(compat::NO_WINDOW);
    c
}

/// A System32 tool (`net.exe`) by absolute path, with the clean environment.
/// A name that isn't a bare tool name gets a path that can't exist, so the
/// spawn fails instead of searching anywhere.
pub fn sys_command(name: &str) -> Command {
    let exe = win_paths().sys_tool(name).unwrap_or_else(|| format!("{}\\gridlock-refused-tool-name", system_dir()));
    clean_command(exe)
}

/// Replace this process's environment with the clean one. First thing in
/// the elevated helper's and the service's `main` (before any other thread
/// exists), so nothing from the user's environment reaches GridLock's
/// privileged code or a child it starts, even one that forgets
/// [`clean_command`].
///
/// # Safety
/// No other thread may exist yet (it changes the process environment).
pub unsafe fn sanitize_process_env() {
    let p = win_paths();
    let keys: Vec<std::ffi::OsString> =
        std::env::vars_os().map(|(k, _)| k).filter(|k| !k.is_empty() && !k.to_string_lossy().contains(['=', '\0'])).collect();
    // SAFETY: the caller guarantees no other thread exists yet.
    unsafe {
        for k in keys {
            std::env::remove_var(k);
        }
        for (k, v) in crate::winenv::child_env(&p) {
            std::env::set_var(k, v);
        }
    }
}

/// `<system drive>:\ProgramData`, from the Windows directory — NOT from
/// `%ProgramData%`, which a standard user can redirect for their own
/// processes, and the elevated helper trusts what it finds here.
pub fn program_data() -> PathBuf {
    let win = windows_dir();
    let drive = match win.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => format!("{}:", *d as char),
        _ => "C:".into(),
    };
    PathBuf::from(format!("{drive}\\ProgramData"))
}

/// `C:\ProgramData\GridLock`: admin snapshot store, helper responses, VPN configs.
pub fn data_dir() -> PathBuf {
    program_data().join("GridLock")
}

/// A known folder (Program Files, LocalAppData) from the shell, not the environment.
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the returned PWSTR is owned by us and freed with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        ::windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Whether this process runs elevated (UAC "full" token or a service).
pub fn is_elevated() -> bool {
    // SAFETY: standard token query on our own process; the handle is closed.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut el = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut el as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && el.TokenIsElevated != 0
    }
}

/// SYSTEM + Administrators full control, standard users read (snapshot
/// store and helper answers are shown by the unprivileged UI). Protected:
/// nothing inherited from ProgramData's permissive default.
pub const SDDL_DATA: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)";
/// SYSTEM + Administrators only for files (WireGuard private keys); users may
/// list the folder so the UI can show tunnel names (not inherited by files).
pub const SDDL_VPN: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x100081;;;BU)";

/// SYSTEM + Administrators only (the elevated children's temp folder).
pub const SDDL_PRIVATE: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

struct LocalSd(PSECURITY_DESCRIPTOR);
impl Drop for LocalSd {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW / GetNamedSecurityInfoW.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn sd_from_sddl(sddl: &str) -> Result<LocalSd, String> {
    let w = wide(sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `w` is NUL-terminated and outlives the call; `sd` is freed by LocalSd.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), SDDL_REVISION_1, &mut sd, None) }
        .map_err(|e| format!("bad security descriptor: {e}"))?;
    Ok(LocalSd(sd))
}

/// Owner of an existing file or folder is SYSTEM or the Administrators group.
fn owner_trusted(path: &Path) -> bool {
    let w = wide(path);
    let mut owner = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: out-pointers are valid; `sd` (which owns `owner`) is freed by LocalSd.
    let err = unsafe {
        GetNamedSecurityInfoW(PCWSTR(w.as_ptr()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut owner), None, None, None, &mut sd)
    };
    if err.is_err() {
        return false;
    }
    let _guard = LocalSd(sd);
    // SAFETY: `owner` points into `sd`, alive until `_guard` drops.
    unsafe { IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool() || IsWellKnownSid(owner, WinLocalSystemSid).as_bool() }
}

/// Create `path` with `sddl`, or — if it exists — make sure it can be trusted
/// (no reparse point, owned by SYSTEM/Administrators) and reset its DACL.
/// Elevated only. Fails closed: a folder squatted by a standard user is
/// refused, never adopted.
pub fn ensure_secure_dir(path: &Path, sddl: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && parent != program_data()
        && !parent.exists()
    {
        return Err(format!("{} does not exist", parent.display()));
    }
    let sd = sd_from_sddl(sddl)?;
    let w = wide(path);
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: `w` and `sa` (and the descriptor it points to) outlive the call.
    match unsafe { CreateDirectoryW(PCWSTR(w.as_ptr()), Some(&sa)) } {
        Ok(()) => return Ok(()),
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
        Err(e) => return Err(format!("can't create {}: {e}", path.display())),
    }
    if is_reparse_point(path) || !path.is_dir() {
        return Err(format!("{} is a link or not a folder; refusing to use it", path.display()));
    }
    if !owner_trusted(path) {
        return Err(format!(
            "{} was created by another account, so GridLock can't trust it. An administrator should delete it; GridLock recreates it locked down.",
            path.display()
        ));
    }
    let mut present = false.into();
    let mut defaulted = false.into();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `dacl` points into `sd`, which outlives both calls.
    unsafe {
        GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted).map_err(|e| e.to_string())?;
        SetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl as *const ACL),
            None,
        )
        .ok()
        .map_err(|e| format!("can't lock down {}: {e}", path.display()))
    }
}

/// The helper's first step: GridLock's ProgramData folders exist and are
/// locked down before any state file in them is read or written.
pub fn ensure_data_dirs() -> Result<(), String> {
    let d = data_dir();
    ensure_secure_dir(&d, SDDL_DATA)?;
    ensure_secure_dir(&d.join("helper"), SDDL_DATA)?;
    ensure_secure_dir(&d.join("helper").join("tmp"), SDDL_PRIVATE)?;
    ensure_secure_dir(&d.join("watchdog"), SDDL_DATA)?;
    ensure_secure_dir(&d.join("vpn"), SDDL_VPN)
}

/// Some(true) = the system reports a battery (laptop/tablet), Some(false) =
/// no system battery, None = Windows couldn't tell.
pub fn has_battery() -> Option<bool> {
    use ::windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: `s` is a valid out-structure.
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    battery_from_flag(s.BatteryFlag)
}

/// SYSTEM_POWER_STATUS.BatteryFlag: 128 = no system battery, 255 = unknown.
pub fn battery_from_flag(flag: u8) -> Option<bool> {
    match flag {
        128 => Some(false),
        255 => None,
        _ => Some(true),
    }
}

pub const WATCHDOG_SERVICE: &str = "GridLockSvc";

/// This boot's identity for the watchdog: the kernel's boot counter
/// (`PrefetchParameters\BootId`, +1 every boot); without it, the boot time
/// (now − uptime) to the minute.
pub fn boot_id() -> String {
    let key = "HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\\PrefetchParameters";
    if let Ok(Some(gridlock_core::Value::U32(n))) = io::reg_read(key, "BootId") {
        return format!("bootid:{n}");
    }
    // SAFETY: no arguments; returns milliseconds since boot.
    let up = unsafe { ::windows::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("boottime:{}", now.saturating_sub(up) / 60)
}

/// The registered `ImagePath` of the boot-watchdog service, if any.
pub fn watchdog_image_path() -> Option<String> {
    match io::reg_read(&format!("HKLM\\SYSTEM\\CurrentControlSet\\Services\\{WATCHDOG_SERVICE}"), "ImagePath") {
        Ok(Some(gridlock_core::Value::Text(s))) => Some(s),
        Ok(Some(gridlock_core::Value::Raw { bytes, .. })) => Some(crate::winenv::utf16_text(&bytes)),
        _ => None,
    }
}

/// The `ImagePath` a genuine install registers (FOLDERID_ProgramFiles, not
/// `%ProgramFiles%`).
pub fn expected_watchdog_image_path() -> Option<String> {
    known_folder(&::windows::Win32::UI::Shell::FOLDERID_ProgramFiles).map(|pf| crate::winenv::svc_image_path(&pf.to_string_lossy()))
}

/// The boot-watchdog service is registered with the SCM, for this install.
/// A service of that name pointing anywhere else is not trusted.
pub fn watchdog_service_installed() -> bool {
    match (watchdog_image_path(), expected_watchdog_image_path()) {
        (Some(actual), Some(want)) => crate::winenv::same_image_path(&actual, &want),
        _ => false,
    }
}

/// Register the boot-watchdog service (elevated helper only). Only when
/// GridLock runs from Program Files: registering a LocalSystem service whose
/// binary a standard user can overwrite would hand them SYSTEM at the next
/// boot (writable-service-binary EoP). Dev builds simply have no watchdog.
pub fn ensure_watchdog_service() -> bool {
    if watchdog_service_installed() {
        return true;
    }
    if watchdog_image_path().is_some() {
        // Registered, but for another binary: never adopt or overwrite it.
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let Some(pf) = known_folder(&::windows::Win32::UI::Shell::FOLDERID_ProgramFiles) else { return false };
    if !exe.starts_with(&pf) || is_reparse_point(&exe) {
        return false;
    }
    let Some(svc) = exe.parent().map(|d| d.join("gridlock-svc.exe")).filter(|p| p.is_file() && !is_reparse_point(p)) else {
        return false;
    };
    clean_command(&svc).arg("install").status().map(|s| s.success()).unwrap_or(false)
}
