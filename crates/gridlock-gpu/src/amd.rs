//! AMD Radeon on Linux through the amdgpu sysfs / hwmon interface.
//!
//! Levers (all runtime-only — a reboot resets them):
//! * `power_dpm_force_performance_level` → `high` (keep clocks up),
//! * `pp_power_profile_mode` → `3D_FULL_SCREEN`,
//! * hwmon `power1_cap` → `power1_cap_max`.
//!
//! Overdrive (`pp_od_clk_voltage`) is detected and reported, never written:
//! it needs the `amdgpu.ppfeaturemask` kernel parameter, and GridLock does
//! not change kernel parameters.

use crate::sysfs::read_trim;
use crate::{Capability, Support, SysRoot, Telemetry};
use gridlock_core::target::parse_profile_table;
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{AttrFormat, Refusal, SystemIo, Target, Value};
use std::fs;

/// `PP_OVERDRIVE_MASK` in amdgpu's `ppfeaturemask`.
const OVERDRIVE_BIT: u64 = 0x4000;

pub fn dev(card: &str) -> String {
    format!("/sys/class/drm/{card}/device")
}

/// The card's hwmon directory (absolute, un-rooted).
pub fn hwmon(root: &SysRoot, card: &str) -> Option<String> {
    let base = format!("{}/hwmon", dev(card));
    let mut names: Vec<String> = fs::read_dir(root.join(&base))
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("hwmon"))
        .collect();
    names.sort();
    names.first().map(|n| format!("{base}/{n}"))
}

fn num(root: &SysRoot, abs: &str) -> Option<f64> {
    read_trim(root, abs).and_then(|s| s.parse::<f64>().ok())
}

pub fn telemetry(root: &SysRoot, card: &str) -> Option<Telemetry> {
    let d = dev(card);
    let h = hwmon(root, card);
    let hw = |f: &str| h.as_ref().and_then(|h| num(root, &format!("{h}/{f}")));
    let fan_pct = match (hw("pwm1"), hw("pwm1_max")) {
        (Some(p), Some(m)) if m > 0.0 => Some((p / m * 100.0).round() as u32),
        (Some(p), None) => Some((p / 255.0 * 100.0).round() as u32),
        _ => None,
    };
    let t = Telemetry {
        temp_c: hw("temp1_input").map(|m| (m / 1000.0) as f32),
        util_pct: num(root, &format!("{d}/gpu_busy_percent")).map(|v| v as u32),
        vram_used_mb: num(root, &format!("{d}/mem_info_vram_used")).map(|b| (b / 1048576.0) as u64),
        vram_total_mb: num(root, &format!("{d}/mem_info_vram_total")).map(|b| (b / 1048576.0) as u64),
        power_w: hw("power1_average").or_else(|| hw("power1_input")).map(|uw| (uw / 1e6) as f32),
        power_limit_w: hw("power1_cap").map(|uw| (uw / 1e6) as f32),
        core_mhz: hw("freq1_input").map(|hz| (hz / 1e6) as u32),
        mem_mhz: hw("freq2_input").map(|hz| (hz / 1e6) as u32),
        fan_pct,
        limiters: Vec::new(),
        source: "sysfs".into(),
    };
    Some(t)
}

pub fn overdrive_enabled(root: &SysRoot) -> Option<bool> {
    let mask = read_trim(root, "/sys/module/amdgpu/parameters/ppfeaturemask")?;
    let v = u64::from_str_radix(mask.trim_start_matches("0x"), 16).ok()?;
    Some(v & OVERDRIVE_BIT != 0)
}

