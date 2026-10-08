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
    CM_Get_Device_IDW, CM_Get_Parent, CM_Locate_DevNodeW, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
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
    // True for the storage controller that backs the Windows volume — and for
    // EVERY storage controller when the boot disk couldn't be identified. Tuning
    // the boot controller's interrupt policy is the one change the boot watchdog
    // can't recover from — if it stops delivering interrupts the OS can't read
    // the disk, so gridlock-svc never loads to revert. Unknown ⇒ assume any of
    // them might be it. We refuse it outright (the apply gate) and grey it out.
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

// Device instance id of `instance`'s parent in the PnP tree. A disk node
// (SCSI\Disk&Ven_NVMe…) has no interrupts of its own — Interrupt Management
// lives on its parent, the PCI storage controller — so the storage lever
// targets the parent.
fn parent_instance(instance: &str) -> Option<String> {
    let w: Vec<u16> = instance.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut node = 0u32;
        if CM_Locate_DevNodeW(&mut node, PCWSTR(w.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
            return None;
        }
        let mut parent = 0u32;
        if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS {
            return None;
        }
        let mut buf = [0u16; 512];
        if CM_Get_Device_IDW(parent, &mut buf, 0) != CR_SUCCESS {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..n])).filter(|s| s.to_ascii_uppercase().starts_with("PCI\\"))
    }
}

// NVMe disks → their PCI controllers (deduped; desc taken from the disk so the
// user recognises it). Disks whose controller can't be resolved are skipped —
// writing to the disk node itself would be a silent no-op.
fn storage_controllers() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (disk, desc) in enumerate(&GUID_DISKDRIVE) {
        if !disk.to_ascii_uppercase().contains("NVME") {
            continue;
        }
        if let Some(ctrl) = parent_instance(&disk) {
            if !out.iter().any(|(c, _)| c.eq_ignore_ascii_case(&ctrl)) {
                out.push((ctrl, format!("{desc} (controller)")));
            }
        }
    }
    out
}

// Build + cache the device list (GPUs first, then NVMe/storage).
fn refresh() -> Vec<Device> {
    // Identify the boot disk's controller so we can flag (and the apply gate can
    // refuse) interrupt changes on the one controller a bad setting could
    // permanently brick. Cached in the capability module — hardware is fixed.
    // If it can't be resolved, every storage controller is treated as the boot
    // one (fail closed).
    let boot_ctrl = crate::capability::boot_disk()
        .map(|(_, i)| i)
        .filter(|i| !i.is_empty())
        .and_then(|i| parent_instance(&i));
    let mut devs = Vec::new();
    let mut push = |kind: &'static str, list: Vec<(String, String)>| {
        for (instance, desc) in list {
            let (msi, pol) = read_state(&instance);
            let nvidia = instance.to_ascii_uppercase().contains("VEN_10DE");
            let is_boot_disk = kind == "Storage"
                && boot_ctrl.as_ref().map_or(true, |b| instance.eq_ignore_ascii_case(b));
            devs.push(Device { index: 0, kind, desc, nvidia, instance, msi_supported: msi, device_policy: pol, is_boot_disk });
        }
    };
    push("GPU", enumerate(&GUID_DISPLAY));
    // Only NVMe controllers benefit; keep the list focused on them.
    push("Storage", storage_controllers());
    for (n, d) in devs.iter_mut().enumerate() { d.index = n; }
    *SNAPSHOT.lock().unwrap() = devs.clone();
    devs
}

// ── Commands ─────────────────────────────────────────────────
#[tauri::command(async)]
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
pub async fn msimode_apply(index: usize, enable_msi: bool, cores: Vec<u32>) -> Value {
    crate::util::blocking(move || msimode_apply_sync(index, enable_msi, cores)).await
}

