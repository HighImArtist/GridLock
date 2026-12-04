//! Overclock Suite (ported from the legacy `precision.rs` / `get_oc_limits` /
//! `oc_profiles` / `nvapi.rs` fan control): hardware-scanned, clamped GPU
//! profiles. NVIDIA only, through NVML — the same calls on Linux and Windows.
//!
//! Safety envelope (unchanged from the legacy app):
//! * Core / memory offsets stay inside `[-cap/2, +cap]`, where `cap` is a
//!   conservative per-GPU-class number well below enthusiast extremes. The
//!   driver additionally rejects anything the silicon can't take.
//! * The power limit stays inside the range the board reports.
//! * **No voltage**, by design: NVIDIA exposes no public voltage interface
//!   and vcore tools ship kernel drivers that anti-cheats block.
//! * Fan speed is never set below 30 % and "auto" always restores the
//!   driver's own curve.
//!
//! Every change is a lever (`gridlock_core::lever`), so it goes through the
//! engine: original captured first, read back, undone on failure, restored by
//! id from Restore Points.

use crate::nvidia::{self, short_id};
use gridlock_core::lever::{Domain, Lever, parse_in_range};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};
use serde::Serialize;

/// The conservative offset envelope (MHz) by GPU class, from the legacy
/// `get_oc_limits`. Unknown models fall back to VRAM tiers.
pub fn offset_caps(name: &str, vram_gb: u64) -> (i64, i64) {
    let lc = name.to_lowercase();
    let any = |xs: &[&str]| xs.iter().any(|x| lc.contains(x));
    if any(&["5090", "5080", "4090", "4080", "3090", "3080"]) {
        (200, 1000)
    } else if any(&["5070", "4070", "3070", "5060 ti", "4060 ti", "3060 ti"]) {
        (180, 800)
    } else if any(&["5060", "4060", "3060", "5050", "4050", "3050"]) {
        (150, 600)
    } else {
        match vram_gb {
            v if v >= 16 => (180, 800),
            v if v >= 10 => (150, 600),
            v if v >= 6 => (120, 500),
            _ => (80, 300),
        }
    }
}

/// Everything the Overclock Suite shows for one NVIDIA GPU, read-only.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OcLimits {
    pub uuid: String,
    pub name: String,
    pub core_cap: i64,
    pub mem_cap: i64,
    pub core_now: Option<i64>,
    pub mem_now: Option<i64>,
    pub power_min_w: u32,
    pub power_max_w: u32,
    pub power_now_w: u32,
    pub power_default_w: Option<u32>,
    pub fans: u32,
    pub fan_min_pct: u32,
    pub fan_max_pct: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OcProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub core: i64,
    pub mem: i64,
    pub power_w: u32,
}

/// The three hardware-derived profiles of the legacy app. Every number comes
/// from `limits`, so "Performance" can never ask for a damaging value.
pub fn profiles(l: &OcLimits) -> Vec<OcProfile> {
    let silent = ((l.power_max_w as f64 * 0.65).round() as u32).max(l.power_min_w.max(1)).min(l.power_max_w);
    vec![
        OcProfile {
            id: "silent",
            name: "Silent",
            desc: "Caps power for a cooler, quieter card. Stock clocks, lower limit — best for light loads and heat-sensitive rigs.",
            core: 0,
            mem: 0,
            power_w: silent,
        },
        OcProfile {
            id: "balanced",
            name: "Balanced",
            desc: "Stock clocks at the board's default power limit. The safe default — exactly what the GPU ships with.",
            core: 0,
            mem: 0,
            power_w: l.power_default_w.unwrap_or(l.power_now_w).clamp(l.power_min_w, l.power_max_w),
        },
        OcProfile {
            id: "performance",
            name: "Performance",
            desc: "Max power limit with conservative core/memory clock offsets — extra FPS while staying inside the safe envelope (no voltage changes).",
            core: l.core_cap / 2,
            mem: l.mem_cap / 2,
            power_w: l.power_max_w,
        },
    ]
}

