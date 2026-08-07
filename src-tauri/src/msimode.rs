// ════════════════════════════════════════════════════════════
// MSI MODE + INTERRUPT AFFINITY (lever 2) — PROPOSE, reboot, AC-gated
// ════════════════════════════════════════════════════════════
// Enables Message-Signaled Interrupts and (optionally) pins a device's interrupt
// affinity to chosen CPUs, by writing under
//   HKLM\SYSTEM\CurrentControlSet\Enum\<instance>\Device Parameters\Interrupt Management\
//     MessageSignaledInterruptProperties\MSISupported = 1
//     Affinity Policy\DevicePolicy = 4 (IRQ_POLICY_SPECIFIED_PROCESSORS)
//     Affinity Policy\AssignmentSetOverride = <KAFFINITY bitmask, REG_BINARY>
//
// SECURITY: the Enum\ path falls under apply_registry's generic allowlist, so this
// lever NEVER routes through it. The FE passes a DEVICE INDEX into the snapshot we
// built from SetupAPI; the backend resolves the instance string itself — a raw
// registry path is never accepted. Every write captures the true original first
// (RestoreTarget::InterruptPolicy) and is reboot-to-revert. Hard-gated OFF when an
// anti-cheat is present (anticheat::gate): touching interrupt affinity is exactly
// the behaviour kernel AC flags.
#![cfg(target_os = "windows")]

use once_cell::sync::Lazy;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Mutex;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW, DIGCF_PRESENT, SP_DEVINFO_DATA,
    SPDRP_DEVICEDESC,
};

use crate::restore::{self, RegValue, RestoreTarget};

// Well-known device-setup class GUIDs (not exported as constants by windows-rs).
// Shared with the capability module's host introspection.
pub(crate) const GUID_DISPLAY: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);
pub(crate) const GUID_DISKDRIVE: GUID = GUID::from_u128(0x4d36e967_e325_11ce_bfc1_08002be10318);

#[derive(Serialize, Clone)]
pub struct Device {
    index: usize,
    kind: &'static str,   // "GPU" | "Storage"
    desc: String,
    instance: String,     // device instance id, e.g. PCI\VEN_10DE&DEV_...
    nvidia: bool,         // VEN_10DE
    msi_supported: Option<u32>,
    device_policy: Option<u32>,
    // True for the storage device that backs the Windows volume. Tuning the
    // interrupt policy of the BOOT disk's controller is the one change the boot
    // watchdog can't recover from — if that controller stops delivering
    // interrupts the OS can't read the disk, so gridlock-svc never loads to
    // revert. We refuse it outright (the apply gate) and grey it out here.
    is_boot_disk: bool,
}

// Snapshot the FE renders + that apply() resolves an index against — so a hijacked
// webview can only pick an index we already vetted, never an arbitrary Enum path.
static SNAPSHOT: Lazy<Mutex<Vec<Device>>> = Lazy::new(|| Mutex::new(Vec::new()));

fn enum_base(instance: &str) -> String {
    format!("HKLM:\\SYSTEM\\CurrentControlSet\\Enum\\{instance}")
}
fn dword(v: Option<RegValue>) -> Option<u32> { if let Some(RegValue::Dword(d)) = v { Some(d) } else { None } }
fn bytes(v: Option<RegValue>) -> Option<Vec<u8>> {
    match v { Some(RegValue::Raw { bytes, .. }) => Some(bytes), Some(RegValue::Dword(d)) => Some(d.to_le_bytes().to_vec()), _ => None }
}

// Read MSI/affinity current state from a device's Interrupt Management subtree.
fn read_state(instance: &str) -> (Option<u32>, Option<u32>) {
    let im = format!("{}\\Device Parameters\\Interrupt Management", enum_base(instance));
    (
        dword(restore::reg_read_raw(&format!("{im}\\MessageSignaledInterruptProperties"), "MSISupported")),
        dword(restore::reg_read_raw(&format!("{im}\\Affinity Policy"), "DevicePolicy")),
    )
}

// One SetupAPI pass over a class: yields (instance id, friendly description).
pub(crate) fn enumerate(class: &GUID) -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(class), PCWSTR::null(), None, DIGCF_PRESENT) else { return out };
        let mut i = 0u32;
        loop {
            let mut dd: SP_DEVINFO_DATA = std::mem::zeroed();
            dd.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut dd).is_err() { break; } // ERROR_NO_MORE_ITEMS
            i += 1;

            let mut idb = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(set, &dd, Some(&mut idb), None).is_err() { continue; }
            let n = idb.iter().position(|&c| c == 0).unwrap_or(idb.len());
            let instance = String::from_utf16_lossy(&idb[..n]);

            let mut db = [0u8; 512];
            let desc = if SetupDiGetDeviceRegistryPropertyW(set, &dd, SPDRP_DEVICEDESC, None, Some(&mut db), None).is_ok() {
                let u: Vec<u16> = db.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
                String::from_utf16_lossy(&u)
            } else { String::new() };
            out.push((instance, desc));
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

