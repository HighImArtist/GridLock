//! SINGLE SOURCE for GridLock registry writes: the allowlist, the elevation gate,
//! and the typed native write. The security DENY-LIST is deliberately NOT
//! duplicated here — `check()` calls `watchdog::is_protected_reg_write`, the exact
//! function the Tauri `apply_registry` command uses, so the protected-key boundary
//! (VBS/HVCI, Secure Boot, CI, LSA/Credential Guard, Defender, UAC, anti-cheat
//! services, execution-hijack vectors) can never drift between the WebView app and
//! the native (egui) app.
//!
//! Tauri-free: depends only on `windows`, std, and the self-contained `watchdog`
//! module. Shared by both bins — the native bin pulls this + `watchdog` in via
//! `#[path]`. The Tauri `apply_registry` / `read_registry` commands use it too,
//! so there is exactly one allowlist and one write implementation.

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

/// The only registry subtrees GridLock may write (and read via `read_registry`).
/// Matched on a key-segment boundary — see `is_allowed`. Exact deep entries (like
/// the MMCSS SystemProfile key) admit one subtree without opening its siblings:
/// `…\Windows NT\CurrentVersion` also holds Winlogon, AppInit_DLLs and AeDebug.
pub const ALLOWED: &[&str] = &[
    "HKCU:\\",
    "HKLM:\\SYSTEM\\CurrentControlSet",
    "HKLM:\\SOFTWARE\\Policies",
    "HKLM:\\SOFTWARE\\Microsoft\\Windows",
    "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile",
];

/// True when `key` is one of the `ALLOWED` subtrees or lies beneath one. A bare
/// `starts_with` would let `…\Microsoft\Windows` also admit the sibling
/// `…\Microsoft\Windows NT`, so the match must end at a `\` (or the key's end).
pub fn is_allowed(key: &str) -> bool {
    ALLOWED.iter().any(|p| match key.strip_prefix(p) {
        Some(rest) => p.ends_with('\\') || rest.is_empty() || rest.starts_with('\\'),
        None => false,
    })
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

/// Why `check` refused a write. Typed so callers can react to it — the Tauri
/// command turns `NeedsAdmin` into the Restart-as-Administrator flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    NotAllowed,
    Protected,
    NeedsAdmin,
    /// Empty key, a control character in the key, or a NUL in the value name.
    InvalidName,
}

impl Denied {
    pub fn message(self) -> &'static str {
        match self {
            Denied::NotAllowed => "Registry path not in allowlist",
            Denied::Protected => "Blocked: this key controls VBS/HVCI, Secure Boot, code integrity, LSA/Credential Guard, Defender, UAC, an anti-cheat/security service, or an execution-hijack vector — GridLock never modifies these.",
            Denied::NeedsAdmin => "This is a system-wide setting — restart GridLock as administrator to change it.",
            Denied::InvalidName => "Refused: the registry key or value name is empty or contains a NUL or control character.",
        }
    }
}

/// Shape check that runs before any allowlist / deny-list matching. The native
/// API takes NUL-terminated strings, so `EnableLUA\0x` would pass a deny-list
/// match on the full Rust string yet write `EnableLUA`: anything with a NUL is
/// refused outright. Keys also may not be empty or carry other control
/// characters (no real key needs one; they only serve to confuse matching).
pub fn names_are_valid(key: &str, name: &str) -> bool {
    // ASCII only: every key/value GridLock writes is ASCII, and non-ASCII
    // look-alikes (`ı`, `ſ`, Kelvin `K`) are how a name could match a protected
    // value under Windows' case folding while dodging a plain-text comparison.
    !key.is_empty()
        && key.is_ascii()
        && name.is_ascii()
        && !key.chars().any(|c| c.is_ascii_control())
        && !name.contains('\0')
}

/// Name check + allowlist + protected-key deny-list + elevation — the one
/// boundary both UIs enforce. The deny-list is checked regardless of the
/// allowlist, because the broad HKLM subtrees would otherwise reach protected keys.
pub fn check(key: &str, name: &str) -> Result<(), Denied> {
    if !names_are_valid(key, name) {
        return Err(Denied::InvalidName);
    }
    if !is_allowed(key) {
        return Err(Denied::NotAllowed);
    }
    if crate::watchdog::is_protected_reg_write(key, name) {
        return Err(Denied::Protected);
    }
    // HKCU is per-user and always writable; HKLM is system-wide and needs admin.
    if key.starts_with("HKLM") && !is_elevated() {
        return Err(Denied::NeedsAdmin);
    }
    Ok(())
}

/// `check` with a plain-string error, for callers that only display it.
#[allow(dead_code)] // native bin only
pub fn gate(key: &str, name: &str) -> Result<(), String> {
    check(key, name).map_err(|d| d.message().to_string())
}

