//! NVIDIA through NVML, with a single batched `nvidia-smi` query as fallback.
//!
//! NVML is loaded once, from a fixed location only — `libnvidia-ml.so.1` via
//! the system loader on Linux, `%SystemRoot%\System32\nvml.dll` by absolute
//! path on Windows (never the working directory or PATH, so a planted DLL
//! can't hijack it; the legacy app had the same rule). `nvidia-smi` is also
//! only run from absolute system paths.

use crate::{Capability, GpuInfo, Support, Telemetry, Vendor};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};
use nvml_wrapper::Nvml;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use std::ffi::OsString;
use std::process::Command;
use std::sync::OnceLock;

static NVML: OnceLock<Result<Nvml, String>> = OnceLock::new();

/// `C:\Windows\System32` from the OS, not `%SystemRoot%`: the environment is
/// user-steerable (HKCU\Environment) and the elevated helper loads NVML too.
#[cfg(windows)]
fn system32() -> std::path::PathBuf {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer outlives the call; the return value is the length written.
    let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n > 0 && n < buf.len() {
        std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]))
    } else {
        std::path::PathBuf::from("C:\\Windows\\System32")
    }
}

fn lib_path() -> OsString {
    #[cfg(windows)]
    {
        system32().join("nvml.dll").into_os_string()
    }
    #[cfg(not(windows))]
    {
        OsString::from("libnvidia-ml.so.1")
    }
}

