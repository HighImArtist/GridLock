//! SINGLE SOURCE for GridLock registry writes: the allowlist, the elevation gate,
//! and the typed native write. The security DENY-LIST is deliberately NOT
//! duplicated here — `gate()` calls `watchdog::is_protected_reg_write`, the exact
//! function the Tauri `apply_registry` command uses, so the protected-key boundary
//! (VBS/HVCI, Secure Boot, CI, LSA/Credential Guard, Defender, UAC, anti-cheat
//! services, execution-hijack vectors) can never drift between the WebView app and
//! the native (egui) app.
//!
//! Tauri-free: depends only on `windows`, std, and the self-contained `watchdog`
//! module. Shared by both bins — the native bin pulls this + `watchdog` in via
//! `#[path]`. TODO(migration): once `main.rs` settles, have `apply_registry`
//! delegate its write to `write_value` too, retiring its inline copy.

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

/// The only registry roots GridLock may write. Mirrors `apply_registry`.
pub const ALLOWED: &[&str] = &[
    "HKCU:\\",
    "HKLM:\\SYSTEM\\CurrentControlSet",
    "HKLM:\\SOFTWARE\\Policies",
    "HKLM:\\SOFTWARE\\Microsoft\\Windows",
];

pub fn is_allowed(key: &str) -> bool {
    ALLOWED.iter().any(|p| key.starts_with(p))
}

#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        let _ = CloseHandle(token);
        ok.is_ok() && elevation.TokenIsElevated != 0
    }
}
#[cfg(not(windows))]
pub fn is_elevated() -> bool { true }

/// Allowlist + protected-key deny-list + elevation — same checks and messages as
/// the Tauri command, so both UIs enforce one identical boundary.
pub fn gate(key: &str, name: &str) -> Result<(), String> {
    if !is_allowed(key) {
        return Err("Registry path not in allowlist".into());
    }
    if crate::watchdog::is_protected_reg_write(key, name) {
        return Err("Blocked: this key controls VBS/HVCI, Secure Boot, code integrity, LSA/Credential Guard, Defender, UAC, an anti-cheat/security service, or an execution-hijack vector — GridLock never modifies these.".into());
    }
    if key.starts_with("HKLM") && !is_elevated() {
        return Err("This is a system-wide setting — run GridLock as administrator to change it.".into());
    }
    Ok(())
}

/// Typed native write: kind=="string" → REG_SZ (UTF-16 + NUL); else REG_DWORD
/// (32-bit, negatives as two's-complement). Does NOT gate — call `gate()` first or
/// use `apply`. Byte-for-byte the same write `apply_registry` performs.
pub fn write_value(key: &str, name: &str, value: &str, kind: &str) -> Result<(), String> {
    let (root, sub) = if let Some(s) = key.strip_prefix("HKCU:\\") {
        (HKEY_CURRENT_USER, s)
    } else if let Some(s) = key.strip_prefix("HKLM:\\") {
        (HKEY_LOCAL_MACHINE, s)
    } else {
        return Err("Unsupported registry root".into());
    };
    let (ty, bytes): (REG_VALUE_TYPE, Vec<u8>) = if kind == "string" {
        let units: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        (REG_SZ, units.iter().flat_map(|u| u.to_le_bytes()).collect())
    } else {
        let n = match value.trim().parse::<i64>() {
            Ok(n) if (i32::MIN as i64..=u32::MAX as i64).contains(&n) => n,
            _ => return Err("DWord value must be a 32-bit integer".into()),
        };
        let d = if n < 0 { n as i32 as u32 } else { n as u32 };
        (REG_DWORD, d.to_le_bytes().to_vec())
    };
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let sub_w = wide(sub);
    let name_w = wide(name);
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegCreateKeyExW(
            root, PCWSTR(sub_w.as_ptr()), None, PCWSTR::null(),
            REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut hkey, None,
        );
        if status != ERROR_SUCCESS {
            return Err(format!("Could not open registry key (error {})", status.0));
        }
        let set = RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, ty, Some(&bytes));
        let _ = RegCloseKey(hkey);
        if set != ERROR_SUCCESS {
            return Err(format!("Registry write failed (error {})", set.0));
        }
    }
    Ok(())
}

/// gate + write_value — the native app's single entry point for a registry tweak.
/// NOTE: does NOT yet capture to the restore manifest (the native app has no
/// Restore-Points wiring — Phase 2b, once `restore` is lib-extracted). Tweaks stay
/// reversible from the UI by writing the OFF value.
pub fn apply(key: &str, name: &str, value: &str, kind: &str) -> Result<(), String> {
    gate(key, name)?;
    write_value(key, name, value, kind)
}
