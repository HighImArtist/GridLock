//! Device discovery for MSI mode / interrupt affinity (ported from the
//! legacy `msimode.rs`). The lever itself lives in `crate::irq`; this file
//! only finds the devices: display adapters and the PCI controllers behind
//! NVMe disks, plus which controller backs the Windows volume.

use ::windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS, DIGCF_PRESENT, SP_DEVINFO_DATA,
    SPDRP_DEVICEDESC, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
    SetupDiGetDeviceRegistryPropertyW,
};
use ::windows::core::{GUID, PCWSTR};

// Well-known device-setup class GUIDs (not exported as constants by windows-rs).
pub const GUID_DISPLAY: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);
pub const GUID_DISKDRIVE: GUID = GUID::from_u128(0x4d36e967_e325_11ce_bfc1_08002be10318);

/// One SetupAPI pass over a class: (instance id, friendly description).
pub fn enumerate(class: &GUID) -> Vec<(String, String)> {
    let mut out = Vec::new();
    // SAFETY: the device info set is destroyed before return; every buffer
    // outlives the call that fills it.
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(class), PCWSTR::null(), None, DIGCF_PRESENT) else { return out };
        let mut i = 0u32;
        loop {
            let mut dd: SP_DEVINFO_DATA = std::mem::zeroed();
            dd.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut dd).is_err() {
                break;
            }
            i += 1;
            let mut idb = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(set, &dd, Some(&mut idb), None).is_err() {
                continue;
            }
            let n = idb.iter().position(|&c| c == 0).unwrap_or(idb.len());
            let instance = String::from_utf16_lossy(&idb[..n]);
            let mut db = [0u8; 512];
            let desc = if SetupDiGetDeviceRegistryPropertyW(set, &dd, SPDRP_DEVICEDESC, None, Some(&mut db), None).is_ok() {
                let u: Vec<u16> = db.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&u| u != 0).collect();
                String::from_utf16_lossy(&u)
            } else {
                String::new()
            };
            out.push((instance, desc));
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// Device instance id of `instance`'s PCI parent (a disk node has no
/// interrupts of its own; its controller does).
pub fn parent_instance(instance: &str) -> Option<String> {
    let w: Vec<u16> = instance.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `w` and `buf` outlive the calls; config-manager handles are plain integers.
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

/// NVMe disks → their PCI controllers (deduplicated; named after the disk).
pub fn storage_controllers() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (disk, desc) in enumerate(&GUID_DISKDRIVE) {
        if !disk.to_ascii_uppercase().contains("NVME") {
            continue;
        }
        if let Some(ctrl) = parent_instance(&disk)
            && !out.iter().any(|(c, _)| c.eq_ignore_ascii_case(&ctrl))
        {
            out.push((ctrl, format!("{desc} (controller)")));
        }
    }
    out
}

/// The PCI controller behind the Windows volume's disk, if it could be found.
pub fn boot_controller() -> Option<String> {
    super::capability::boot_disk().map(|(_, i)| i).filter(|i| !i.is_empty()).and_then(|i| parent_instance(&i))
}
