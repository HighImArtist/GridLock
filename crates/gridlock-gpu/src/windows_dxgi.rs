//! Windows GPU detection via DXGI adapter enumeration (read-only). Works for
//! every vendor; NVIDIA entries are then enriched by NVML.

use crate::{GpuInfo, Vendor};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};

pub fn adapters() -> Vec<GpuInfo> {
    let mut out = Vec::new();
    // SAFETY: plain COM factory creation and enumeration; every returned
    // interface is reference-counted by the `windows` crate.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(_) => return out,
    };
    let mut i = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let desc: DXGI_ADAPTER_DESC1 = match unsafe { adapter.GetDesc1() } {
            Ok(d) => d,
            Err(_) => continue,
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue; // Microsoft Basic Render Driver
        }
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len]);
        out.push(GpuInfo {
            vendor: Vendor::from_pci(desc.VendorId as u16),
            name,
            pci_slot: None,
            driver: None,
            driver_version: None,
            vram_total_mb: Some(desc.DedicatedVideoMemory as u64 / (1024 * 1024)),
            nvidia_uuid: None,
            drm_card: None,
            source: "dxgi".into(),
        });
    }
    out
}
