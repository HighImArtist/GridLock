//! GPU detection, telemetry, capabilities and tweaks for both vendors.
//!
//! | | Linux | Windows |
//! |---|---|---|
//! | NVIDIA | NVML (`libnvidia-ml.so.1`), `nvidia-smi` fallback | NVML (`System32\nvml.dll` only), `nvidia-smi` fallback |
//! | AMD | amdgpu sysfs + hwmon (`power_dpm_force_performance_level`, `pp_power_profile_mode`, `power1_cap`, overdrive detection) | DXGI detection only — no maintained ADLX binding, so tuning is reported as not supported |
//! | Intel / other | sysfs detection | DXGI detection |
//!
//! Everything here is read-only except through [`gridlock_core::Tweak`]s,
//! which only ever write via a platform `SystemIo`.

use serde::Serialize;
use std::path::{Path, PathBuf};

pub mod amd;
pub mod nvidia;
pub mod oc;
pub mod pci_ids;
mod sysfs;
#[cfg(windows)]
mod windows_dxgi;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl Vendor {
    pub fn from_pci(id: u16) -> Vendor {
        match id {
            0x10de => Vendor::Nvidia,
            0x1002 => Vendor::Amd,
            0x8086 => Vendor::Intel,
            _ => Vendor::Other,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Vendor::Nvidia => "NVIDIA",
            Vendor::Amd => "AMD",
            Vendor::Intel => "Intel",
            Vendor::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GpuInfo {
    pub vendor: Vendor,
    pub name: String,
    pub pci_slot: Option<String>,
    pub driver: Option<String>,
    pub driver_version: Option<String>,
    pub vram_total_mb: Option<u64>,
    /// NVML UUID (NVIDIA only).
    pub nvidia_uuid: Option<String>,
    /// sysfs DRM card, e.g. `card0` (Linux only).
    pub drm_card: Option<String>,
    /// Where the information came from: `nvml`, `nvidia-smi`, `sysfs`, `dxgi`.
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Telemetry {
    pub temp_c: Option<f32>,
    pub util_pct: Option<u32>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub core_mhz: Option<u32>,
    pub mem_mhz: Option<u32>,
    pub fan_pct: Option<u32>,
    /// Active clock limiters in plain words (`power cap`, `thermal`…).
    pub limiters: Vec<String>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "note", rename_all = "snake_case")]
pub enum Support {
    /// GridLock can change it (through a tweak, with snapshot + rollback).
    Available(String),
    /// Visible but GridLock won't change it (and why).
    ReadOnly(String),
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Capability {
    pub name: String,
    pub support: Support,
}

/// Where sysfs lives: `/` on a real system, a temp dir in tests and in the
/// simulation mode.
#[derive(Debug, Clone)]
pub struct SysRoot(pub PathBuf);

impl SysRoot {
    pub fn real() -> Self {
        SysRoot(PathBuf::from("/"))
    }
    pub fn join(&self, abs: &str) -> PathBuf {
        self.0.join(abs.trim_start_matches('/'))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Every GPU on the system, NVIDIA entries enriched by NVML (or nvidia-smi).
pub fn detect(root: &SysRoot) -> Vec<GpuInfo> {
    #[cfg(windows)]
    let mut gpus = {
        let _ = root;
        windows_dxgi::adapters()
    };
    #[cfg(not(windows))]
    let mut gpus = sysfs::drm_gpus(root);

    let nv = nvidia::detect();
    if let Ok(nv) = nv {
        for n in nv {
            // Merge by PCI slot when both sides know it, else by vendor order.
            let slot_match = gpus.iter_mut().find(|g| {
                g.vendor == Vendor::Nvidia
                    && g.nvidia_uuid.is_none()
                    && match (&g.pci_slot, &n.pci_slot) {
                        (Some(a), Some(b)) => sysfs::same_pci_slot(a, b),
                        _ => true,
                    }
            });
            match slot_match {
                Some(g) => {
                    g.name = n.name.clone();
                    g.driver_version = n.driver_version.clone();
                    g.vram_total_mb = n.vram_total_mb.or(g.vram_total_mb);
                    g.nvidia_uuid = n.nvidia_uuid.clone();
                    g.source = format!("{}+{}", g.source, n.source);
                }
                None => gpus.push(n),
            }
        }
    }
    gpus
}

/// Live numbers for one GPU, from the best source available.
pub fn telemetry(root: &SysRoot, gpu: &GpuInfo) -> Option<Telemetry> {
    match gpu.vendor {
        Vendor::Nvidia => gpu.nvidia_uuid.as_deref().and_then(|u| nvidia::telemetry(u).ok()),
        Vendor::Amd => gpu.drm_card.as_deref().and_then(|c| amd::telemetry(root, c)),
        _ => None,
    }
}

/// What GridLock can and can't do with this GPU, honestly.
pub fn capabilities(root: &SysRoot, gpu: &GpuInfo) -> Vec<Capability> {
    match gpu.vendor {
        Vendor::Nvidia => nvidia::capabilities(gpu.nvidia_uuid.as_deref()),
        Vendor::Amd => match gpu.drm_card.as_deref() {
            Some(card) => amd::capabilities(root, card),
            None => vec![Capability {
                name: "AMD tuning".into(),
                support: Support::Unsupported(
                    "On Windows AMD tuning needs AMD's ADLX SDK, which has no maintained Rust binding; GridLock shows the GPU but changes nothing on it.".into(),
                ),
            }],
        },
        _ => vec![Capability {
            name: "Tuning".into(),
            support: Support::Unsupported(format!("GridLock has no {} GPU levers.", gpu.vendor.label())),
        }],
    }
}

/// Tweaks for every GPU found (NVIDIA power limit, AMD sysfs levers).
pub fn tweaks(root: &SysRoot, gpus: &[GpuInfo]) -> Vec<Box<dyn gridlock_core::Tweak>> {
    let mut out: Vec<Box<dyn gridlock_core::Tweak>> = Vec::new();
    for g in gpus {
        match (g.vendor, &g.nvidia_uuid, &g.drm_card) {
            (Vendor::Nvidia, Some(uuid), _) => out.push(Box::new(nvidia::MaxPowerLimit::new(uuid, &g.name))),
            (Vendor::Amd, _, Some(card)) => out.extend(amd::tweaks(root, card, &g.name)),
            _ => {}
        }
    }
    out
}

/// Levers (tweaks with an argument) for every GPU found: NVIDIA clocks +
/// power limit and fan speed.
pub fn levers(gpus: &[GpuInfo]) -> Vec<Box<dyn gridlock_core::lever::Lever>> {
    let mut out: Vec<Box<dyn gridlock_core::lever::Lever>> = Vec::new();
    for g in gpus {
        if let (Vendor::Nvidia, Some(uuid)) = (g.vendor, &g.nvidia_uuid) {
            out.push(Box::new(oc::GpuOcLever::new(uuid, &g.name, g.vram_total_mb)));
            out.push(Box::new(oc::GpuFanLever::new(uuid, &g.name)));
        }
    }
    out
}

/// GPUs from sysfs only (no NVML) — what the simulation mode uses.
pub fn sysfs_gpus(root: &SysRoot) -> Vec<GpuInfo> {
    sysfs::drm_gpus(root)
}
