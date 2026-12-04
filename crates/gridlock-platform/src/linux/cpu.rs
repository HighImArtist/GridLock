//! CPU levers on Linux: the safe slice of the legacy Overclock Suite's CPU
//! tuning (turbo on/off + a maximum performance cap), the energy/performance
//! preference, and AMD's X3D cache/frequency preference on dual-CCD X3D parts.
//!
//! All of it is runtime sysfs state: a reboot puts the firmware defaults
//! back, Restore puts the captured originals back now. Multiplier and voltage
//! changes need firmware access and stay in the BIOS, as in the original.

use super::tweaks::{CPU_MANAGERS, cpufreq_policies, running};
use gridlock_core::lever::{Domain, Lever, parse_in_range};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{AttrFormat, Refusal, SystemIo, Target, Value};
use std::fs;
use std::path::{Path, PathBuf};

const INTEL_NO_TURBO: &str = "/sys/devices/system/cpu/intel_pstate/no_turbo";
const INTEL_MAX_PCT: &str = "/sys/devices/system/cpu/intel_pstate/max_perf_pct";
const INTEL_STATUS: &str = "/sys/devices/system/cpu/intel_pstate/status";
const CPUFREQ_BOOST: &str = "/sys/devices/system/cpu/cpufreq/boost";
const X3D_DRIVER: &str = "sys/bus/platform/drivers/amd_x3d_vcache";

fn attr(path: &str) -> Target {
    Target::KernelAttr { path: path.to_string(), format: AttrFormat::Plain }
}

fn read_text(io: &dyn SystemIo, t: &Target) -> Result<Option<String>, Refusal> {
    match io.read(t) {
        Ok(Some(Value::Text(s))) => Ok(Some(s.trim().to_string())),
        Ok(Some(v)) => Ok(Some(v.to_string())),
        Ok(None) => Ok(None),
        Err(e) => Err(Refusal::Unknown(e)),
    }
}

fn read_num(io: &dyn SystemIo, path: &str) -> Result<Option<i64>, Refusal> {
    match read_text(io, &attr(path))? {
        Some(s) => s.parse().map(Some).map_err(|_| Refusal::Unknown(format!("{path} is not a number"))),
        None => Ok(None),
    }
}

fn meta(id: &str, name: &str, desc: &str, tier: Tier) -> TweakMeta {
    TweakMeta::new(id, name, desc).category(Category::Power).tier(tier).privilege(Privilege::Admin).persistence(Persistence::UntilReboot)
}

/// Which knob controls turbo here.
enum BoostKnob {
    /// intel_pstate active/passive: `no_turbo` (1 = off) and `max_perf_pct`.
    Intel,
    /// acpi-cpufreq / amd-pstate passive: `cpufreq/boost` (1 = on) and
    /// `scaling_max_freq` per policy.
    Generic,
}

/// "boost:max" — turbo on (1) or off (0), maximum performance 50–100 %. The
/// Linux counterpart of the Windows boost mode + maximum processor state.
pub struct CpuTune {
    meta: TweakMeta,
    root: PathBuf,
}

impl CpuTune {
    fn knob(&self, io: &dyn SystemIo) -> Result<BoostKnob, Refusal> {
        let intel = read_text(io, &attr(INTEL_STATUS))?;
        if matches!(intel.as_deref(), Some("active") | Some("passive")) && read_num(io, INTEL_NO_TURBO)?.is_some() {
            return Ok(BoostKnob::Intel);
        }
        if read_num(io, CPUFREQ_BOOST)?.is_some() {
            return Ok(BoostKnob::Generic);
        }
        Err(Refusal::Unsupported("this CPU driver exposes no turbo switch (VM, or cpufreq disabled)".into()))
    }

    fn managers(&self) -> Result<(), Refusal> {
        // power-profiles-daemon leaves turbo and the perf cap alone; the
        // others rewrite them on their own schedule.
        let owners: Vec<String> = running(&self.root, &CPU_MANAGERS[1..]);
        if owners.is_empty() {
            Ok(())
        } else {
            Err(Refusal::Conflict(format!("{} manages CPU turbo here; change it there instead", owners.join(", "))))
        }
    }