pub fn limits(uuid: &str, name: &str, vram_mb: Option<u64>) -> Result<OcLimits, String> {
    let p = nvidia::power_limit(uuid)?;
    let (core_cap, mem_cap) = offset_caps(name, vram_mb.unwrap_or(0) / 1024);
    let n = nvidia::nvml()?;
    let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    let (fmin, fmax) = d.min_max_fan_speed().unwrap_or((30, 100));
    Ok(OcLimits {
        uuid: uuid.to_string(),
        name: name.to_string(),
        core_cap,
        mem_cap,
        core_now: d.gpc_clock_vf_offset().ok().map(i64::from),
        mem_now: d.mem_clock_vf_offset().ok().map(i64::from),
        power_min_w: p.min_mw / 1000,
        power_max_w: p.max_mw / 1000,
        power_now_w: p.current_mw / 1000,
        power_default_w: p.default_mw.map(|v| v / 1000),
        fans: d.num_fans().unwrap_or(0),
        fan_min_pct: fmin.max(FAN_FLOOR),
        fan_max_pct: fmax.min(100),
    })
}

/// Fan speed is never set below this, whatever the board allows.
pub const FAN_FLOOR: u32 = 30;

/// Clamp-checked argument for a profile: `core:mem:power_w`.
pub fn parse_profile_arg(arg: &str, l: &OcLimits) -> Result<(i64, i64, u32), Refusal> {
    let parts: Vec<&str> = arg.split(':').collect();
    if parts.len() != 3 {
        return Err(Refusal::NotAllowed("expected core:memory:power".into()));
    }
    let core = parse_in_range(parts[0], -(l.core_cap / 2), l.core_cap, "MHz")?;
    let mem = parse_in_range(parts[1], -(l.mem_cap / 2), l.mem_cap, "MHz")?;
    let pw = parse_in_range(parts[2], l.power_min_w as i64, l.power_max_w as i64, "W")? as u32;
    Ok((core, mem, pw))
}

/// The suffix of this GPU's lever ids (`gpu.nvidia.oc.<suffix>`).
pub fn lever_suffix(uuid: &str) -> String {
    short_id(uuid)
}

fn oc_meta(id: String, name: String, desc: &str) -> TweakMeta {
    TweakMeta::new(id, name, desc)
        .category(Category::Gpu)
        .tier(Tier::Caution)
        .privilege(Privilege::Admin)
        .persistence(Persistence::UntilReboot)
        .place("overclock", "gpu")
}

/// Core offset + memory offset + power limit in one change (a profile, or the
/// precision sliders). One restore point for all three.
pub struct GpuOcLever {
    meta: TweakMeta,
    uuid: String,
    name: String,
    vram_mb: Option<u64>,
}

impl GpuOcLever {
    pub fn new(uuid: &str, name: &str, vram_mb: Option<u64>) -> Self {
        GpuOcLever {
            meta: oc_meta(
                format!("gpu.nvidia.oc.{}", short_id(uuid)),
                format!("{name}: clocks and power limit"),
                "Core and memory clock offsets plus the board power limit, clamped to a conservative envelope for this GPU class. No voltage changes. Resets on reboot (the driver forgets offsets); Restore puts the previous values back now.",
            ),
            uuid: uuid.to_string(),
            name: name.to_string(),
            vram_mb,
        }
    }
}

impl Lever for GpuOcLever {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, _io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let l = limits(&self.uuid, &self.name, self.vram_mb).map_err(Refusal::Unsupported)?;
        Ok(Domain::Range {
            min: l.power_min_w as i64,
            max: l.power_max_w as i64,
            step: 1,
            unit: "W".into(),
            current: Some(l.power_now_w as i64),
            default: l.power_default_w.map(i64::from),
        })
    }
    fn desired_for(&self, _io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let l = limits(&self.uuid, &self.name, self.vram_mb).map_err(Refusal::Unknown)?;
        let (core, mem, pw) = parse_profile_arg(arg, &l)?;
        let u = self.uuid.clone();
        Ok(vec![
            (Target::NvidiaPowerLimit { uuid: u.clone() }, Some(Value::U32(pw * 1000))),
            (Target::NvidiaClockOffset { uuid: u.clone(), domain: "gpc".into() }, Some(Value::text(core.to_string()))),
            (Target::NvidiaClockOffset { uuid: u, domain: "mem".into() }, Some(Value::text(mem.to_string()))),
        ])
    }
}