// Build + cache the device list (GPUs first, then NVMe/storage).
fn refresh() -> Vec<Device> {
    // Identify the boot disk's device instance so we can flag (and the apply gate
    // can refuse) interrupt changes on the one controller a bad setting could
    // permanently brick. Cached in the capability module — hardware is fixed.
    let boot_inst = crate::capability::boot_disk().map(|(_, i)| i).unwrap_or_default();
    let mut devs = Vec::new();
    let mut push = |kind: &'static str, list: Vec<(String, String)>| {
        for (instance, desc) in list {
            let (msi, pol) = read_state(&instance);
            let nvidia = instance.to_ascii_uppercase().contains("VEN_10DE");
            let is_boot_disk =
                kind == "Storage" && !boot_inst.is_empty() && instance.eq_ignore_ascii_case(&boot_inst);
            devs.push(Device { index: 0, kind, desc, nvidia, instance, msi_supported: msi, device_policy: pol, is_boot_disk });
        }
    };
    push("GPU", enumerate(&GUID_DISPLAY));
    // Only physical NVMe/disk controllers benefit; keep the list focused on NVMe.
    push("Storage", enumerate(&GUID_DISKDRIVE).into_iter().filter(|(i, _)| i.to_ascii_uppercase().contains("NVME")).collect());
    for (n, d) in devs.iter_mut().enumerate() { d.index = n; }
    *SNAPSHOT.lock().unwrap() = devs.clone();
    devs
}

// ── Commands ─────────────────────────────────────────────────
#[tauri::command]
pub fn msimode_list() -> Value {
    // Shared AC status (blocked folds in a failed probe ⇒ fail closed in the UI,
    // matching the gate in msimode_apply) + this lever's device snapshot.
    let mut v = crate::anticheat::status_value();
    v["ok"] = json!(true);
    v["devices"] = json!(refresh());
    v
}

