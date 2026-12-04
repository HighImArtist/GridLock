//! Windows power-plan levers, ported from the legacy `power.rs`,
//! `precision.rs` (CPU tuning) and `tweaks.rs` (Ultimate Performance):
//! core parking, CPU boost mode + maximum processor state, and the
//! Ultimate Performance plan. Compiled on every OS (tested against
//! [`crate::winsim::SimWinIo`]); only the powrprof calls are Windows-only.
//!
//! Everything goes through the engine: the original AC/DC value index (or the
//! active plan) is captured first, read back after writing, and restored by
//! id. No multiplier or voltage control — that needs a kernel driver (XTU /
//! Ryzen Master), which GridLock never loads.

use gridlock_core::lever::{Domain, Lever, parse_in_range};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};

pub const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
/// Processor performance core parking min cores (%).
pub const CPMINCORES: &str = "0cc5b647-c1df-4637-891a-dec35c318583";
/// Processor performance boost mode (0 off · 1 enabled · 2 aggressive · 3/4 efficient).
pub const PERFBOOSTMODE: &str = "be337238-0d82-4146-a960-4f3749d470c7";
/// Maximum processor state (%).
pub const PROCTHROTTLEMAX: &str = "bc5038f7-23e0-4960-96da-33abaf5935ec";
/// The only power settings GridLock writes.
pub const SETTINGS: &[&str] = &[CPMINCORES, PERFBOOSTMODE, PROCTHROTTLEMAX];

/// Windows' hidden Ultimate Performance template, and GridLock's own fixed
/// copy of it (the only plan GridLock ever creates or deletes).
pub const SCHEME_ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
pub const SCHEME_GRIDLOCK_ULTIMATE: &str = "6f6b1f96-3a54-4c2e-9b8d-a0c1d2e3f5a1";

fn setting(s: &str, ac: bool) -> Target {
    Target::WindowsPowerSetting { subgroup: SUB_PROCESSOR.into(), setting: s.into(), ac }
}

fn read_u32(io: &dyn SystemIo, t: &Target) -> Result<u32, Refusal> {
    match io.read(t).map_err(Refusal::Unknown)? {
        Some(Value::U32(v)) => Ok(v),
        Some(_) => Err(Refusal::Unknown(format!("{t} is not a number"))),
        None => Err(Refusal::Unsupported(format!("the active power plan has no {t}"))),
    }
}

/// How a Ryzen part's 3D V-Cache is laid out (legacy `amd::x3d_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum X3dKind {
    None,
    SingleCcd,
    DualCcd,
}

pub fn x3d_kind(cpu_name: &str) -> X3dKind {
    let up = cpu_name.to_ascii_uppercase();
    if !up.contains("X3D") {
        return X3dKind::None;
    }
    // Dual-CCD parts: the V-Cache sits on one of two CCDs, so AMD's optimizer
    // parks the other one during games.
    if ["7900X3D", "7950X3D", "9900X3D", "9950X3D"].iter().any(|m| up.contains(m)) { X3dKind::DualCcd } else { X3dKind::SingleCcd }
}

/// Disable core parking (min unparked cores 100 %). Refused on dual-CCD X3D,
/// where AMD's V-Cache optimizer works BY parking the frequency CCD.
pub struct CoreParkingOff {
    meta: TweakMeta,
    x3d: X3dKind,
}

impl Tweak for CoreParkingOff {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        if self.x3d == X3dKind::DualCcd {
            return Err(Refusal::Conflict(
                "on a dual-CCD X3D processor AMD's V-Cache optimizer needs core parking to keep games on the V-Cache CCD".into(),
            ));
        }
        read_u32(io, &setting(CPMINCORES, true))?;
        Ok(vec![(setting(CPMINCORES, true), Some(Value::U32(100))), (setting(CPMINCORES, false), Some(Value::U32(100)))])
    }
}

/// Boost mode + maximum processor state, `boost:max` (e.g. `2:100`).
pub struct CpuTune {
    meta: TweakMeta,
}

pub const BOOST_MODES: &[&str] = &["Disabled", "Enabled", "Aggressive", "Efficient enabled", "Efficient aggressive"];

impl Lever for CpuTune {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let boost = read_u32(io, &setting(PERFBOOSTMODE, true)).ok();
        let max = read_u32(io, &setting(PROCTHROTTLEMAX, true))?;
        Ok(Domain::Choice {
            options: BOOST_MODES.iter().map(|s| s.to_string()).collect(),
            current: boost.and_then(|b| BOOST_MODES.get(b as usize)).map(|s| format!("{s} · max {max}%")),
        })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let (b, m) = arg.split_once(':').ok_or_else(|| Refusal::NotAllowed("expected boost:max".into()))?;
        let boost = parse_in_range(b, 0, 4, "")? as u32;
        // Floor at 50 % so a typo can't make the PC crawl (legacy rule).
        let max = parse_in_range(m, 50, 100, "%")? as u32;
        read_u32(io, &setting(PERFBOOSTMODE, true))?;
        read_u32(io, &setting(PROCTHROTTLEMAX, true))?;
        Ok(vec![
            (setting(PERFBOOSTMODE, true), Some(Value::U32(boost))),
            (setting(PERFBOOSTMODE, false), Some(Value::U32(boost))),
            (setting(PROCTHROTTLEMAX, true), Some(Value::U32(max))),
        ])
    }
}

/// Ultimate Performance plan, desktops only (`has_battery == Some(false)`).
pub struct Ultimate {
    meta: TweakMeta,
    has_battery: Option<bool>,
}