/// Manual fan speed for every fan of one GPU (`auto` hands control back).
pub struct GpuFanLever {
    meta: TweakMeta,
    uuid: String,
}

impl GpuFanLever {
    pub fn new(uuid: &str, name: &str) -> Self {
        GpuFanLever {
            meta: oc_meta(
                format!("gpu.nvidia.fan.{}", short_id(uuid)),
                format!("{name}: fixed fan speed"),
                "Holds every fan at one speed (never below 30%). Restore — or a reboot — hands the fans back to the driver's automatic curve.",
            ),
            uuid: uuid.to_string(),
        }
    }
}

impl Lever for GpuFanLever {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, _io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let n = nvidia::nvml().map_err(Refusal::Unsupported)?;
        let d = n.device_by_uuid(self.uuid.as_str()).map_err(|e| Refusal::Unsupported(e.to_string()))?;
        if d.num_fans().unwrap_or(0) == 0 {
            return Err(Refusal::Unsupported("this GPU reports no controllable fans".into()));
        }
        let (min, max) = d.min_max_fan_speed().unwrap_or((30, 100));
        Ok(Domain::Range {
            min: min.max(FAN_FLOOR) as i64,
            max: max.min(100) as i64,
            step: 1,
            unit: "%".into(),
            current: d.fan_speed(0).ok().map(i64::from),
            default: None,
        })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let n = nvidia::nvml().map_err(Refusal::Unknown)?;
        let d = n.device_by_uuid(self.uuid.as_str()).map_err(|e| Refusal::Unknown(e.to_string()))?;
        let fans = d.num_fans().map_err(|e| Refusal::Unsupported(e.to_string()))?;
        if fans == 0 {
            return Err(Refusal::Unsupported("this GPU reports no controllable fans".into()));
        }
        let want = if arg == "auto" {
            "auto".to_string()
        } else {
            let (min, max) = d.min_max_fan_speed().unwrap_or((30, 100));
            parse_in_range(arg, min.max(FAN_FLOOR) as i64, max.min(100) as i64, "%")?.to_string()
        };
        let _ = io;
        Ok((0..fans).map(|f| (Target::NvidiaFan { uuid: self.uuid.clone(), fan: f }, Some(Value::text(want.clone())))).collect())
    }
}

// ── NVML IO for the targets above (the platform IO calls these) ──

pub fn read_offset(uuid: &str, domain: &str) -> Result<Option<Value>, String> {
    let n = nvidia::nvml()?;
    let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    let v = match domain {
        "gpc" => d.gpc_clock_vf_offset(),
        "mem" => d.mem_clock_vf_offset(),
        _ => return Err(format!("unknown clock domain {domain}")),
    };
    v.map(|o| Some(Value::text(o.to_string()))).map_err(|e| format!("clock offsets unavailable: {e}"))
}

pub fn write_offset(uuid: &str, domain: &str, mhz: &str) -> Result<(), String> {
    let v: i32 = mhz.parse().map_err(|_| format!("invalid offset {mhz:?}"))?;
    // A last hard bound independent of the lever: nothing past ±1000 MHz core
    // / +2000 MHz memory ever reaches the driver.
    let ok = match domain {
        "gpc" => (-500..=1000).contains(&v),
        "mem" => (-1000..=2000).contains(&v),
        _ => false,
    };
    if !ok {
        return Err(format!("{v} MHz {domain} offset is outside GridLock's hard limits"));
    }
    let n = nvidia::nvml()?;
    let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    match domain {
        "gpc" => d.set_gpc_clock_vf_offset(v),
        _ => d.set_mem_clock_vf_offset(v),
    }
    .map_err(|e| e.to_string())
}