pub fn capabilities(root: &SysRoot, card: &str) -> Vec<Capability> {
    let d = dev(card);
    let has = |f: &str| root.join(&format!("{d}/{f}")).exists();
    let mut v = Vec::new();
    let cap = |name: &str, s: Support| Capability { name: name.into(), support: s };
    v.push(cap(
        "Performance level",
        if has("power_dpm_force_performance_level") {
            Support::Available(read_trim(root, &format!("{d}/power_dpm_force_performance_level")).unwrap_or_default())
        } else {
            Support::Unsupported("power_dpm_force_performance_level missing (not amdgpu?)".into())
        },
    ));
    v.push(cap(
        "Power profile",
        match read_trim(root, &format!("{d}/pp_power_profile_mode")).map(|t| parse_profile_table(&t)) {
            Some(rows) if !rows.is_empty() => {
                Support::Available(rows.iter().find(|r| r.2).map(|r| r.1.clone()).unwrap_or_else(|| "unknown".into()))
            }
            _ => Support::Unsupported("pp_power_profile_mode missing or unreadable".into()),
        },
    ));
    v.push(cap(
        "Power limit",
        match hwmon(root, card) {
            Some(h) => match (num(root, &format!("{h}/power1_cap")), num(root, &format!("{h}/power1_cap_max"))) {
                (Some(c), Some(m)) => Support::Available(format!("{:.0} W now, max {:.0} W", c / 1e6, m / 1e6)),
                _ => Support::Unsupported("power1_cap not exposed by this card".into()),
            },
            None => Support::Unsupported("no hwmon for this card".into()),
        },
    ));
    v.push(cap(
        "Overdrive (clocks / voltage)",
        match (has("pp_od_clk_voltage"), overdrive_enabled(root)) {
            (true, _) | (_, Some(true)) => {
                Support::ReadOnly("enabled by the kernel; GridLock shows it but doesn't edit clocks/voltages yet".into())
            }
            _ => Support::Unsupported(
                "disabled. It needs the amdgpu.ppfeaturemask kernel parameter; GridLock does not change kernel parameters.".into(),
            ),
        },
    ));
    v.push(cap("Fan curve", Support::Unsupported("not implemented in this build".into())));
    v
}

fn attr(path: String, format: AttrFormat) -> Target {
    Target::KernelAttr { path, format }
}

fn read_text(io: &dyn SystemIo, path: &str) -> Result<String, Refusal> {
    match io.read(&attr(path.to_string(), AttrFormat::Plain)) {
        Ok(Some(Value::Text(t))) => Ok(t),
        Ok(_) => Err(Refusal::Unsupported(format!("{path} is missing"))),
        Err(e) => Err(Refusal::Unknown(format!("{path}: {e}"))),
    }
}

/// `power_dpm_force_performance_level` → `high`.
pub struct PerfLevelHigh {
    meta: TweakMeta,
    path: String,
}

/// `pp_power_profile_mode` → the `3D_FULL_SCREEN` row.
pub struct Profile3d {
    meta: TweakMeta,
    path: String,
}

/// hwmon `power1_cap` → `power1_cap_max`.
pub struct PowerCapMax {
    meta: TweakMeta,
    hwmon: String,
}

fn meta(card: &str, key: &str, name: String, desc: &str, tier: Tier) -> TweakMeta {
    TweakMeta::new(format!("gpu.amd.{key}.{card}"), name, desc)
        .category(Category::Gpu)
        .tier(tier)
        .privilege(Privilege::Admin)
        .persistence(Persistence::UntilReboot)
        .place("amd", "gpu")
}