/// Enable/disable MSI and optionally pin interrupt affinity to `cores` (CPU
/// indices). AC-gated, admin-only, captures the original first, reboot to take effect.
#[tauri::command]
pub fn msimode_apply(index: usize, enable_msi: bool, cores: Vec<u32>) -> Value {
    if let Some(blocked) = crate::anticheat::gate("MSI mode / interrupt affinity") { return blocked; }
    if !crate::process_is_elevated() {
        return json!({ "ok": false, "needs_admin": true, "error": "Interrupt tuning is system-wide — restart GridLock as administrator." });
    }
    let dev = match SNAPSHOT.lock().unwrap().get(index).cloned() {
        Some(d) => d,
        None => return json!({ "ok": false, "error": "Unknown device — refresh the device list first." }),
    };
    // Hard refusal: never touch the boot disk's interrupt policy. A bad value here
    // can stop the OS reading its own disk, so gridlock-svc can't load to revert —
    // the one failure the boot watchdog can't recover from.
    if dev.is_boot_disk {
        return json!({ "ok": false,
            "error": "This is the Windows boot disk controller — GridLock won't change its interrupt policy (a bad setting could prevent boot and isn't auto-recoverable)." });
    }
    let base = enum_base(&dev.instance);
    let im = format!("{base}\\Device Parameters\\Interrupt Management");
    let (msi_key, aff_key) = (format!("{im}\\MessageSignaledInterruptProperties"), format!("{im}\\Affinity Policy"));

    // Capture the true original (MSISupported, DevicePolicy, AssignmentSetOverride)
    // before any write — reused for BOTH the restore manifest (Restore Points UI)
    // and the boot-watchdog undo log armed below.
    let dev_label = if dev.desc.is_empty() { dev.instance.clone() } else { dev.desc.clone() };
    let msi_orig = dword(restore::reg_read_raw(&msi_key, "MSISupported"));
    let pol_orig = dword(restore::reg_read_raw(&aff_key, "DevicePolicy"));
    let aso_orig = bytes(restore::reg_read_raw(&aff_key, "AssignmentSetOverride"));
    let _ = restore::capture(
        &format!("msi_{}", dev.instance),
        &format!("MSI/IRQ affinity — {dev_label}"),
        RestoreTarget::InterruptPolicy {
            instance_path: base.clone(),
            msi_supported_original: msi_orig,
            device_policy_original: pol_orig,
            assignment_set_override_original: aso_orig.clone(),
        },
        true,
    );

    if let Err(e) = restore::reg_apply(&msi_key, "MSISupported", Some(&RegValue::Dword(enable_msi as u32))) {
        return json!({ "ok": false, "error": e });
    }
    // Affinity is optional: only when the user pinned specific cores. DevicePolicy=4
    // (IRQ_POLICY_SPECIFIED_PROCESSORS) requires the KAFFINITY bitmask override.
    if !cores.is_empty() {
        let mask = cores.iter().filter(|&&c| c < 64).fold(0u64, |m, &c| m | (1u64 << c));
        if let Err(e) = restore::reg_apply(&aff_key, "DevicePolicy", Some(&RegValue::Dword(4)))
            .and_then(|_| restore::reg_apply(&aff_key, "AssignmentSetOverride", Some(&RegValue::Raw { ty: 3 /* REG_BINARY */, bytes: mask.to_le_bytes().to_vec() })))
        {
            return json!({ "ok": false, "error": e });
        }
    }

    // Arm the boot watchdog with the exact registry undo ops. If this reboot-to-
    // revert change keeps the machine from reaching the desktop on the next boots,
    // gridlock-svc replays these and clears the change automatically — the app
    // can't self-heal a bricked boot, the LocalSystem service can. The matching
    // restore-manifest id keeps the Restore Points UI and the marker consistent.
    let mut undo = vec![crate::watchdog::RegOp::restore(
        &msi_key, "MSISupported", msi_orig.map(|d| (4u32 /* REG_DWORD */, d.to_le_bytes().to_vec())),
    )];
    if !cores.is_empty() {
        undo.push(crate::watchdog::RegOp::restore(
            &aff_key, "DevicePolicy", pol_orig.map(|d| (4u32, d.to_le_bytes().to_vec())),
        ));
        undo.push(crate::watchdog::RegOp::restore(
            &aff_key, "AssignmentSetOverride", aso_orig.map(|b| (3u32 /* REG_BINARY */, b)),
        ));
    }
    // We're elevated here, so this is the right moment to make sure the service is
    // registered before the reboot it must survive.
    let protected = crate::ensure_watchdog_service_installed();
    if let Err(e) = crate::watchdog::arm(undo, vec![format!("msi_{}", dev.instance)], &format!("MSI/IRQ affinity — {dev_label}")) {
        eprintln!("[watchdog] arm failed for {}: {e}", dev.instance);
    }

    json!({ "ok": true, "reboot_required": true, "watchdog_protected": protected,
        "msg": format!("{} MSI{} for {dev_label} — reboot to apply (reversible from Restore Points).{}",
            if enable_msi { "Enabled" } else { "Disabled" },
            if cores.is_empty() { String::new() } else { format!(" + affinity→cores {cores:?}") },
            if protected { " A boot watchdog will auto-revert if the next boots fail." }
            else { " (Boot watchdog inactive — gridlock-svc not installed; revert manually from Restore Points if the boot misbehaves.)" }) })
}

#[cfg(test)]
mod tests {
    use super::*;

    // KAFFINITY bitmask: bit i ⇔ CPU i, little-endian, out-of-range cores ignored.
    #[test]
    fn affinity_mask_is_correct() {
        let mask = |cores: &[u32]| cores.iter().filter(|&&c| c < 64).fold(0u64, |m, &c| m | (1u64 << c));
        assert_eq!(mask(&[0]), 1);
        assert_eq!(mask(&[0, 1, 2, 3]), 0b1111);
        assert_eq!(mask(&[6, 7]), 0xC0);
        assert_eq!(mask(&[64, 99]), 0, "out-of-range cores are dropped, never overflow");
        assert_eq!(mask(&[6, 7]).to_le_bytes()[0], 0xC0);
    }

    // Enumeration must never panic and the snapshot indices must be contiguous so
    // an FE index resolves to exactly that Device.
    #[test]
    fn refresh_indices_are_contiguous() {
        let devs = refresh();
        for (n, d) in devs.iter().enumerate() {
            assert_eq!(d.index, n);
            assert!(matches!(d.kind, "GPU" | "Storage"));
        }
        assert_eq!(SNAPSHOT.lock().unwrap().len(), devs.len());
    }
}