impl Tweak for Ultimate {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        match self.has_battery {
            Some(false) => {}
            Some(true) => {
                return Err(Refusal::Unsupported(
                    "this PC has a battery; Ultimate Performance costs battery life and adds heat on laptops, so GridLock only offers it on desktops"
                        .into(),
                ));
            }
            None => return Err(Refusal::Unknown("Windows couldn't say whether this PC has a battery".into())),
        }
        match io.read(&Target::WindowsPowerScheme).map_err(Refusal::Unknown)? {
            Some(Value::Text(_)) => Ok(vec![(Target::WindowsPowerScheme, Some(Value::text(SCHEME_GRIDLOCK_ULTIMATE)))]),
            _ => Err(Refusal::Unknown("couldn't read the active power plan".into())),
        }
    }
}

fn meta(id: &str, name: &str, desc: &str, tier: Tier) -> TweakMeta {
    TweakMeta::new(id, name, desc).category(Category::Power).tier(tier).privilege(Privilege::Admin).persistence(Persistence::Persistent)
}

pub fn tweaks(cpu_name: &str, has_battery: Option<bool>) -> Vec<Box<dyn Tweak>> {
    vec![
        Box::new(CoreParkingOff {
            meta: meta(
                "win.cpu.core-parking-off",
                "Disable CPU core parking",
                "Keeps every core awake (minimum unparked cores 100% in the active plan) so a game's threads never wait for a parked core to wake. Slightly higher idle power. Refused on dual-CCD X3D processors, where parking is how AMD's V-Cache optimizer keeps games on the cache CCD.",
                Tier::Advanced,
            )
            .place("amd", "cpu"),
            x3d: x3d_kind(cpu_name),
        }),
        Box::new(Ultimate {
            meta: meta(
                "win.power.ultimate",
                "Ultimate Performance power plan (desktops only)",
                "A hidden Windows power plan that keeps the CPU out of its power-saving idle states. Expect little to no FPS change in most games — it mainly trims wake-up latency — while drawing more power at idle. Only offered on PCs without a battery. Turning it off returns to your previous plan and deletes only GridLock's copy of this plan; your other plans are never touched.",
                Tier::Caution,
            )
            .place("tweaks", "caution"),
            has_battery,
        }),
    ]
}

pub fn levers() -> Vec<Box<dyn Lever>> {
    vec![Box::new(CpuTune {
        meta: meta(
            "win.cpu.tune",
            "CPU performance tuning",
            "Processor boost mode and maximum processor state in the active power plan — the software-safe slice of CPU tuning. Multiplier and voltage need a kernel driver; set those in the BIOS instead.",
            Tier::Advanced,
        )
        .place("overclock", "cpu"),
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::winsim::SimWinIo;
    use gridlock_core::SnapshotStore;
    use gridlock_core::lever::WithArg;
    use gridlock_core::tweak::Detection;

    fn io() -> SimWinIo {
        let io = SimWinIo::in_memory();
        io.set(&Target::WindowsPowerScheme, Value::text(crate::wincat::SCHEME_BALANCED));
        for (s, v) in [(CPMINCORES, 10), (PERFBOOSTMODE, 1), (PROCTHROTTLEMAX, 100)] {
            io.set(&setting(s, true), Value::U32(v));
            io.set(&setting(s, false), Value::U32(v));
        }
        io
    }

    #[test]
    fn x3d_kinds() {
        assert_eq!(x3d_kind("AMD Ryzen 7 7800X3D 8-Core Processor"), X3dKind::SingleCcd);
        assert_eq!(x3d_kind("AMD Ryzen 9 7950X3D 16-Core Processor"), X3dKind::DualCcd);
        assert_eq!(x3d_kind("Intel(R) Core(TM) i5-12400F"), X3dKind::None);
    }

    #[test]
    fn core_parking_roundtrip_and_x3d_refusal() {
        let io = io();
        let d = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open(d.path().join("s.json"));
        let t = tweaks("AMD Ryzen 7 7800X3D", Some(false));
        let cp = &t[0];
        cp.apply(&io, &store).unwrap();
        assert_eq!(io.get(&setting(CPMINCORES, true)), Some(Value::U32(100)));
        cp.rollback(&io, &store).unwrap();
        assert_eq!(io.get(&setting(CPMINCORES, false)), Some(Value::U32(10)));
        let dual = tweaks("AMD Ryzen 9 9950X3D", Some(false));
        assert!(matches!(dual[0].detect(&io), Detection::Refused { refusal: Refusal::Conflict(_) }));
    }

    #[test]
    fn cpu_tune_is_range_checked_and_restorable() {
        let io = io();
        let d = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open(d.path().join("s.json"));
        let l = levers();
        let tune = l[0].as_ref();
        assert!(WithArg { lever: tune, arg: "2:40".into() }.apply(&io, &store).is_err());
        assert!(WithArg { lever: tune, arg: "5:90".into() }.apply(&io, &store).is_err());
        WithArg { lever: tune, arg: "2:90".into() }.apply(&io, &store).unwrap();
        assert_eq!(io.get(&setting(PROCTHROTTLEMAX, true)), Some(Value::U32(90)));
        gridlock_core::engine::rollback_tweak("win.cpu.tune", &io, &store).unwrap();
        assert_eq!(io.get(&setting(PERFBOOSTMODE, false)), Some(Value::U32(1)));
        assert_eq!(io.get(&setting(PROCTHROTTLEMAX, true)), Some(Value::U32(100)));
    }

    #[test]
    fn ultimate_is_desktop_only() {
        let io = io();
        for (bat, ok) in [(Some(true), false), (None, false), (Some(false), true)] {
            let t = tweaks("x", bat);
            assert_eq!(!matches!(t[1].detect(&io), Detection::Refused { .. }), ok, "{bat:?}");
        }
    }
}