/// Typed native write: kind=="string" → REG_SZ (UTF-16 + NUL); else REG_DWORD
/// (32-bit, negatives as two's-complement). Does NOT gate — call `check()` first
/// or use `apply`. A key, name or string value with an embedded NUL is refused.
pub fn write_value(key: &str, name: &str, value: &str, kind: &str) -> Result<(), String> {
    let (root, sub_w) = native_key(key)?;
    let name_w = wide_checked(name)?;
    let (ty, bytes): (REG_VALUE_TYPE, Vec<u8>) = if kind == "string" {
        // REG_SZ ends at its first NUL: text with one inside would be stored
        // truncated, not as what was asked for.
        let units = wide_checked(value)?;
        (REG_SZ, units.iter().flat_map(|u| u.to_le_bytes()).collect())
    } else {
        let n = match value.trim().parse::<i64>() {
            Ok(n) if (i32::MIN as i64..=u32::MAX as i64).contains(&n) => n,
            _ => return Err("DWord value must be a 32-bit integer".into()),
        };
        let d = if n < 0 { n as i32 as u32 } else { n as u32 };
        (REG_DWORD, d.to_le_bytes().to_vec())
    };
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

/// Read a value as the tweak UIs compare it: DWORD/QWORD as decimal text,
/// strings as text. Ok(None) = the value (or key) doesn't exist; Err = it
/// couldn't be read. Allowlist-gated like writes; grows its buffer when the
/// value is bigger than the first guess.
pub fn read_value(key: &str, name: &str) -> Result<Option<String>, String> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND};
    use windows::Win32::System::Registry::{RegGetValueW, REG_QWORD, RRF_RT_ANY};
    if !is_allowed(key) {
        return Err(Denied::NotAllowed.message().into());
    }
    let (root, sub_w) = native_key(key)?;
    let name_w = wide_checked(name)?;
    let mut ty = REG_VALUE_TYPE(0);
    let mut buf = vec![0u8; 2048];
    for _ in 0..3 {
        let mut size = buf.len() as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(sub_w.as_ptr()),
                PCWSTR(name_w.as_ptr()),
                RRF_RT_ANY,
                Some(&mut ty),
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut size),
            )
        };
        if status == ERROR_MORE_DATA {
            buf.resize(size as usize + 2, 0);
            continue;
        }
        if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(format!("Registry read failed (error {})", status.0));
        }
        let b = &buf[..size as usize];
        return Ok(Some(match ty {
            REG_DWORD if b.len() >= 4 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]).to_string(),
            REG_QWORD if b.len() >= 8 => u64::from_le_bytes(b[..8].try_into().unwrap()).to_string(),
            // REG_SZ / REG_EXPAND_SZ: UTF-16, size includes the NUL terminator.
            _ => {
                let units: Vec<u16> = b
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&u| u != 0)
                    .collect();
                String::from_utf16_lossy(&units)
            }
        }));
    }
    Err("Registry read failed (value kept changing size)".into())
}

/// Delete a value (gated like a write). Absent already ⇒ success.
#[allow(dead_code)] // native bin only
pub fn delete_value(key: &str, name: &str) -> Result<(), String> {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::RegDeleteKeyValueW;
    check(key, name).map_err(|d| d.message().to_string())?;
    let (root, sub_w) = native_key(key)?;
    let name_w = wide_checked(name)?;
    let st = unsafe { RegDeleteKeyValueW(root, PCWSTR(sub_w.as_ptr()), PCWSTR(name_w.as_ptr())) };
    if st == ERROR_SUCCESS || st == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Registry delete failed (error {})", st.0))
    }
}

/// UTF-16 with the terminating NUL a Win32 `PCWSTR` needs — or an error when
/// `s` already contains a NUL. The API stops reading at the first NUL, so an
/// embedded one would make the native call act on a shorter string than the one
/// every check above it saw. Registry keys, value names and REG_SZ text become
/// native strings only through this.
pub fn wide_checked(s: &str) -> Result<Vec<u16>, String> {
    if s.contains('\0') {
        return Err("Refused: a registry key, value name or text value contains a NUL character.".into());
    }
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
}

/// Root hive + the checked native subkey path of a `HKCU:\…` / `HKLM:\…` key.
pub fn native_key(key: &str) -> Result<(HKEY, Vec<u16>), String> {
    let (root, sub) = if let Some(s) = key.strip_prefix("HKCU:\\") {
        (HKEY_CURRENT_USER, s)
    } else if let Some(s) = key.strip_prefix("HKLM:\\") {
        (HKEY_LOCAL_MACHINE, s)
    } else {
        return Err("Unsupported registry root".into());
    };
    Ok((root, wide_checked(sub)?))
}