pub fn tweaks(root: &SysRoot, card: &str, gpu_name: &str) -> Vec<Box<dyn Tweak>> {
    let d = dev(card);
    let mut v: Vec<Box<dyn Tweak>> = vec![
        Box::new(PerfLevelHigh {
            meta: meta(
                card,
                "perf-high",
                format!("{gpu_name}: keep clocks high"),
                "Forces the GPU to its highest clock state instead of letting it ramp. Removes ramp-up stutter in some games; the card idles hotter and louder. Resets on reboot.",
                Tier::Caution,
            ),
            path: format!("{d}/power_dpm_force_performance_level"),
        }),
        Box::new(Profile3d {
            meta: meta(
                card,
                "profile-3d",
                format!("{gpu_name}: 3D full-screen power profile"),
                "Tells the driver's power heuristics to favour sustained 3D load (the profile AMD's own software picks for games). Resets on reboot.",
                Tier::Advanced,
            ),
            path: format!("{d}/pp_power_profile_mode"),
        }),
    ];
    if let Some(h) = hwmon(root, card) {
        v.push(Box::new(PowerCapMax {
            meta: meta(
                card,
                "power-max",
                format!("{gpu_name}: maximum power limit"),
                "Raises the board power cap to the highest value the driver allows, so clocks hold longer under load. More heat and power draw. Resets on reboot.",
                Tier::Caution,
            ),
            hwmon: h,
        }));
    }
    v
}

impl Tweak for PerfLevelHigh {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let now = read_text(io, &self.path)?;
        if now.trim() == "manual" {
            // Someone (CoreCtrl, LACT…) is driving the card by hand.
            return Err(Refusal::Conflict("the card is in manual mode — another tool (CoreCtrl, LACT…) is managing it".into()));
        }
        Ok(vec![(attr(self.path.clone(), AttrFormat::Plain), Some(Value::text("high")))])
    }
}

impl Tweak for Profile3d {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let table = read_text(io, &self.path)?;
        let rows = parse_profile_table(&table);
        let Some(row) = rows.iter().find(|r| r.1 == "3D_FULL_SCREEN") else {
            return Err(Refusal::Unsupported("this card has no 3D_FULL_SCREEN profile".into()));
        };
        if !rows.iter().any(|r| r.2) {
            return Err(Refusal::Unknown("can't tell which profile is active".into()));
        }
        Ok(vec![(attr(self.path.clone(), AttrFormat::StarredTable), Some(Value::text(row.0.to_string())))])
    }
}

impl Tweak for PowerCapMax {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let max = read_text(io, &format!("{}/power1_cap_max", self.hwmon))?;
        let max: u64 = max.trim().parse().map_err(|_| Refusal::Unknown("power1_cap_max is not a number".into()))?;
        let cur: u64 = read_text(io, &format!("{}/power1_cap", self.hwmon))?
            .trim()
            .parse()
            .map_err(|_| Refusal::Unknown("power1_cap is not a number".into()))?;
        if max == 0 || max < cur {
            return Err(Refusal::Unknown(format!("implausible power range (cap {cur}, max {max})")));
        }
        Ok(vec![(attr(format!("{}/power1_cap", self.hwmon), AttrFormat::Plain), Some(Value::text(max.to_string())))])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridlock_core::SnapshotStore;
    use gridlock_core::fake::FakeIo;
    use gridlock_core::tweak::Detection;

