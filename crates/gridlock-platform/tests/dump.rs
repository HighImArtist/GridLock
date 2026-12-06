//! Prints everything this system's GridLock offers (switches, levers,
//! actions) as one JSON document. Read-only.
//!
//! `cargo test -p gridlock-platform --test dump -- --ignored --nocapture`

use gridlock_platform::Platform;
use serde_json::json;

#[test]
#[ignore]
fn dump_catalog() {
    let p = Platform::real();
    let gpus = p.gpus();
    let io = p.io();
    let tweaks: Vec<_> = p
        .catalog(&gpus)
        .iter()
        .map(|t| {
            let m = t.meta();
            let plan: Vec<String> = t
                .preview(io)
                .map(|pl| pl.pending().map(|c| format!("{} {:?} -> {:?}", c.target, c.from, c.to)).collect())
                .unwrap_or_default();
            json!({ "id": m.id, "name": m.name, "desc": m.description, "privilege": format!("{:?}", m.privilege),
                "tier": format!("{:?}", m.tier), "places": m.places, "reboot": m.needs_reboot, "relog": m.needs_relog,
                "detect": format!("{:?}", t.detect(io)), "plan": plan })
        })
        .collect();
    let levers: Vec<_> = p
        .levers(&gpus)
        .iter()
        .map(|l| {
            let m = l.meta();
            json!({ "id": m.id, "name": m.name, "desc": m.description, "privilege": format!("{:?}", m.privilege),
                "places": m.places, "domain": format!("{:?}", l.domain(io)) })
        })
        .collect();
    let actions: Vec<_> = gridlock_platform::actions::for_this_os()
        .map(|a| json!({ "id": a.id, "panel": a.panel, "group": a.group, "label": a.label, "desc": a.desc, "admin": a.admin, "arg": a.takes_arg }))
        .collect();
    println!("DUMP {}", json!({ "os": p.os_name(), "tweaks": tweaks, "levers": levers, "actions": actions }));
}