fn msimode_apply_sync(index: usize, enable_msi: bool, cores: Vec<u32>) -> Value {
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
            "error": "This is (or may be) the Windows boot disk controller — GridLock won't change its interrupt policy (a bad setting could prevent boot and isn't auto-recoverable)." });
    }
    // Every requested core must exist: a mask naming absent CPUs (or no CPUs at
    // all) makes the device's interrupts undeliverable.
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(64) as u32;
    if let Some(bad) = cores.iter().find(|&&c| c >= cpus) {
        return json!({ "ok": false,
            "error": format!("CPU {bad} doesn't exist on this machine (valid: 0–{}).", cpus - 1) });
    }
    let base = enum_base(&dev.instance);
    let im = format!("{base}\\Device Parameters\\Interrupt Management");
    let (msi_key, aff_key) = (format!("{im}\\MessageSignaledInterruptProperties"), format!("{im}\\Affinity Policy"));

    // Capture the true original (MSISupported, DevicePolicy, AssignmentSetOverride)
    // before any write — reused for BOTH the restore manifest (Restore Points UI)
    // and the boot-watchdog undo log armed below.
    let dev_label = if dev.desc.is_empty() { dev.instance.clone() } else { dev.desc.clone() };
    // An unreadable original must never be recorded as "absent": the undo would
    // then delete a value that existed. Refuse before touching anything.
    let read = |k: &str, n: &str| restore::reg_read_original(k, n);
    let (msi_orig, pol_orig, aso_orig) = match (
        read(&msi_key, "MSISupported"),
        read(&aff_key, "DevicePolicy"),
        read(&aff_key, "AssignmentSetOverride"),
    ) {
        (Ok(m), Ok(p), Ok(a)) => (dword(m), dword(p), bytes(a)),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            return json!({ "ok": false, "error": format!("Couldn't back up the current interrupt settings, so nothing was changed: {e}") })
        }
    };
    // No saved restore point ⇒ nothing is armed or written.
    if let Err(e) = restore::capture(
        &format!("msi_{}", dev.instance),
        &format!("MSI/IRQ affinity — {dev_label}"),
        RestoreTarget::InterruptPolicy {
            instance_path: base.clone(),
            msi_supported_original: msi_orig,
            device_policy_original: pol_orig,
            assignment_set_override_original: aso_orig.clone(),
        },
        true,
    ) {
        return json!({ "ok": false, "error": restore::not_saved(&e) });
    }

    // Arm the boot watchdog with the exact registry undo ops BEFORE writing. If
    // this reboot-to-revert change keeps the machine from reaching the desktop on
    // the next boots, gridlock-svc replays these and clears the change
    // automatically — the app can't self-heal a bricked boot, the LocalSystem
    // service can. Arming first means a write failing halfway still leaves the
    // partial change covered. The matching restore-manifest id keeps the Restore
    // Points UI and the marker consistent.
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
    let service = crate::ensure_watchdog_service_installed();
    let armed = match crate::watchdog::arm(undo.clone(), vec![format!("msi_{}", dev.instance)], &format!("MSI/IRQ affinity — {dev_label}")) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[watchdog] arm failed for {}: {e}", dev.instance);
            false
        }
    };
    let protected = service && armed;

    let write = || -> Result<(), String> {
        restore::reg_apply(&msi_key, "MSISupported", Some(&RegValue::Dword(enable_msi as u32)))?;
        // Affinity is optional: only when the user pinned specific cores.
        // DevicePolicy=4 (IRQ_POLICY_SPECIFIED_PROCESSORS) requires the KAFFINITY
        // bitmask override.
        if !cores.is_empty() {
            let mask = cores.iter().fold(0u64, |m, &c| m | (1u64 << c));
            restore::reg_apply(&aff_key, "DevicePolicy", Some(&RegValue::Dword(4)))?;
            restore::reg_apply(&aff_key, "AssignmentSetOverride",
                Some(&RegValue::Raw { ty: 3 /* REG_BINARY */, bytes: mask.to_le_bytes().to_vec() }))?;
        }
        Ok(())
    };
    if let Err(e) = write() {
        // Put back whatever was already written — never leave half a change
        // pending its first boot.
        for op in &undo {
            let _ = crate::watchdog::apply_regop(op);
        }
        return json!({ "ok": false, "error": format!("{e} — no changes were kept.") });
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