    /// A fake /sys for one RX 7800 XT on card0.
    fn fake_root() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, s: &str| {
            let f = t.path().join(p.trim_start_matches('/'));
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, s).unwrap();
        };
        let d = "/sys/class/drm/card0/device";
        w(&format!("{d}/vendor"), "0x1002\n");
        w(&format!("{d}/device"), "0x747e\n");
        w(&format!("{d}/uevent"), "DRIVER=amdgpu\nPCI_SLOT_NAME=0000:03:00.0\n");
        w(&format!("{d}/gpu_busy_percent"), "37\n");
        w(&format!("{d}/mem_info_vram_total"), "17163091968\n");
        w(&format!("{d}/mem_info_vram_used"), "1073741824\n");
        w(&format!("{d}/power_dpm_force_performance_level"), "auto\n");
        w(&format!("{d}/pp_power_profile_mode"), " 0 BOOTUP_DEFAULT*:\n 1 3D_FULL_SCREEN :\n");
        w(&format!("{d}/hwmon/hwmon4/temp1_input"), "52000\n");
        w(&format!("{d}/hwmon/hwmon4/power1_average"), "45000000\n");
        w(&format!("{d}/hwmon/hwmon4/power1_cap"), "263000000\n");
        w(&format!("{d}/hwmon/hwmon4/power1_cap_max"), "289000000\n");
        w(&format!("{d}/hwmon/hwmon4/freq1_input"), "2124000000\n");
        w("/sys/module/amdgpu/parameters/ppfeaturemask", "0xfff7bfff\n");
        w("/usr/share/hwdata/pci.ids", "1002  AMD\n\t747e  Navi 32 [Radeon RX 7800 XT]\n");
        t
    }

    #[test]
    fn detects_card_name_and_telemetry() {
        let t = fake_root();
        let root = SysRoot(t.path().to_path_buf());
        let g = crate::sysfs::drm_gpus(&root);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].name, "Navi 32 [Radeon RX 7800 XT]");
        assert_eq!(g[0].driver.as_deref(), Some("amdgpu"));
        let tel = telemetry(&root, "card0").unwrap();
        assert_eq!(tel.temp_c, Some(52.0));
        assert_eq!(tel.util_pct, Some(37));
        assert_eq!(tel.power_w, Some(45.0));
        assert_eq!(tel.core_mhz, Some(2124));
        assert_eq!(overdrive_enabled(&root), Some(false));
        let caps = capabilities(&root, "card0");
        assert!(matches!(caps.iter().find(|c| c.name.starts_with("Overdrive")).unwrap().support, Support::Unsupported(_)));
    }

    /// Mirror the fake sysfs files into a FakeIo, as the Linux IO would read them.
    fn io_from(root: &SysRoot) -> FakeIo {
        let io = FakeIo::default();
        let d = "/sys/class/drm/card0/device";
        for (p, f) in [
            (format!("{d}/power_dpm_force_performance_level"), AttrFormat::Plain),
            (format!("{d}/pp_power_profile_mode"), AttrFormat::Plain),
            (format!("{d}/hwmon/hwmon4/power1_cap"), AttrFormat::Plain),
            (format!("{d}/hwmon/hwmon4/power1_cap_max"), AttrFormat::Plain),
        ] {
            io.set(attr(p.clone(), f), Value::text(read_trim(root, &p).unwrap()));
        }
        io.set(attr(format!("{d}/pp_power_profile_mode"), AttrFormat::StarredTable), Value::text("0"));
        io
    }

    #[test]
    fn amd_tweaks_apply_and_roll_back() {
        let t = fake_root();
        let root = SysRoot(t.path().to_path_buf());
        let io = io_from(&root);
        let store = SnapshotStore::open(t.path().join("snap.json"));
        let tw = tweaks(&root, "card0", "RX 7800 XT");
        assert_eq!(tw.len(), 3);
        for x in &tw {
            assert!(gridlock_core::protocol::valid_id(&x.meta().id));
            assert!(matches!(x.detect(&io), Detection::NotApplied { .. }), "{}", x.meta().id);
            x.apply(&io, &store).unwrap();
            assert_eq!(x.detect(&io), Detection::Applied);
        }
        let cap = attr("/sys/class/drm/card0/device/hwmon/hwmon4/power1_cap".into(), AttrFormat::Plain);
        assert_eq!(io.get(&cap), Some(Value::text("289000000")));
        for x in &tw {
            x.rollback(&io, &store).unwrap();
        }
        assert_eq!(io.get(&cap), Some(Value::text("263000000")));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn manual_mode_is_a_conflict() {
        let t = fake_root();
        let root = SysRoot(t.path().to_path_buf());
        let io = io_from(&root);
        io.set(attr("/sys/class/drm/card0/device/power_dpm_force_performance_level".into(), AttrFormat::Plain), Value::text("manual"));
        let tw = tweaks(&root, "card0", "X");
        assert!(matches!(tw[0].detect(&io), Detection::Refused { refusal: Refusal::Conflict(_) }));
    }
}
