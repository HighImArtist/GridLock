//! SINGLE SOURCE for power-plan switching: the well-known scheme GUIDs and the
//! pure `powrprof.dll` scheme/value-index FFI. Like `regcore`, this is
//! **tauri-free** — it depends only on `windows` + std, so BOTH bins share it
//! (the native egui bin pulls it in via `#[path]`). `power.rs` re-exports these
//! primitives (`pub use crate::powercore::*`) and layers restore-manifest capture
//! on top for the Tauri command; the native backend calls `apply_profile`
//! directly (no restore wiring yet — Phase 2b). No fork: one set of GUIDs, one
//! set of FFI calls, identical between the WebView app and the native app.

// ── Well-known scheme GUIDs (canonical string form) ──────────────────
pub(crate) const SCHEME_HIGH_PERF: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
pub(crate) const SCHEME_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub(crate) const SCHEME_ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

// ── GUID helpers ──────────────────────────────────────────────────────
#[cfg(target_os = "windows")]
pub(crate) fn parse_guid(s: &str) -> Option<windows::core::GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(windows::core::GUID::from_u128)
}

#[cfg(target_os = "windows")]
fn guid_to_string(g: &windows::core::GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3,
        g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5], g.data4[6], g.data4[7]
    )
}

// ── Active scheme ─────────────────────────────────────────────────────
#[cfg(target_os = "windows")]
fn active_guid() -> Option<windows::core::GUID> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::System::Power::PowerGetActiveScheme;
    unsafe {
        let mut p: *mut windows::core::GUID = std::ptr::null_mut();
        let rc = PowerGetActiveScheme(None, &mut p);
        if rc.0 != 0 || p.is_null() {
            return None;
        }
        let g = *p;
        let _ = LocalFree(Some(HLOCAL(p as *mut core::ffi::c_void)));
        Some(g)
    }
}

#[cfg(target_os = "windows")]
pub fn get_active_scheme() -> Option<String> {
    active_guid().map(|g| guid_to_string(&g))
}

#[cfg(target_os = "windows")]
pub fn set_active_scheme(guid: &str) -> Result<(), String> {
    use windows::Win32::System::Power::PowerSetActiveScheme;
    let g = parse_guid(guid).ok_or("invalid scheme GUID")?;
    unsafe {
        let rc = PowerSetActiveScheme(None, Some(&g));
        if rc.0 != 0 {
            return Err(format!("PowerSetActiveScheme failed (code {})", rc.0));
        }
    }
    Ok(())
}

/// GridLock's own copy of the hidden Ultimate Performance template. A fixed
/// GUID means "ultra" reuses one plan instead of adding a new duplicate to the
/// power options list on every click.
pub(crate) const SCHEME_GRIDLOCK_ULTIMATE: &str = "6f6b1f96-3a54-4c2e-9b8d-a0c1d2e3f5a1";

/// Duplicate `src` into the scheme GUID `dst` (PowerDuplicateScheme uses a
/// caller-supplied destination GUID when the pointer is non-null).
#[cfg(target_os = "windows")]
fn duplicate_scheme_as(src: &str, dst: &str) -> Result<(), String> {
    use windows::Win32::System::Power::PowerDuplicateScheme;
    let s = parse_guid(src).ok_or("invalid scheme GUID")?;
    let mut d = parse_guid(dst).ok_or("invalid scheme GUID")?;
    unsafe {
        let mut dp: *mut windows::core::GUID = &mut d;
        let rc = PowerDuplicateScheme(None, &s, &mut dp);
        if rc.0 != 0 {
            return Err(format!("PowerDuplicateScheme failed (code {})", rc.0));
        }
    }
    Ok(())
}

/// True when the active scheme is Ultimate Performance (the well-known GUID or
/// GridLock's own copy of it).
#[cfg(target_os = "windows")]
#[allow(dead_code)] // Tauri bin only (System Tweaks)
pub fn ultimate_active() -> bool {
    matches!(get_active_scheme().as_deref(), Some(SCHEME_ULTIMATE) | Some(SCHEME_GRIDLOCK_ULTIMATE))
}

