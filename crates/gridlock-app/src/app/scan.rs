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
    let tweak = |t: &dyn Tweak| {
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
    };
    let lever = |l: &dyn gridlock_core::lever::Lever| {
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
    };
    let list = p.levers(&gpus);
    let root = p.sys_root();
    let cpu_name = p.cpu_name();
    // Some settings are read by asking another program, so the parts are read side by side.
    std::thread::scope(|all| {
        let each = cat.len().div_ceil(4).max(1);
        let tweaks: Vec<_> = cat.chunks(each).map(|c| all.spawn(|| c.iter().map(|t| tweak(t.as_ref())).collect::<Vec<_>>())).collect();
        let levers = all.spawn(|| list.iter().map(|l| lever(l.as_ref())).collect());
        let security = all.spawn(|| p.security_checks());
        let gaming = all.spawn(|| p.gaming_checks());
        let vpn = all.spawn(|| p.vpn_status());
        let helper = all.spawn(|| p.helper_ready());
        Scan {
            parts: parts(p, &cpu_name, gpus.first()),
            caps: gpus.iter().map(|g| gridlock_gpu::capabilities(&root, g)).collect(),
            tweaks: tweaks.into_iter().flat_map(done).collect(),
            levers: done(levers),
            security: done(security),
            gaming: done(gaming),
            vpn: done(vpn),
            helper: done(helper),
            gpus: gpus.clone(),
            admin_entries: admin_entries.clone(),
            user_entries: user_entries.clone(),
            cpu_name: cpu_name.clone(),
        }
    })
}

/// A part's result; a panic in it goes on in the scan, as it did when they ran one after the other.
fn done<T>(part: std::thread::ScopedJoinHandle<'_, T>) -> T {
    part.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Processor, memory, graphics card, its driver and the system.
fn parts(p: &Platform, cpu: &str, gpu: Option<&GpuInfo>) -> Vec<(&'static str, String)> {
    let cores = match sysinfo::System::physical_core_count() {
        Ok(n) => format!("{n} cores"),
        Err(_) => String::new(),
    };
    let memory = sysinfo::System::new().ok().map(|mut s| {
        s.refresh_memory();
        s.total_memory()
    });
    let name = if cpu.is_empty() { "unknown" } else { cpu };
    let system = sysinfo::System::name().unwrap_or_else(|_| p.os_name().to_string());
    vec![
        ("Processor", [name, &cores].join(" ").trim().to_string()),
        ("Memory", memory.map_or_else(|| "unknown".into(), crate::panels::fmt_bytes)),
        ("Graphics card", gpu.map_or_else(|| "none found".into(), |g| g.name.clone())),
        (
            "Driver",
            gpu.map(|g| [g.driver.clone(), g.driver_version.clone()].into_iter().flatten().collect::<Vec<_>>().join(" "))
                .unwrap_or_default(),
        ),
        ("System", format!("{system} {}", sysinfo::System::os_version().unwrap_or_default()).trim().to_string()),
    ]
}