    /// Current max as % of the hardware maximum.
    fn current_pct(&self, io: &dyn SystemIo, knob: &BoostKnob) -> Result<Option<i64>, Refusal> {
        match knob {
            BoostKnob::Intel => read_num(io, INTEL_MAX_PCT),
            BoostKnob::Generic => {
                let Some(p) = cpufreq_policies(&self.root).into_iter().next() else { return Ok(None) };
                let (Some(cur), Some(max)) =
                    (read_num(io, &format!("{p}/scaling_max_freq"))?, read_num(io, &format!("{p}/cpuinfo_max_freq"))?)
                else {
                    return Ok(None);
                };
                Ok((max > 0).then(|| (cur * 100 + max / 2) / max))
            }
        }
    }
}

impl Lever for CpuTune {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let knob = self.knob(io)?;
        Ok(Domain::Range { min: 50, max: 100, step: 5, unit: "%".into(), current: self.current_pct(io, &knob)?, default: Some(100) })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let (b, m) = arg.split_once(':').ok_or_else(|| Refusal::NotAllowed("expected boost:max".into()))?;
        let boost = parse_in_range(b, 0, 1, "")?;
        // Floor at 50 % so a typo can't make the PC crawl (legacy rule).
        let pct = parse_in_range(m, 50, 100, "%")?;
        self.managers()?;
        match self.knob(io)? {
            BoostKnob::Intel => Ok(vec![
                (attr(INTEL_NO_TURBO), Some(Value::text(if boost == 1 { "0" } else { "1" }))),
                (attr(INTEL_MAX_PCT), Some(Value::text(pct.to_string()))),
            ]),
            BoostKnob::Generic => {
                let mut v = vec![(attr(CPUFREQ_BOOST), Some(Value::text(boost.to_string())))];
                for p in cpufreq_policies(&self.root) {
                    let max = read_num(io, &format!("{p}/cpuinfo_max_freq"))?
                        .ok_or_else(|| Refusal::Unsupported(format!("{p} has no cpuinfo_max_freq")))?;
                    let min = read_num(io, &format!("{p}/cpuinfo_min_freq"))?.unwrap_or(0);
                    let want = (max * pct / 100).max(min);
                    v.push((attr(&format!("{p}/scaling_max_freq")), Some(Value::text(want.to_string()))));
                }
                Ok(v)
            }
        }
    }
}

/// Energy/performance preference `performance` on every policy (HWP/EPP).
pub struct EppPerformance {
    meta: TweakMeta,
    root: PathBuf,
}

impl Tweak for EppPerformance {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let owners = running(&self.root, &CPU_MANAGERS);
        if !owners.is_empty() {
            return Err(Refusal::Conflict(format!(
                "{} sets the energy preference here; use the power profile instead",
                owners.join(", ").replace("power-profiles-", "power-profiles-daemon")
            )));
        }
        let mut v = Vec::new();
        for p in cpufreq_policies(&self.root) {
            let avail = read_text(io, &attr(&format!("{p}/energy_performance_available_preferences")))?.unwrap_or_default();
            if !avail.split_whitespace().any(|a| a == "performance") {
                return Err(Refusal::Unsupported(
                    "this CPU driver has no energy/performance preference (needs HWP or amd-pstate active)".into(),
                ));
            }
            let gov = read_text(io, &attr(&format!("{p}/scaling_governor")))?.unwrap_or_default();
            if gov == "performance" {
                // The kernel pins EPP to performance under this governor and refuses writes.
                return Err(Refusal::Conflict("the performance governor is on, which already pins this to performance".into()));
            }
            v.push((attr(&format!("{p}/energy_performance_preference")), Some(Value::text("performance"))));
        }
        if v.is_empty() {
            return Err(Refusal::Unsupported("no cpufreq policies (VM or cpufreq disabled)".into()));
        }
        Ok(v)
    }
}

/// The amd_x3d_vcache device (dual-CCD Ryzen X3D only), as a sysfs path.
pub fn x3d_device(root: &Path) -> Option<String> {
    let rd = fs::read_dir(root.join(X3D_DRIVER)).ok()?;
    let mut v: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(':') && super::allow::attr_allowed(&format!("/{X3D_DRIVER}/{n}/amd_x3d_mode")))
        .collect();
    v.sort();
    v.into_iter().next().map(|n| format!("/{X3D_DRIVER}/{n}/amd_x3d_mode"))
}

/// Prefer the V-Cache CCD for new work (games) instead of the frequency CCD.
pub struct X3dCache {
    meta: TweakMeta,
    root: PathBuf,
}