/// Switch to Balanced. Used when leaving Ultimate Performance without a
/// captured original to go back to.
#[cfg(target_os = "windows")]
#[allow(dead_code)] // Tauri bin only (System Tweaks)
pub fn set_balanced() -> Result<(), String> {
    set_active_scheme(SCHEME_BALANCED)
}

/// Delete ONLY GridLock's own Ultimate Performance copy (fixed GUID). Never the
/// well-known template, never any other plan — and never
/// `powercfg /restoredefaultschemes`, which wipes every custom plan. Refuses
/// while that copy is the active scheme. Absent already ⇒ success.
#[cfg(target_os = "windows")]
#[allow(dead_code)] // Tauri bin only (System Tweaks)
pub fn delete_gridlock_ultimate() -> Result<(), String> {
    use windows::Win32::System::Power::PowerDeleteScheme;
    if get_active_scheme().as_deref() == Some(SCHEME_GRIDLOCK_ULTIMATE) {
        return Err("GridLock's Ultimate Performance plan is still active".into());
    }
    let g = parse_guid(SCHEME_GRIDLOCK_ULTIMATE).ok_or("invalid scheme GUID")?;
    // 2 = ERROR_FILE_NOT_FOUND: the copy was never created (or already removed).
    let rc = unsafe { PowerDeleteScheme(None, &g) };
    if rc.0 == 0 || rc.0 == 2 {
        Ok(())
    } else {
        Err(format!("PowerDeleteScheme failed (code {})", rc.0))
    }
}

// ── Value indices ─────────────────────────────────────────────
// `read_index` acts on the CURRENT active scheme (like powercfg's
// "scheme_current"); `read_index_in`/`write_index_in` name the scheme explicitly. Restore uses
// the explicit form: an original captured on High Performance must go back to
// High Performance even if Balanced is active by the time it's restored.
#[cfg(target_os = "windows")]
pub fn read_index(sub: &str, setting: &str, ac: bool) -> Option<u32> {
    read_index_in(&get_active_scheme()?, sub, setting, ac)
}

#[cfg(target_os = "windows")]
pub fn read_index_in(scheme: &str, sub: &str, setting: &str, ac: bool) -> Option<u32> {
    use windows::Win32::System::Power::{PowerReadACValueIndex, PowerReadDCValueIndex};
    let scheme = parse_guid(scheme)?;
    let sg = parse_guid(sub)?;
    let pg = parse_guid(setting)?;
    unsafe {
        let mut val: u32 = 0;
        // The AC/DC variants differ in return type in windows-rs (WIN32_ERROR vs
        // u32); normalise to a plain u32 status (0 == success).
        let rc: u32 = if ac {
            PowerReadACValueIndex(None, Some(&scheme), Some(&sg), Some(&pg), &mut val).0
        } else {
            PowerReadDCValueIndex(None, Some(&scheme), Some(&sg), Some(&pg), &mut val)
        };
        if rc != 0 {
            return None;
        }
        Some(val)
    }
}

#[cfg(target_os = "windows")]
pub fn write_index_in(scheme_s: &str, sub: &str, setting: &str, ac: bool, value: u32) -> Result<(), String> {
    use windows::Win32::System::Power::{
        PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
    };
    let scheme = parse_guid(scheme_s).ok_or("invalid scheme GUID")?;
    let sg = parse_guid(sub).ok_or("invalid subgroup GUID")?;
    let pg = parse_guid(setting).ok_or("invalid setting GUID")?;
    unsafe {
        let rc: u32 = if ac {
            PowerWriteACValueIndex(None, &scheme, Some(&sg), Some(&pg), value).0
        } else {
            PowerWriteDCValueIndex(None, &scheme, Some(&sg), Some(&pg), value)
        };
        if rc != 0 {
            return Err(format!(
                "PowerWrite{}ValueIndex failed (code {})",
                if ac { "AC" } else { "DC" },
                rc
            ));
        }
        // A write to the active scheme only takes effect once it's re-applied;
        // an inactive scheme picks the value up when it's next activated.
        if active_guid() == Some(scheme) {
            let _ = PowerSetActiveScheme(None, Some(&scheme));
        }
    }
    Ok(())
}

