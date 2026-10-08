// Native Windows power management (powrprof.dll) — replaces the powercfg.exe
// spawns in apply_oc_profile and precision.rs cpu_tune. Every state change
// captures its ORIGINAL to the restore manifest first, so power profiles and CPU
// tuning are reversible from the Restore Points UI (PowerActiveScheme /
// PowerValueIndex restore targets). Also exposes throttle detection — CPU via
// CallNtPowerInformation(ProcessorInformation), GPU via NVML throttle reasons —
// the "measure throttle first" diagnostic for the thermally-constrained box.
//
// These are documented power-plan knobs (no kernel driver, no MSR, no voltage):
// safe alongside kernel anti-cheats, so they are NOT part of the #4 AC-gated set.
#![allow(non_snake_case)]
use serde_json::Value;

// The powrprof primitives (scheme switch + AC/DC value indices) now live in the
// tauri-free `powercore` core, shared with the native (egui) bin. Re-export them
// so existing call sites keep their paths — `power::set_active_scheme`,
// `power::read_index`, `power::write_index_in` (restore.rs revert arms, precision.rs
// cpu_tune). `apply_oc_profile` below layers restore-manifest capture on top of
// the core's pure `apply_profile` switch.
pub use crate::powercore::{
    get_active_scheme, read_index, read_index_in, set_active_scheme, write_index_in,
};

// ── Timeout settings kept awake under the Performance profile ─────────
const SUB_VIDEO: &str = "7516b95f-f776-4464-8c53-06167f40cc99";
const VIDEOIDLE: &str = "3c0bc021-c8a8-4e07-a973-6b14cbcb2b7e";
const SUB_DISK: &str = "0012ee47-9041-4b5d-9b77-535fba8b1442";
const DISKIDLE: &str = "6738e2c4-e8a5-4a42-b16a-e040e769756e";
const SUB_SLEEP: &str = "238c9fa8-0aad-41ed-83f4-97be242c8f20";
const STANDBYIDLE: &str = "29f6c1db-86da-48c5-9fdb-f2b67b1f44da";

// CPU brand without a WMI/PowerShell spawn (the global sysinfo handle is already
// populated from System::new_all()).
pub fn cpu_name() -> String {
    if let Ok(sys) = crate::util::SYS.lock() {
        if let Some(c) = sys.cpus().first() {
            let b = c.brand().trim().to_string();
            if !b.is_empty() {
                return b;
            }
        }
    }
    String::new()
}

// ── apply_oc_profile (native, reversible) ─────────────────────────────
#[tauri::command]
pub async fn apply_oc_profile(profile: String) -> Value {
    crate::util::blocking(move || apply_oc_profile_sync(profile)).await
}

fn apply_oc_profile_sync(profile: String) -> Value {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = profile;
        return serde_json::json!({ "ok": false, "error": "Windows only" });
    }
    #[cfg(target_os = "windows")]
    {
        const ID: &str = "oc_power_profile";
        const LABEL: &str = "Power Profile";

        // Reversible: snapshot the active scheme BEFORE switching (first-write-wins
        // keeps the true original across repeated profile changes). No saved
        // snapshot ⇒ no switch.
        let Some(orig) = get_active_scheme() else {
            return serde_json::json!({ "ok": false,
                "error": "Couldn't read the active power plan to back it up, so nothing was changed." });
        };
        if let Err(e) = crate::restore::capture(
            ID,
            LABEL,
            crate::restore::RestoreTarget::PowerActiveScheme { original_guid: orig },
            false,
        ) {
            return serde_json::json!({ "ok": false, "error": crate::restore::not_saved(&e) });
        }

        // The scheme switch itself (incl. the Ultimate-Performance duplicate
        // fallback) is the shared core; this command just brackets it with restore
        // capture above and the awake-timeout writes below.
        let applied = crate::powercore::apply_profile(&profile);

        match applied {
            Ok(name) => {
                // Performance keeps the screen/disk/sleep awake for gaming. Capture
                // each timeout's original (AC+DC) on the now-active scheme first.
                if profile == "performance" {
                    for (sub, setting, secs) in [
                        (SUB_VIDEO, VIDEOIDLE, 1800u32), // 30 min display timeout
                        (SUB_DISK, DISKIDLE, 0),         // never
                        (SUB_SLEEP, STANDBYIDLE, 0),     // never
                    ] {
                        // An unreadable original is never recorded as 0 — that
                        // "restore" would set the timeout to "never". Skip it.
                        let Some(scheme) = get_active_scheme() else { continue };
                        let (Some(ac), Some(dc)) = (
                            read_index_in(&scheme, sub, setting, true),
                            read_index_in(&scheme, sub, setting, false),
                        ) else {
                            continue;
                        };
                        // A timeout whose original couldn't be saved is left
                        // alone (as are the rest), and the result says so.
                        if let Err(e) = crate::restore::capture(
                            ID,
                            LABEL,
                            crate::restore::RestoreTarget::PowerValueIndex {
                                scheme_guid: Some(scheme.clone()),
                                sub_guid: sub.into(),
                                setting_guid: setting.into(),
                                original_ac: ac,
                                original_dc: dc,
                            },
                            false,
                        ) {
                            return serde_json::json!({ "ok": false,
                                "error": format!("{name} power profile applied, but its remaining screen/disk/sleep timeouts were left as they were — couldn't save a restore point for them: {e}") });
                        }
                        let _ = write_index_in(&scheme, sub, setting, true, secs);
                    }
                }
                serde_json::json!({ "ok": true, "msg": format!("{name} power profile applied") })
            }
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        }
    }
}

