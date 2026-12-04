//! Live, reversible checks on the real Linux system, through GridLock's own
//! engine: read → apply → verify → rollback → verify the original is back.
//! Never part of a normal test run (ignored, and a no-op without
//! `GRIDLOCK_LIVE=1`):
//!
//! `GRIDLOCK_LIVE=1 cargo test -p gridlock-platform --test live_linux -- --ignored --nocapture`
//!
//! Only user-level, runtime-only settings and read-only checks live here.
//! Root settings are tested by `tools/live-linux-root.sh`, which runs
//! `gridlock-helper apply-tweak … / rollback-tweak …` under sudo (see
//! TESTLOG.md).
#![cfg(target_os = "linux")]

use gridlock_core::Target;
use gridlock_core::tweak::{Detection, Tweak};
use gridlock_platform::Platform;

fn live() -> bool {
    std::env::var_os("GRIDLOCK_LIVE").is_some_and(|v| v == "1")
}

#[test]
#[ignore]
fn power_profile_round_trip() {
    if !live() {
        return;
    }
    let p = Platform::real();
    let id = "linux.power.profile-performance";
    let read = || p.io().read(&Target::PowerProfile).expect("read power profile");
    let before = read();
    let cat = p.catalog(&[]);
    let t = cat.iter().find(|t| t.meta().id == id).expect("tweak in catalog");
    let store = p.user_store();
    let r = t.apply(p.io(), &store).expect("apply");
    let applied = read();
    let rb = gridlock_core::engine::rollback_tweak(id, p.io(), &store);
    let after = read();
    println!(
        "LIVE {id}: before={before:?} applied={applied:?} already_applied={} rollback={:?} restored={after:?}",
        r.already_applied,
        rb.as_ref().map(|_| "ok")
    );
    rb.expect("rollback");
    assert_eq!(after, before, "the original profile must be back");
}

/// Read-only: the refusals and plans the UI would show on this machine.
/// Nothing is written. Asserts only what must hold wherever a CPU power
/// manager runs.
#[test]
#[ignore]
fn refusals_and_plans_read_only() {
    if !live() {
        return;
    }
    let p = Platform::real();
    let io = p.io();
    let gpus = p.gpus();
    let cat = p.catalog(&gpus);
    let ppd = gridlock_platform::linux::tweaks::running(std::path::Path::new("/"), &["power-profiles-"]);
    for t in cat.iter() {
        let id = &t.meta().id;
        let d = t.detect(io);
        let plan = t.preview(io).map(|pl| pl.pending().map(|c| format!("{} {:?}->{:?}", c.target, c.from, c.to)).collect::<Vec<_>>());
        println!("LIVE detect {id}: {d:?} pending={plan:?}");
        if !ppd.is_empty() && matches!(id.as_str(), "linux.cpu.governor-performance" | "linux.cpu.epp-performance") {
            assert!(
                matches!(d, Detection::Refused { refusal: gridlock_core::Refusal::Conflict(_) }),
                "{id} must refuse while power-profiles-daemon runs"
            );
        }
    }
    let levers = p.levers(&gpus);
    let tune = levers.iter().find(|l| l.meta().id == "linux.cpu.tune").expect("cpu.tune lever");
    let dom = tune.domain(io);
    println!("LIVE lever linux.cpu.tune domain: {dom:?}");
    // power-profiles-daemon leaves turbo and the perf cap alone, so this
    // lever stays available next to it (applied live by the root script).
    let w = gridlock_core::lever::WithArg { lever: tune.as_ref(), arg: "1:90".into() };
    println!("LIVE lever linux.cpu.tune preview 1:90: {:?}", w.preview(io));
}