/// `auto` when the driver controls the fan, else the target percentage.
pub fn read_fan(uuid: &str, fan: u32) -> Result<Option<Value>, String> {
    use nvml_wrapper::enums::device::FanControlPolicy;
    let n = nvidia::nvml()?;
    let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    match d.fan_control_policy(fan) {
        Ok(FanControlPolicy::TemperatureContinousSw) => Ok(Some(Value::text("auto"))),
        Ok(FanControlPolicy::Manual) => d.fan_speed(fan).map(|s| Some(Value::text(s.to_string()))).map_err(|e| e.to_string()),
        Err(e) => Err(format!("fan control policy unavailable: {e}")),
    }
}

pub fn write_fan(uuid: &str, fan: u32, want: &str) -> Result<(), String> {
    let n = nvidia::nvml()?;
    let mut d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    if want == "auto" {
        return d.set_default_fan_speed(fan).map_err(|e| e.to_string());
    }
    let pct: u32 = want.parse().map_err(|_| format!("invalid fan speed {want:?}"))?;
    if !(FAN_FLOOR..=100).contains(&pct) {
        return Err(format!("{pct}% is outside {FAN_FLOOR}–100%"));
    }
    d.set_fan_speed(fan, pct).map_err(|e| e.to_string())
}

/// Throttle status for the Overclock Suite ("what is holding clocks back").
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Throttle {
    pub pstate: Option<String>,
    pub reasons: Vec<String>,
}

pub fn throttle(uuid: &str) -> Result<Throttle, String> {
    let n = nvidia::nvml()?;
    let d = n.device_by_uuid(uuid).map_err(|e| e.to_string())?;
    Ok(Throttle {
        pstate: d.performance_state().ok().map(|p| format!("{p:?}")),
        reasons: d.current_throttle_reasons().map(nvidia::limiters).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l() -> OcLimits {
        OcLimits {
            uuid: "GPU-x".into(),
            name: "NVIDIA GeForce RTX 5060 Ti".into(),
            core_cap: 180,
            mem_cap: 800,
            core_now: Some(0),
            mem_now: Some(0),
            power_min_w: 150,
            power_max_w: 198,
            power_now_w: 180,
            power_default_w: Some(180),
            fans: 2,
            fan_min_pct: 30,
            fan_max_pct: 100,
        }
    }

    #[test]
    fn caps_by_class_and_vram() {
        assert_eq!(offset_caps("NVIDIA GeForce RTX 4090", 24), (200, 1000));
        assert_eq!(offset_caps("NVIDIA GeForce RTX 5060 Ti", 16), (180, 800));
        assert_eq!(offset_caps("NVIDIA GeForce RTX 3060", 12), (150, 600));
        assert_eq!(offset_caps("Quadro X", 4), (80, 300));
    }

    #[test]
    fn profiles_stay_in_the_envelope() {
        let l = l();
        for p in profiles(&l) {
            assert!(p.core >= -(l.core_cap / 2) && p.core <= l.core_cap, "{p:?}");
            assert!(p.mem >= -(l.mem_cap / 2) && p.mem <= l.mem_cap, "{p:?}");
            assert!((l.power_min_w..=l.power_max_w).contains(&p.power_w), "{p:?}");
            let arg = format!("{}:{}:{}", p.core, p.mem, p.power_w);
            assert!(gridlock_core::protocol::valid_arg(&arg));
            assert_eq!(parse_profile_arg(&arg, &l).unwrap(), (p.core, p.mem, p.power_w));
        }
        assert_eq!(profiles(&l)[0].power_w, 150); // 65% of 198 = 129 → raised to the board minimum
    }

    #[test]
    fn out_of_envelope_is_refused_not_clamped() {
        let l = l();
        assert!(parse_profile_arg("181:0:180", &l).is_err());
        assert!(parse_profile_arg("-91:0:180", &l).is_err());
        assert!(parse_profile_arg("0:801:180", &l).is_err());
        assert!(parse_profile_arg("0:0:199", &l).is_err());
        assert!(parse_profile_arg("0:0", &l).is_err());
        assert!(parse_profile_arg("-90:-400:150", &l).is_ok());
    }
}