// ── Core parking (AMD/Ryzen-relevant; documented power-plan knob) ──────
// CPMINCORES = minimum % of cores kept unparked on the active scheme. 100 stops
// the OS parking cores between frames (relevant to CCX-topology Ryzen parts);
// 0 returns the decision to Windows. Same powrprof value-index path as the
// timeout levers above — no kernel driver, no MSR (S1), safe next to anti-cheat.
const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const CPMINCORES: &str = "0cc5b647-c1df-4637-891a-dec35c318583";

/// Read-only core-parking status for the AMD panel (AC index of the active scheme).
#[tauri::command(async)]
pub fn core_parking_status() -> Value {
    #[cfg(not(target_os = "windows"))]
    {
        return serde_json::json!({ "ok": false, "error": "Windows only" });
    }
    #[cfg(target_os = "windows")]
    {
        match read_index(SUB_PROCESSOR, CPMINCORES, true) {
            Some(v) => serde_json::json!({ "ok": true, "min_unparked_pct": v, "parking_disabled": v >= 100 }),
            None => serde_json::json!({ "ok": false, "error": "Core-parking index unavailable on this scheme" }),
        }
    }
}

/// Disable core parking (min unparked = 100%) or hand it back to Windows (0%).
/// Reversible (S5): the true original AC+DC indices are captured to the restore
/// manifest first (first-write-wins), so Restore Points can revert exactly.
///
/// Dual-CCD X3D guard: AMD's V-Cache optimizer works BY parking the frequency
/// CCD during games, so disabling parking there is refused unless the user
/// explicitly confirmed (`force`).
#[tauri::command(async)]
pub fn set_core_parking(disable: bool, force: Option<bool>) -> Value {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (disable, force);
        return serde_json::json!({ "ok": false, "error": "Windows only" });
    }
    #[cfg(target_os = "windows")]
    {
        if disable
            && !force.unwrap_or(false)
            && crate::amd::x3d_kind(&cpu_name()) == crate::amd::X3dKind::DualCcd
        {
            return serde_json::json!({ "ok": false, "x3d_blocked": true,
                "error": "Not changed: on a dual-CCD X3D processor, AMD's V-Cache optimizer needs core parking to keep games on the V-Cache CCD." });
        }
        let Some(scheme) = get_active_scheme() else {
            return serde_json::json!({ "ok": false, "error": "No active power scheme" });
        };
        // Refuse rather than record a guessed original we couldn't read.
        let (Some(ac), Some(dc)) = (
            read_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, true),
            read_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, false),
        ) else {
            return serde_json::json!({ "ok": false, "error": "Couldn't read the current core-parking setting to back it up — nothing changed." });
        };
        if let Err(e) = crate::restore::capture(
            "amd_core_parking",
            "CPU core parking floor",
            crate::restore::RestoreTarget::PowerValueIndex {
                scheme_guid: Some(scheme.clone()),
                sub_guid: SUB_PROCESSOR.into(),
                setting_guid: CPMINCORES.into(),
                original_ac: ac,
                original_dc: dc,
            },
            false,
        ) {
            return serde_json::json!({ "ok": false, "error": crate::restore::not_saved(&e) });
        }
        let v: u32 = if disable { 100 } else { 0 };
        if let Err(e) = write_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, true, v) {
            return serde_json::json!({ "ok": false, "error": e });
        }
        let _ = write_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, false, v); // DC best-effort (desktops have no battery rail)
        serde_json::json!({ "ok": true, "min_unparked_pct": v })
    }
}

