//! Levers: tweaks that take one argument (which CPU cores an interrupt may
//! use, a GPU clock offset, a power limit in watts, a maximum processor
//! state). The argument is parsed and clamped by the lever against limits it
//! re-reads from the live system; the result is an ordinary tweak, so a lever
//! goes through the same engine — allowlist, snapshot before write, read back,
//! undo on failure, restore by id.

use crate::error::Refusal;
use crate::io::SystemIo;
use crate::target::{Target, Value};
use crate::tweak::{Tweak, TweakMeta};
use serde::{Deserialize, Serialize};

/// What a lever accepts, for the UI. Always derived from the live system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Domain {
    /// An integer in `[min, max]` in steps of `step`.
    Range { min: i64, max: i64, step: i64, unit: String, current: Option<i64>, default: Option<i64> },
    /// A set of logical CPUs `0..cpus` (`0,2-5`).
    CpuSet { cpus: u32, current: String },
    /// One of a fixed list.
    Choice { options: Vec<String>, current: Option<String> },
}

pub trait Lever: Send + Sync {
    fn meta(&self) -> &TweakMeta;
    /// Read-only: what may be chosen here, or why the lever is unavailable.
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal>;
    /// The end state for `arg`, after parsing and clamping. Refuse anything
    /// that doesn't parse — never "fix up" an argument silently.
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal>;
}

/// A lever bound to one argument: an ordinary [`Tweak`] (same id, so
/// restoring by the lever's id puts back the true original).
pub struct WithArg<'a> {
    pub lever: &'a dyn Lever,
    pub arg: String,
}

impl Tweak for WithArg<'_> {
    fn meta(&self) -> &TweakMeta {
        self.lever.meta()
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        self.lever.desired_for(io, &self.arg)
    }
}

/// Parse an integer argument and check it lies in `[min, max]` (no silent
/// clamping: an out-of-range request is refused with the allowed range).
pub fn parse_in_range(arg: &str, min: i64, max: i64, unit: &str) -> Result<i64, Refusal> {
    let v: i64 = arg.trim().parse().map_err(|_| Refusal::NotAllowed(format!("{arg:?} is not a whole number")))?;
    if v < min || v > max {
        return Err(Refusal::NotAllowed(format!("{v} {unit} is outside the allowed range {min}–{max} {unit}")));
    }
    Ok(v)
}

/// Parse a CPU list (`0,2-5`) into sorted, unique CPU numbers `< cpus`.
pub fn parse_cpu_list(arg: &str, cpus: u32) -> Result<Vec<u32>, Refusal> {
    let bad = |m: String| Refusal::NotAllowed(m);
    let mut out = Vec::new();
    for part in arg.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a, b),
            None => (part, part),
        };
        let a: u32 = a.parse().map_err(|_| bad(format!("{part:?} is not a CPU number or range")))?;
        let b: u32 = b.parse().map_err(|_| bad(format!("{part:?} is not a CPU number or range")))?;
        if a > b || b >= cpus {
            return Err(bad(format!("{part:?} is outside CPUs 0–{}", cpus.saturating_sub(1))));
        }
        out.extend(a..=b);
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        return Err(bad("choose at least one CPU".into()));
    }
    Ok(out)
}

/// Format CPU numbers the way the kernel does (`0,2-5`).
pub fn format_cpu_list(cpus: &[u32]) -> String {
    let mut v = cpus.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        let mut end = start;
        while i + 1 < v.len() && v[i + 1] == end + 1 {
            i += 1;
            end = v[i];
        }
        parts.push(if start == end { start.to_string() } else { format!("{start}-{end}") });
        i += 1;
    }
    parts.join(",")
}

/// Bitmask (bit n = CPU n) for Windows' `AssignmentSetOverride`.
pub fn cpu_mask(cpus: &[u32]) -> u64 {
    cpus.iter().filter(|c| **c < 64).fold(0u64, |m, c| m | (1u64 << c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeIo;
    use crate::snapshot::SnapshotStore;

    #[test]
    fn cpu_lists_roundtrip_and_refuse_bad_input() {
        assert_eq!(parse_cpu_list("0,2-4", 8).unwrap(), vec![0, 2, 3, 4]);
        assert_eq!(parse_cpu_list(" 3,1,1 ", 8).unwrap(), vec![1, 3]);
        assert_eq!(format_cpu_list(&[0, 2, 3, 4, 7]), "0,2-4,7");
        assert!(parse_cpu_list("8", 8).is_err());
        assert!(parse_cpu_list("4-2", 8).is_err());
        assert!(parse_cpu_list("", 8).is_err());
        assert!(parse_cpu_list("a", 8).is_err());
        assert_eq!(cpu_mask(&[0, 2, 3]), 0b1101);
    }

    #[test]
    fn range_refuses_instead_of_clamping() {
        assert_eq!(parse_in_range("-150", -200, 200, "MHz").unwrap(), -150);
        assert!(parse_in_range("201", -200, 200, "MHz").is_err());
        assert!(parse_in_range("1e3", 0, 2000, "MHz").is_err());
    }

    struct Swap {
        meta: TweakMeta,
    }
    impl Lever for Swap {
        fn meta(&self) -> &TweakMeta {
            &self.meta
        }
        fn domain(&self, _io: &dyn SystemIo) -> Result<Domain, Refusal> {
            Ok(Domain::Range { min: 0, max: 100, step: 1, unit: "".into(), current: None, default: None })
        }
        fn desired_for(&self, _io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
            let v = parse_in_range(arg, 0, 100, "")?;
            Ok(vec![(Target::Sysctl { key: "vm.swappiness".into() }, Some(Value::text(v.to_string())))])
        }
    }

    #[test]
    fn a_lever_with_an_argument_is_an_ordinary_tweak() {
        let io = FakeIo::default();
        let t = Target::Sysctl { key: "vm.swappiness".into() };
        io.set(t.clone(), Value::text("60"));
        let d = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open(d.path().join("s.json"));
        let lever = Swap { meta: TweakMeta::new("l.swap", "Swap", "") };
        WithArg { lever: &lever, arg: "20".into() }.apply(&io, &store).unwrap();
        // A second value keeps the true original.
        WithArg { lever: &lever, arg: "30".into() }.apply(&io, &store).unwrap();
        assert_eq!(io.get(&t), Some(Value::text("30")));
        assert!(WithArg { lever: &lever, arg: "300".into() }.apply(&io, &store).is_err());
        crate::engine::rollback_tweak("l.swap", &io, &store).unwrap();
        assert_eq!(io.get(&t), Some(Value::text("60")));
    }
}
