// ════════════════════════════════════════════════════════════
// HOST CAPABILITY DETECTION (P2)
// ════════════════════════════════════════════════════════════
// One native, PowerShell-free source of truth for "what is this machine?" so
// levers that don't apply can HIDE instead of failing: GPU vendor/count, hybrid
// (iGPU+dGPU) graphics, NVMe presence, and — the safety-critical bit — which
// physical disk backs Windows. Everything is SetupAPI + storage IOCTLs; the
// answers are fixed for the process lifetime, so the boot disk is cached.
//
// The boot-disk identity is what lets `msimode` refuse interrupt-policy changes
// on the controller a bad setting could permanently brick (the one failure the
// boot watchdog can't recover from — see watchdog.rs).
#![cfg(target_os = "windows")]

use once_cell::sync::Lazy;
use serde::Serialize;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE,
    DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Ioctl::{
    STORAGE_DEVICE_NUMBER, VOLUME_DISK_EXTENTS, IOCTL_STORAGE_GET_DEVICE_NUMBER,
};
use windows::Win32::System::IO::DeviceIoControl;

// {53F56307-B6BF-11D0-94F2-00A0C91EFB8B} — GUID_DEVINTERFACE_DISK (not a const in
// windows-rs). Enumerating this interface gives an openable handle per disk so we
// can ask each one its physical drive number.
const GUID_DEVINTERFACE_DISK: GUID = GUID::from_u128(0x53f56307_b6bf_11d0_94f2_00a0c91efb8b);

// IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS = CTL_CODE(IOCTL_VOLUME_BASE='V'(0x56), 0,
// METHOD_BUFFERED, FILE_ANY_ACCESS) → 0x00560000. Not exported by windows-rs 0.62,
// so we pin the canonical winioctl.h value (same reason GUID_DEVINTERFACE_DISK is manual).
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

#[derive(Serialize, Clone)]
pub struct GpuDev {
    pub vendor: &'static str, // "NVIDIA" | "AMD" | "Intel" | "Other"
    pub name: String,
    pub instance: String,
    pub is_dgpu: bool, // discrete (best-effort by vendor + marketing name)
}

// ── Boot disk (cached) ───────────────────────────────────────
static BOOT_DISK: Lazy<Option<(u32, String)>> = Lazy::new(compute_boot_disk);

/// (physical drive number, device instance id) of the disk that backs the Windows
/// volume, or None if it couldn't be resolved. Cached — hardware is fixed.
pub fn boot_disk() -> Option<(u32, String)> {
    BOOT_DISK.clone()
}