// ── Throttle detection ────────────────────────────────────────────────
#[cfg(target_os = "windows")]
fn cpu_throttle() -> Value {
    use windows::Win32::System::Power::{
        CallNtPowerInformation, ProcessorInformation, PROCESSOR_POWER_INFORMATION,
    };
    let n = std::thread::available_parallelism().map(|x| x.get()).unwrap_or(1);
    let mut buf: Vec<PROCESSOR_POWER_INFORMATION> =
        (0..n).map(|_| unsafe { std::mem::zeroed() }).collect();
    let len = (std::mem::size_of::<PROCESSOR_POWER_INFORMATION>() * n) as u32;
    unsafe {
        let st = CallNtPowerInformation(
            ProcessorInformation,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            len,
        );
        if st.is_ok() {
            let max = buf.iter().map(|p| p.MaxMhz).max().unwrap_or(0);
            let cur = buf.iter().map(|p| p.CurrentMhz).max().unwrap_or(0);
            // MhzLimit below MaxMhz means the OS/firmware is capping the clock
            // (thermal/power) — distinct from idle downclocking (CurrentMhz only).
            let limit = buf.iter().map(|p| p.MhzLimit).min().unwrap_or(0);
            let limited = limit > 0 && limit < max;
            return serde_json::json!({
                "available": true,
                "cores": n,
                "max_mhz": max,
                "current_mhz": cur,
                "limit_mhz": limit,
                "limited": limited,
            });
        }
    }
    serde_json::json!({ "available": false })
}

#[cfg(not(target_os = "windows"))]
fn cpu_throttle() -> Value {
    serde_json::json!({ "available": false })
}

fn gpu_throttle() -> Value {
    match crate::gpu::throttle_reasons() {
        Some(bits) => {
            // NVML nvmlClocksThrottleReason* bitmask.
            let mut reasons: Vec<&str> = Vec::new();
            if bits & 0x0000_0001 != 0 { reasons.push("GPU idle"); }
            if bits & 0x0000_0002 != 0 { reasons.push("Application clock setting"); }
            if bits & 0x0000_0004 != 0 { reasons.push("SW power cap"); }
            if bits & 0x0000_0008 != 0 { reasons.push("HW slowdown"); }
            if bits & 0x0000_0010 != 0 { reasons.push("Sync boost"); }
            if bits & 0x0000_0020 != 0 { reasons.push("SW thermal slowdown"); }
            if bits & 0x0000_0040 != 0 { reasons.push("HW thermal slowdown"); }
            if bits & 0x0000_0080 != 0 { reasons.push("HW power-brake slowdown"); }
            let thermal = bits & (0x20 | 0x40) != 0;
            let power_cap = bits & (0x04 | 0x80) != 0;
            let hw_slowdown = bits & 0x08 != 0;
            serde_json::json!({
                "available": true,
                "bits": bits,
                "thermal": thermal,
                "power_cap": power_cap,
                "hw_slowdown": hw_slowdown,
                "reasons": reasons,
            })
        }
        None => serde_json::json!({ "available": false }),
    }
}

/// CPU + GPU throttle snapshot. Read-only; nothing here changes hardware state.
#[tauri::command(async)]
pub fn power_throttle_status() -> Value {
    serde_json::json!({ "ok": true, "cpu": cpu_throttle(), "gpu": gpu_throttle() })
}

#[cfg(test)]
#[cfg(target_os = "windows")]
mod tests {
    use super::*;

    // Core-parking lever regression: the status probe is read-only, never panics,
    // and when the index resolves it reports a sane percentage. (The write path is
    // exercised on-hardware only — tests must not mutate the active power scheme.)
    #[test]
    fn core_parking_status_well_formed() {
        let v = core_parking_status();
        assert!(v.get("ok").is_some(), "status must always carry ok");
        if v["ok"] == serde_json::json!(true) {
            let pct = v["min_unparked_pct"].as_u64().expect("pct present when ok");
            assert!(pct <= 100, "CPMINCORES is a percentage");
        }
    }
}