/// Switch the active power scheme by friendly profile name. Pure switch only —
/// NO restore-manifest capture (that is layered in `power::apply_oc_profile` for
/// the Tauri app). "ultra" materialises the Ultimate-Performance template via
/// `PowerDuplicateScheme` when the well-known GUID isn't already present.
#[cfg(target_os = "windows")]
pub fn apply_profile(profile: &str) -> Result<&'static str, String> {
    match profile {
        "performance" => set_active_scheme(SCHEME_HIGH_PERF).map(|_| "High Performance"),
        "balanced" => set_active_scheme(SCHEME_BALANCED).map(|_| "Balanced"),
        "ultra" => {
            if set_active_scheme(SCHEME_ULTIMATE).is_ok()
                || set_active_scheme(SCHEME_GRIDLOCK_ULTIMATE).is_ok()
            {
                Ok("Ultimate Performance")
            } else {
                duplicate_scheme_as(SCHEME_ULTIMATE, SCHEME_GRIDLOCK_ULTIMATE)
                    .and_then(|_| set_active_scheme(SCHEME_GRIDLOCK_ULTIMATE))
                    .map(|_| "Ultimate Performance")
            }
        }
        _ => Err("Unknown profile".into()),
    }
}

/// True when the tests run under Wine (ntdll exports `wine_get_version`). Wine
/// imitates the Windows APIs but ships no power plans and only a handful of
/// services, so tests that check REAL system state skip themselves there and
/// still run on an actual Windows install.
#[cfg(all(test, target_os = "windows"))]
pub(crate) fn under_wine() -> bool {
    use windows::core::{s, w};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    unsafe {
        match GetModuleHandleW(w!("ntdll.dll")) {
            Ok(h) => GetProcAddress(h, s!("wine_get_version")).is_some(),
            Err(_) => false,
        }
    }
}

/// Skip a real-system test under Wine, saying so in the test output.
#[cfg(all(test, target_os = "windows"))]
macro_rules! skip_under_wine {
    () => {
        if crate::powercore::under_wine() {
            println!("skipped: needs a real Windows install (running under Wine)");
            return;
        }
    };
}
// Re-exported for anticheat's tests; the native binary shares this file without them.
#[cfg(all(test, target_os = "windows"))]
#[allow(unused_imports)]
pub(crate) use skip_under_wine;

#[cfg(test)]
#[cfg(target_os = "windows")]
mod tests {
    use super::*;

    // String → GUID → string must be identity (lowercased canonical form).
    #[test]
    fn guid_roundtrip() {
        let g = parse_guid(SCHEME_HIGH_PERF).expect("parse");
        assert_eq!(guid_to_string(&g), SCHEME_HIGH_PERF);
        assert!(parse_guid("not-a-guid").is_none());
    }

    // Real PowerGetActiveScheme round-trip (+ LocalFree) — validates the FFI ABI,
    // not just that it compiles. Every Windows box has an active scheme.
    #[test]
    fn active_scheme_reads() {
        skip_under_wine!();
        assert!(get_active_scheme().is_some(), "no active power scheme?");
    }

    // PowerReadACValueIndex against a setting present in every scheme.
    #[test]
    fn processor_index_reads() {
        skip_under_wine!();
        const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
        const PROCTHROTTLEMAX: &str = "bc5038f7-23e0-4960-96da-33abaf5935ec";
        assert!(read_index(SUB_PROCESSOR, PROCTHROTTLEMAX, true).is_some());
    }

    // apply_profile rejects unknown names without touching the active scheme.
    #[test]
    fn apply_profile_rejects_unknown() {
        assert!(apply_profile("definitely-not-a-profile").is_err());
    }
}