fn compute_boot_disk() -> Option<(u32, String)> {
    let number = boot_disk_number()?;
    // Best-effort: if we can't map number → instance we still report the number,
    // but with an empty instance the apply gate simply won't match (fail safe by
    // not falsely excluding an unrelated device).
    let instance = disk_instance_for_number(number).unwrap_or_default();
    Some((number, instance))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// Physical drive number behind the system volume (e.g. C: → disk 0).
fn boot_disk_number() -> Option<u32> {
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let drive: String = windir.chars().take(2).collect(); // "C:"
    let path = wide(&format!("\\\\.\\{drive}"));
    unsafe {
        let h = CreateFileW(
            PCWSTR(path.as_ptr()),
            0, // no access rights needed for this IOCTL — just a handle
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let mut ext = VOLUME_DISK_EXTENTS::default();
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some(&mut ext as *mut _ as *mut c_void),
            size_of::<VOLUME_DISK_EXTENTS>() as u32,
            Some(&mut returned),
            None,
        );
        let _ = CloseHandle(h);
        // Extent 0 is the disk backing C: (a spanned/striped system volume is
        // exotic; extent 0 is still a correct disk to protect).
        if ok.is_ok() && ext.NumberOfDiskExtents >= 1 {
            Some(ext.Extents[0].DiskNumber)
        } else {
            None
        }
    }
}

// Walk every disk interface, ask its physical drive number, and return the device
// instance id of the one matching `target`.
fn disk_instance_for_number(target: u32) -> Option<String> {
    // Aligned, oversized buffer for the variable-length interface detail: avoids a
    // size-probe round-trip and the alignment hazard of a raw Vec<u8> cast.
    #[repr(C)]
    struct DetailBuf {
        detail: SP_DEVICE_INTERFACE_DETAIL_DATA_W,
        _path_tail: [u16; 512],
    }

    unsafe {
        let set = SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_DISK),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
        .ok()?;

        let mut result = None;
        let mut i = 0u32;
        loop {
            let mut ifd = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..std::mem::zeroed()
            };
            if SetupDiEnumDeviceInterfaces(set, None, &GUID_DEVINTERFACE_DISK, i, &mut ifd).is_err() {
                break; // ERROR_NO_MORE_ITEMS
            }
            i += 1;

            let mut buf = DetailBuf {
                detail: std::mem::zeroed(),
                _path_tail: [0u16; 512],
            };
            buf.detail.cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut devinfo = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..std::mem::zeroed()
            };
            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &ifd,
                Some(&mut buf.detail),
                size_of::<DetailBuf>() as u32,
                None,
                Some(&mut devinfo),
            )
            .is_err()
            {
                continue;
            }

            // Open the disk and ask its physical drive number.
            let h = match CreateFileW(
                PCWSTR(buf.detail.DevicePath.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            ) {
                Ok(h) => h,
                Err(_) => continue,
            };
            let mut num = STORAGE_DEVICE_NUMBER::default();
            let mut returned = 0u32;
            let got = DeviceIoControl(
                h,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                None,
                0,
                Some(&mut num as *mut _ as *mut c_void),
                size_of::<STORAGE_DEVICE_NUMBER>() as u32,
                Some(&mut returned),
                None,
            );
            let _ = CloseHandle(h);

            if got.is_ok() && num.DeviceNumber == target {
                let mut idb = [0u16; 256];
                if SetupDiGetDeviceInstanceIdW(set, &devinfo, Some(&mut idb), None).is_ok() {
                    let n = idb.iter().position(|&c| c == 0).unwrap_or(idb.len());
                    result = Some(String::from_utf16_lossy(&idb[..n]));
                }
                break;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
        result
    }
}

// ── AMD introspection ────────────────────────────────────────
// Display-adapter class key (all vendors' driver instances live under \0000..\NNNN).
const DISPLAY_CLASS: &str =
    "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// PCI hardware id belongs to an AMD/ATI display adapter.
pub fn is_amd_display_id(id: &str) -> bool {
    id.to_ascii_uppercase().contains("VEN_1002")
}

/// The AMD adapter's driver class key + current ULPS state, but ONLY when the
/// driver actually exposes `EnableUlps` (S11: a lever that doesn't exist on this
/// hardware hides — we never create the value speculatively). Read-only probe;
/// indices can be sparse after driver reinstalls, so scan the fixed 0000..0031
/// range instead of stopping at the first gap.
fn amd_ulps() -> Option<(String, bool)> {
    for i in 0..32u32 {
        let key = format!("HKLM:\\{DISPLAY_CLASS}\\{i:04}");
        let matching = match crate::restore::reg_read_raw(&key, "MatchingDeviceId") {
            Some(crate::restore::RegValue::Sz(s)) => s,
            _ => continue,
        };
        if !is_amd_display_id(&matching) {
            continue;
        }
        if let Some(crate::restore::RegValue::Dword(v)) =
            crate::restore::reg_read_raw(&key, "EnableUlps")
        {
            return Some((key, v != 0));
        }
    }
    None
}

// ── GPU introspection ────────────────────────────────────────
fn vendor_of(instance: &str) -> &'static str {
    let up = instance.to_ascii_uppercase();
    if up.contains("VEN_10DE") {
        "NVIDIA"
    } else if up.contains("VEN_1002") || up.contains("VEN_1022") {
        "AMD"
    } else if up.contains("VEN_8086") {
        "Intel"
    } else {
        "Other"
    }
}

// Best-effort discrete-vs-integrated classification. NVIDIA desktop/laptop parts
// are discrete; Intel is integrated unless it's an Arc dGPU; AMD is integrated
// (APU "Radeon Graphics"/Vega) unless the name marks a discrete Radeon.
fn classify_dgpu(vendor: &str, name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    match vendor {
        "NVIDIA" => true,
        "Intel" => n.contains("arc"),
        "AMD" => {
            (n.contains("radeon") && (n.contains("rx") || n.contains("pro w")))
                || n.contains("radeon pro")
        }
        _ => false,
    }
}

