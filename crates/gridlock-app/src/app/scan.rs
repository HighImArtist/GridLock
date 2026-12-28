//! Reading everything the UI shows.
use super::*;

/// Everything the UI shows, read-only, on a worker thread.
pub(super) fn scan(p: &Platform) -> Scan {
    let gpus = p.gpus();
    let cat = p.catalog(&gpus);
    let admin_store = p.admin_store();
    let user_store = p.user_store();
    let admin_entries = admin_store.list();
    let user_entries = user_store.list();
    let held = |id: &str, admin: bool| {
        let e = if admin { &admin_entries } else { &user_entries };
        e.as_ref().is_ok_and(|v| v.iter().any(|x| x.tweak_id == id))
    };
    let tweaks = cat
        .iter()
        .map(|t| {
            let m = t.meta();
            TweakView {
                id: m.id.clone(),
                name: m.name.clone(),
                desc: m.description.clone(),
                tier: m.tier,
                privilege: m.privilege,
                persistence: m.persistence,
                detection: t.detect(p.io()),
                has_snapshot: held(&m.id, m.privilege == Privilege::Admin),
                places: m.places.clone(),
                needs_reboot: m.needs_reboot,
                needs_relog: m.needs_relog,
                changes: t
                    .preview(p.io())
                    .map(|plan| {
                        plan.changes
                            .iter()
                            .map(|c| {
                                let (from, to) = (gridlock_core::target::show(c.from.as_ref()), gridlock_core::target::show(c.to.as_ref()));
                                if from == to { format!("{}: already {to}", c.target) } else { format!("{}: {from} → {to}", c.target) }
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();
    let levers = p
        .levers(&gpus)
        .iter()
        .map(|l| {
            let m = l.meta();
            LeverView {
                id: m.id.clone(),
                name: m.name.clone(),
                desc: m.description.clone(),
                tier: m.tier,
                privilege: m.privilege,
                persistence: m.persistence,
                places: m.places.clone(),
                needs_reboot: m.needs_reboot,
                domain: l.domain(p.io()),
                has_snapshot: held(&m.id, m.privilege == Privilege::Admin),
            }
        })
        .collect();
    let root = p.sys_root();
    Scan {
        caps: gpus.iter().map(|g| gridlock_gpu::capabilities(&root, g)).collect(),
        tweaks,
        levers,
        gpus,
        security: p.security_checks(),
        gaming: p.gaming_checks(),
        vpn: p.vpn_status(),
        admin_entries,
        user_entries,
        helper: p.helper_ready(),
        cpu_name: p.cpu_name(),
    }
}
