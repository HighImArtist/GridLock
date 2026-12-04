//! DRM card enumeration from sysfs (Linux; compiled everywhere for tests).

use crate::{GpuInfo, SysRoot, Vendor, pci_ids};
use std::fs;

pub(crate) fn read_trim(root: &SysRoot, abs: &str) -> Option<String> {
    fs::read_to_string(root.join(abs)).ok().map(|s| s.trim().to_string())
}

fn hex_u16(s: &str) -> Option<u16> {
    u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

/// `0000:01:00.0` vs NVML's `00000000:01:00.0`.
pub(crate) fn same_pci_slot(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.to_ascii_lowercase();
        match s.split_once(':') {
            Some((dom, rest)) => format!("{:x}:{rest}", u32::from_str_radix(dom, 16).unwrap_or(0)),
            None => s,
        }
    };
    norm(a) == norm(b)
}

/// `cardN` directories (not connectors like `card1-DP-1`) with a PCI parent.
pub fn drm_cards(root: &SysRoot) -> Vec<String> {
    let Ok(rd) = fs::read_dir(root.join("/sys/class/drm")) else { return Vec::new() };
    let mut cards: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.strip_prefix("card").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
        .collect();
    cards.sort_by_key(|c| c[4..].parse::<u32>().unwrap_or(u32::MAX));
    cards
}

pub fn drm_gpus(root: &SysRoot) -> Vec<GpuInfo> {
    let mut out = Vec::new();
    for card in drm_cards(root) {
        let dev = format!("/sys/class/drm/{card}/device");
        let Some(vendor_id) = read_trim(root, &format!("{dev}/vendor")).and_then(|v| hex_u16(&v)) else { continue };
        let device_id = read_trim(root, &format!("{dev}/device")).and_then(|v| hex_u16(&v));
        let uevent = read_trim(root, &format!("{dev}/uevent")).unwrap_or_default();
        let field = |k: &str| uevent.lines().find_map(|l| l.strip_prefix(k).map(str::to_string));
        let vendor = Vendor::from_pci(vendor_id);
        let name = read_trim(root, &format!("{dev}/product_name"))
            .filter(|s| !s.is_empty())
            .or_else(|| device_id.and_then(|d| pci_ids::lookup(root, vendor_id, d)))
            .unwrap_or_else(|| format!("{} GPU {:04x}", vendor.label(), device_id.unwrap_or(0)));
        let vram_total_mb =
            read_trim(root, &format!("{dev}/mem_info_vram_total")).and_then(|v| v.parse::<u64>().ok()).map(|b| b / (1024 * 1024));
        out.push(GpuInfo {
            vendor,
            name,
            pci_slot: field("PCI_SLOT_NAME="),
            driver: field("DRIVER="),
            driver_version: None,
            vram_total_mb,
            nvidia_uuid: None,
            drm_card: Some(card),
            source: "sysfs".into(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_slot_forms_match() {
        assert!(same_pci_slot("0000:01:00.0", "00000000:01:00.0"));
        assert!(!same_pci_slot("0000:01:00.0", "0000:02:00.0"));
    }
}