fn collect_gpus() -> Vec<GpuDev> {
    crate::msimode::enumerate(&crate::msimode::GUID_DISPLAY)
        .into_iter()
        // Real PCI display adapters only — skip basic/virtual/IddCx monitors.
        .filter(|(instance, _)| instance.to_ascii_uppercase().contains("VEN_"))
        .map(|(instance, name)| {
            let vendor = vendor_of(&instance);
            let is_dgpu = classify_dgpu(vendor, &name);
            GpuDev { vendor, name, instance, is_dgpu }
        })
        .collect()
}

// ── Command ──────────────────────────────────────────────────
/// One snapshot the frontend reads to hide inapplicable levers (NVIDIA-only
/// tabs, NVMe tuning, hybrid-graphics notes) and to surface the boot disk.
#[tauri::command(async)]
pub fn host_capabilities() -> Value {
    let gpus = collect_gpus();
    let gpu_count = gpus.len();
    let has_nvidia = gpus.iter().any(|g| g.vendor == "NVIDIA");
    let has_amd = gpus.iter().any(|g| g.vendor == "AMD");
    let has_intel = gpus.iter().any(|g| g.vendor == "Intel");
    let has_dgpu = gpus.iter().any(|g| g.is_dgpu);
    let has_igpu = gpus.iter().any(|g| !g.is_dgpu);
    let nvme_present = crate::msimode::enumerate(&crate::msimode::GUID_DISKDRIVE)
        .iter()
        .any(|(i, _)| i.to_ascii_uppercase().contains("NVME"));
    let boot = boot_disk().map(|(number, instance)| json!({ "number": number, "instance": instance }));
    let cpu_name = crate::power::cpu_name();
    let cpu_is_amd = {
        let up = cpu_name.to_ascii_uppercase();
        up.contains("AMD") || up.contains("RYZEN")
    };
    let cpu_x3d = crate::amd::x3d_kind(&cpu_name).as_str();
    let amd_ulps = amd_ulps().map(|(key, enabled)| json!({ "key": key, "enabled": enabled }));

    json!({
        "ok": true,
        "cpu_name": cpu_name,
        "cpu_is_amd": cpu_is_amd,
        "cpu_x3d": cpu_x3d,
        "amd_ulps": amd_ulps,
        "gpu_count": gpu_count,
        "has_nvidia": has_nvidia,
        "has_amd": has_amd,
        "has_intel": has_intel,
        "has_dgpu": has_dgpu,
        "has_igpu": has_igpu,
        "hybrid_graphics": has_dgpu && has_igpu,
        "nvme_present": nvme_present,
        "boot_disk": boot,
        "gpus": gpus,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // AMD adapter matching is a pure vendor-id check — never trips on NVIDIA/Intel.
    #[test]
    fn amd_display_id_matching() {
        assert!(is_amd_display_id("PCI\\VEN_1002&DEV_73BF&SUBSYS_0E3A1002"));
        assert!(is_amd_display_id("pci\\ven_1002&dev_164e")); // case-insensitive
        assert!(!is_amd_display_id("PCI\\VEN_10DE&DEV_2684")); // NVIDIA
        assert!(!is_amd_display_id("PCI\\VEN_8086&DEV_A780")); // Intel
        assert!(!is_amd_display_id(""));
    }

    // S2/S3 regression: the ULPS lever key must sit inside the registry allowlist
    // and must never be caught by the protected-key deny-list.
    #[test]
    fn ulps_key_within_registry_boundary() {
        let key = format!("HKLM:\\{DISPLAY_CLASS}\\0000");
        assert!(key.starts_with("HKLM:\\SYSTEM\\CurrentControlSet"), "outside allowlist");
        assert!(!crate::watchdog::is_protected_reg_write(&key, "EnableUlps"));
    }

    // The probe is read-only and must never panic, whatever hardware runs the tests.
    #[test]
    fn amd_ulps_probe_never_panics() {
        let _ = amd_ulps();
    }
}