/// gate + write_value — the native app's single entry point for a registry tweak.
/// NOTE: does NOT yet capture to the restore manifest (the native app has no
/// Restore-Points wiring — Phase 2b, once `restore` is lib-extracted). Tweaks stay
/// reversible from the UI by writing the OFF value.
#[allow(dead_code)] // native bin only
pub fn apply(key: &str, name: &str, value: &str, kind: &str) -> Result<(), String> {
    gate(key, name)?;
    write_value(key, name, value, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_ascii_names_are_refused() {
        let k = "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System";
        assert_eq!(check(k, "Enab\u{0131}eLUA"), Err(Denied::InvalidName));
        assert_eq!(check("HKCU:\\Software\\Gr\u{0131}dLock", "x"), Err(Denied::InvalidName));
    }

    #[test]
    fn allowlist_matches_on_segment_boundary() {
        assert!(is_allowed("HKCU:\\Software\\Microsoft\\GameBar"));
        assert!(is_allowed("HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers"));
        assert!(is_allowed("HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\GameDVR"));
        assert!(is_allowed("HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System"));
        assert!(is_allowed(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile"));
        assert!(is_allowed(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile\\Tasks\\Games"));
        // Siblings that only share a string prefix are NOT admitted.
        assert!(!is_allowed("HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon"));
        assert!(!is_allowed("HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Windows"));
        assert!(!is_allowed("HKLM:\\SYSTEM\\CurrentControlSetX\\Foo"));
        assert!(!is_allowed("HKLM:\\SOFTWARE\\PoliciesEvil"));
        assert!(!is_allowed("HKLM:\\SOFTWARE\\Classes\\exefile"));
        assert!(!is_allowed("HKU:\\.DEFAULT\\Software"));
    }

    #[test]
    fn check_reports_typed_denials() {
        assert_eq!(check("HKLM:\\SAM\\SAM", "x"), Err(Denied::NotAllowed));
        assert_eq!(
            check("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run", "x"),
            Err(Denied::Protected)
        );
        assert_eq!(check("HKCU:\\Software\\GridLock\\__test__", "x"), Ok(()));
    }

    // An embedded NUL must never get past the gate: the native API stops at it
    // and would act on the protected name the deny-list was matched against.
    #[test]
    fn check_refuses_embedded_nul_and_control_chars() {
        let uac = "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System";
        assert_eq!(check(uac, "EnableLUA\0x"), Err(Denied::InvalidName));
        assert_eq!(check(uac, "\0"), Err(Denied::InvalidName));
        // NUL in the key: `…\Run\0x` would otherwise dodge the Run-segment match.
        assert_eq!(
            check("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\0x", "Updater"),
            Err(Denied::InvalidName)
        );
        assert_eq!(check("HKCU:\\Software\\GridLock\\__test__\0", "x"), Err(Denied::InvalidName));
        assert_eq!(check("", "x"), Err(Denied::InvalidName));
        assert_eq!(check("HKCU:\\Software\\Grid\nLock", "x"), Err(Denied::InvalidName));
        assert_eq!(gate(uac, "EnableLUA\0x"), Err(Denied::InvalidName.message().to_string()));
        // An ordinary empty value name (the key's default value) is still fine.
        assert_eq!(check("HKCU:\\Software\\GridLock\\__test__", ""), Ok(()));
    }

    #[test]
    fn wide_checked_refuses_interior_nul() {
        assert!(wide_checked("EnableLUA\0x").is_err());
        assert!(wide_checked("\0").is_err());
        assert_eq!(wide_checked("Ab").unwrap(), vec![b'A' as u16, b'b' as u16, 0]);
        assert_eq!(wide_checked("").unwrap(), vec![0]);
        assert!(native_key("HKCU:\\Software\\X\0Y").is_err());
        assert!(native_key("HKU:\\X").is_err());
        assert!(native_key("HKCU:\\Software\\X").is_ok());
    }

    // The native paths refuse before any registry call is made, so this test
    // never touches the registry.
    #[test]
    fn native_paths_refuse_nul_before_any_call() {
        let k = "HKCU:\\Software\\GridLock\\__nul_test__";
        assert!(write_value(k, "EnableLUA\0x", "0", "dword").is_err());
        assert!(write_value(&format!("{k}\0x"), "v", "0", "dword").is_err());
        assert!(write_value(k, "v", "a\0b", "string").is_err(), "REG_SZ text with a NUL is refused");
        assert!(read_value(k, "v\0x").is_err());
        assert!(delete_value(k, "v\0x").is_err());
        assert!(apply(k, "v\0x", "1", "dword").is_err());
    }
}