impl Tweak for X3dCache {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let Some(path) = x3d_device(&self.root) else {
            return Err(Refusal::Unsupported(
                "no amd_x3d_vcache device: only dual-CCD Ryzen X3D CPUs (7900X3D/7950X3D/9900X3D/9950X3D) on kernel 6.13+ have it".into(),
            ));
        };
        read_text(io, &attr(&path))?.ok_or_else(|| Refusal::Unsupported("the X3D mode switch isn't readable".into()))?;
        Ok(vec![(attr(&path), Some(Value::text("cache")))])
    }
}

pub fn tweaks(root: &Path) -> Vec<Box<dyn Tweak>> {
    let r = root.to_path_buf();
    vec![
        Box::new(EppPerformance {
            meta: meta(
                "linux.cpu.epp-performance",
                "CPU energy preference: performance",
                "Tells the CPU's own power manager (HWP / amd-pstate) to favour speed over saving power on every core. Faster clock ramp-up in games, more power at idle. Refused while power-profiles-daemon, tuned, TLP or auto-cpufreq manage this. Resets on reboot.",
                Tier::Advanced,
            )
            .place("overclock", "cpu")
            .place("fps", "power"),
            root: r.clone(),
        }),
        Box::new(X3dCache {
            meta: meta(
                "linux.amd.x3d-cache",
                "X3D: prefer the V-Cache cores",
                "On dual-CCD Ryzen X3D processors the kernel can steer new work to the cores with the extra cache (best for most games) instead of the faster-clocked ones. Only shown as available on CPUs that have the switch. Resets on reboot.",
                Tier::Safe,
            )
            .place("amd", "cpu"),
            root: r,
        }),
    ]
}

pub fn levers(root: &Path) -> Vec<Box<dyn Lever>> {
    vec![Box::new(CpuTune {
        meta: meta(
            "linux.cpu.tune",
            "CPU performance tuning",
            "Turbo on or off and a maximum performance cap (50–100%) — the software-safe slice of CPU tuning. Multiplier and voltage need firmware access; set those in the BIOS instead. Resets on reboot.",
            Tier::Advanced,
        )
        .place("overclock", "cpu"),
        root: root.to_path_buf(),
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::io::LinuxIo;
    use gridlock_core::SnapshotStore;
    use gridlock_core::lever::WithArg;

    fn w(root: &Path, p: &str, s: &str) {
        let f = root.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, s).unwrap();
    }

    #[test]
    fn intel_tune_writes_no_turbo_and_cap_and_restores() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        w(r, "sys/devices/system/cpu/intel_pstate/status", "active\n");
        w(r, "sys/devices/system/cpu/intel_pstate/no_turbo", "0\n");
        w(r, "sys/devices/system/cpu/intel_pstate/max_perf_pct", "100\n");
        fs::create_dir_all(r.join("proc")).unwrap();
        let io = LinuxIo::simulated(r);
        let store = SnapshotStore::open(r.join("snap.json"));
        let lv = levers(r);
        let l = lv[0].as_ref();
        assert!(matches!(l.domain(&io), Ok(Domain::Range { current: Some(100), .. })));
        assert!(l.desired_for(&io, "1:40").is_err());
        assert!(l.desired_for(&io, "2:80").is_err());
        let tw = WithArg { lever: l, arg: "0:80".into() };
        tw.apply(&io, &store).unwrap();
        assert_eq!(fs::read_to_string(r.join("sys/devices/system/cpu/intel_pstate/no_turbo")).unwrap().trim(), "1");
        assert_eq!(fs::read_to_string(r.join("sys/devices/system/cpu/intel_pstate/max_perf_pct")).unwrap().trim(), "80");
        gridlock_core::engine::rollback_tweak("linux.cpu.tune", &io, &store).unwrap();
        assert_eq!(fs::read_to_string(r.join("sys/devices/system/cpu/intel_pstate/no_turbo")).unwrap().trim(), "0");
        assert_eq!(fs::read_to_string(r.join("sys/devices/system/cpu/intel_pstate/max_perf_pct")).unwrap().trim(), "100");
    }

    #[test]
    fn x3d_switch_is_unsupported_without_the_driver() {
        let t = tempfile::tempdir().unwrap();
        let io = LinuxIo::simulated(t.path());
        let tw = tweaks(t.path());
        assert!(matches!(tw[1].desired(&io), Err(Refusal::Unsupported(_))));
        w(t.path(), "sys/bus/platform/drivers/amd_x3d_vcache/AMDI0101:00/amd_x3d_mode", "frequency\n");
        assert_eq!(tw[1].desired(&io).unwrap()[0].1, Some(Value::text("cache")));
    }
}