/// The process-wide NVML handle, or why it isn't available.
pub fn nvml() -> Result<&'static Nvml, String> {
    NVML.get_or_init(|| {
        let path = lib_path();
        Nvml::builder().lib_path(&path).init().map_err(|e| format!("NVML unavailable: {e}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

fn smi_path() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let candidates: Vec<std::path::PathBuf> = vec![system32().join("nvidia-smi.exe")];
    #[cfg(not(windows))]
    let candidates: Vec<std::path::PathBuf> = vec!["/usr/bin/nvidia-smi".into(), "/bin/nvidia-smi".into()];
    candidates.into_iter().find(|p| p.is_file())
}

const SMI_FIELDS: &str = "name,uuid,driver_version,pci.bus_id,memory.total,memory.used,temperature.gpu,utilization.gpu,power.draw,power.limit,clocks.gr,clocks.mem,fan.speed";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SmiRow {
    pub name: String,
    pub uuid: String,
    pub driver: String,
    pub bus: String,
    pub t: Telemetry,
}

pub(crate) fn parse_smi(csv: &str) -> Vec<SmiRow> {
    let num = |s: &str| s.trim().parse::<f32>().ok();
    csv.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            if f.len() < 13 || f[0].is_empty() {
                return None;
            }
            Some(SmiRow {
                name: f[0].to_string(),
                uuid: f[1].to_string(),
                driver: f[2].to_string(),
                bus: f[3].to_string(),
                t: Telemetry {
                    vram_total_mb: num(f[4]).map(|v| v as u64),
                    vram_used_mb: num(f[5]).map(|v| v as u64),
                    temp_c: num(f[6]),
                    util_pct: num(f[7]).map(|v| v as u32),
                    power_w: num(f[8]),
                    power_limit_w: num(f[9]),
                    core_mhz: num(f[10]).map(|v| v as u32),
                    mem_mhz: num(f[11]).map(|v| v as u32),
                    fan_pct: num(f[12]).map(|v| v as u32),
                    limiters: Vec::new(),
                    source: "nvidia-smi".into(),
                },
            })
        })
        .collect()
}

fn smi_query() -> Result<Vec<SmiRow>, String> {
    let exe = smi_path().ok_or("nvidia-smi not found")?;
    let mut c = Command::new(exe);
    c.arg(format!("--query-gpu={SMI_FIELDS}")).arg("--format=csv,noheader,nounits");
    #[cfg(windows)]
    {
        // No console window (the Windows helper has none to share).
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().map_err(|e| format!("nvidia-smi failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("nvidia-smi exited with {}", out.status));
    }
    Ok(parse_smi(&String::from_utf8_lossy(&out.stdout)))
}

/// NVIDIA GPUs. `Err` only when neither NVML nor nvidia-smi is usable
/// (normal on a machine without an NVIDIA driver).
pub fn detect() -> Result<Vec<GpuInfo>, String> {
    match nvml() {
        Ok(n) => {
            let driver = n.sys_driver_version().ok();
            let count = n.device_count().map_err(|e| e.to_string())?;
            let mut v = Vec::new();
            for i in 0..count {
                let Ok(d) = n.device_by_index(i) else { continue };
                v.push(GpuInfo {
                    vendor: Vendor::Nvidia,
                    name: d.name().unwrap_or_else(|_| "NVIDIA GPU".into()),
                    pci_slot: d.pci_info().ok().map(|p| p.bus_id),
                    driver: Some("nvidia".into()),
                    driver_version: driver.clone(),
                    vram_total_mb: d.memory_info().ok().map(|m| m.total / (1024 * 1024)),
                    nvidia_uuid: d.uuid().ok(),
                    drm_card: None,
                    source: "nvml".into(),
                });
            }
            Ok(v)
        }
        Err(nvml_err) => {
            let rows = smi_query().map_err(|e| format!("{nvml_err}; {e}"))?;
            Ok(rows
                .into_iter()
                .map(|r| GpuInfo {
                    vendor: Vendor::Nvidia,
                    name: r.name,
                    pci_slot: Some(r.bus),
                    driver: Some("nvidia".into()),
                    driver_version: Some(r.driver),
                    vram_total_mb: r.t.vram_total_mb,
                    nvidia_uuid: Some(r.uuid),
                    drm_card: None,
                    source: "nvidia-smi".into(),
                })
                .collect())
        }
    }
}

pub(crate) fn limiters(r: ThrottleReasons) -> Vec<String> {
    let mut v = Vec::new();
    if r.contains(ThrottleReasons::SW_POWER_CAP) {
        v.push("power cap".into());
    }
    if r.contains(ThrottleReasons::SW_THERMAL_SLOWDOWN) || r.contains(ThrottleReasons::HW_SLOWDOWN) {
        v.push("thermal / hardware slowdown".into());
    }
    if r.contains(ThrottleReasons::SYNC_BOOST) {
        v.push("sync boost".into());
    }
    if r.contains(ThrottleReasons::APPLICATIONS_CLOCKS_SETTING) {
        v.push("clock setting".into());
    }
    v
}

pub fn telemetry(uuid: &str) -> Result<Telemetry, String> {
    if let Ok(n) = nvml() {
        let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
        let mem = d.memory_info().ok();
        return Ok(Telemetry {
            temp_c: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
            util_pct: d.utilization_rates().ok().map(|u| u.gpu),
            vram_used_mb: mem.as_ref().map(|m| m.used / (1024 * 1024)),
            vram_total_mb: mem.as_ref().map(|m| m.total / (1024 * 1024)),
            power_w: d.power_usage().ok().map(|mw| mw as f32 / 1000.0),
            power_limit_w: d.enforced_power_limit().ok().map(|mw| mw as f32 / 1000.0),
            core_mhz: d.clock_info(Clock::Graphics).ok(),
            mem_mhz: d.clock_info(Clock::Memory).ok(),
            fan_pct: d.fan_speed(0).ok(),
            limiters: d.current_throttle_reasons().map(limiters).unwrap_or_default(),
            source: "nvml".into(),
        });
    }
    smi_query()?.into_iter().find(|r| r.uuid == uuid).map(|r| r.t).ok_or_else(|| "GPU not found".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerLimit {
    pub current_mw: u32,
    pub default_mw: Option<u32>,
    pub min_mw: u32,
    pub max_mw: u32,
}

pub fn power_limit(uuid: &str) -> Result<PowerLimit, String> {
    let n = nvml()?;
    let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    let c = d.power_management_limit_constraints().map_err(|e| format!("power limit range unavailable: {e}"))?;
    Ok(PowerLimit {
        current_mw: d.power_management_limit().map_err(|e| e.to_string())?,
        default_mw: d.power_management_limit_default().ok(),
        min_mw: c.min_limit,
        max_mw: c.max_limit,
    })
}

/// Write the board power limit. Needs root / Administrator; only the platform
/// IO calls this, after the engine has captured the original. Refuses values
/// outside the range the driver reports.
pub fn set_power_limit(uuid: &str, mw: u32) -> Result<(), String> {
    let n = nvml()?;
    let mut d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    let c = d.power_management_limit_constraints().map_err(|e| e.to_string())?;
    if mw < c.min_limit || mw > c.max_limit {
        return Err(format!("{mw} mW is outside the board's {}–{} mW range", c.min_limit, c.max_limit));
    }
    d.set_power_management_limit(mw).map_err(|e| e.to_string())
}

pub fn capabilities(uuid: Option<&str>) -> Vec<Capability> {
    let mut v = Vec::new();
    let pl = match (uuid, nvml()) {
        (_, Err(e)) => Support::ReadOnly(format!("{e} — telemetry only via nvidia-smi")),
        (None, _) => Support::Unsupported("GPU has no NVML UUID".into()),
        (Some(u), Ok(_)) => match power_limit(u) {
            Ok(p) if p.max_mw > p.min_mw => Support::Available(format!(
                "{:.0} W now, range {:.0}–{:.0} W",
                p.current_mw as f32 / 1000.0,
                p.min_mw as f32 / 1000.0,
                p.max_mw as f32 / 1000.0
            )),
            Ok(p) => Support::ReadOnly(format!("fixed at {:.0} W by the board", p.current_mw as f32 / 1000.0)),
            Err(e) => Support::Unsupported(e),
        },
    };
    v.push(Capability { name: "Power limit".into(), support: pl });
    let dev = uuid.and_then(|u| nvml().ok().and_then(|n| n.device_by_uuid(u).ok()));
    v.push(Capability {
        name: "Clock offsets".into(),
        support: match dev.as_ref().map(|d| d.gpc_clock_vf_offset()) {
            Some(Ok(o)) => Support::Available(format!("core offset {o:+} MHz now; Overclock Suite (clamped, no voltage)")),
            Some(Err(e)) => Support::Unsupported(format!("the driver doesn't offer clock offsets here: {e}")),
            None => Support::Unsupported("NVML unavailable".into()),
        },
    });
    v.push(Capability {
        name: "Fan control".into(),
        support: match dev.as_ref().map(|d| d.num_fans()) {
            Some(Ok(n)) if n > 0 => Support::Available(format!("{n} fan(s); fixed speed ≥ 30% or the driver's curve")),
            Some(_) => Support::Unsupported("no controllable fans reported".into()),
            None => Support::Unsupported("NVML unavailable".into()),
        },
    });
    v.push(Capability {
        name: "Driver profile settings (low latency, V-Sync…)".into(),
        support: if cfg!(windows) {
            Support::Available("NVIDIA control panel settings through NVAPI (Control panel tab)".into())
        } else {
            Support::Unsupported("no Linux equivalent: the Linux driver has no global profile API (use per-game __GL_* variables)".into())
        },
    });
    v
}

/// Raise the board power limit to the maximum the driver allows.
pub struct MaxPowerLimit {
    meta: TweakMeta,
    uuid: String,
}

impl MaxPowerLimit {
    pub fn new(uuid: &str, gpu_name: &str) -> Self {
        MaxPowerLimit {
            meta: TweakMeta::new(
                format!("gpu.nvidia.power-max.{}", short_id(uuid)),
                format!("{gpu_name}: maximum power limit"),
                "Lets the card draw the most power its board allows, so it holds boost clocks longer under load. More heat, more fan noise. Resets on reboot.",
            )
            .category(Category::Gpu)
            .tier(Tier::Caution)
            .privilege(Privilege::Admin)
            .persistence(Persistence::UntilReboot)
            .place("nvidia", "perf_gpu")
            .place("overclock", "gpu"),
            uuid: uuid.to_string(),
        }
    }
}

/// A tweak id fragment from a UUID: protocol-safe characters only.
pub(crate) fn short_id(uuid: &str) -> String {
    uuid.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect::<String>().to_ascii_lowercase()
}

impl Tweak for MaxPowerLimit {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, _io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let p = power_limit(&self.uuid).map_err(Refusal::Unknown)?;
        if p.max_mw <= p.min_mw {
            return Err(Refusal::Unsupported("the board's power limit is fixed".into()));
        }
        Ok(vec![(Target::NvidiaPowerLimit { uuid: self.uuid.clone() }, Some(Value::U32(p.max_mw)))])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_smi_csv() {
        let csv = "NVIDIA GeForce RTX 5060 Ti, GPU-abc, 620.73.04, 00000000:01:00.0, 16311, 1200, 41, 3, 15.20, 180.00, 210, 405, 0\n";
        let r = parse_smi(csv);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "NVIDIA GeForce RTX 5060 Ti");
        assert_eq!(r[0].t.vram_total_mb, Some(16311));
        assert_eq!(r[0].t.power_limit_w, Some(180.0));
        assert_eq!(r[0].t.fan_pct, Some(0));
    }

    #[test]
    fn smi_not_supported_fields_are_none() {
        let csv = "GPU, GPU-x, 1, 0:1:0.0, 8192, [N/A], [N/A], 0, [N/A], [N/A], 0, 0, [N/A]\n";
        let r = parse_smi(csv);
        assert_eq!(r[0].t.temp_c, None);
        assert_eq!(r[0].t.power_w, None);
    }

    #[test]
    fn tweak_ids_are_protocol_safe() {
        let t = MaxPowerLimit::new("GPU-1a2b3c4d-5e6f-7a8b-9c0d-112233445566", "X");
        assert!(gridlock_core::protocol::valid_id(&t.meta().id), "{}", t.meta().id);
    }
}
