//! Read-only data the panels load on demand, on a worker thread, as JSON
//! values keyed by name. A panel asks for a key when it is shown; the value
//! stays cached until something changes the system (then every key except
//! the static catalogs is dropped and re-read).

use gridlock_platform::Platform;
use serde_json::{Value, json};

/// Keys that never change while GridLock runs.
/// `update` is refreshed on its own schedule (see `GridLockApp::ui`).
pub const STATIC_KEYS: &[&str] = &["debloat.catalog", "cpu", "update"];

fn to_value<T: serde::Serialize>(r: Result<T, String>) -> Value {
    match r {
        Ok(v) => serde_json::to_value(v).unwrap_or(Value::Null),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

pub fn query(p: &Platform, key: &str) -> Value {
    match key {
        "cpu" => json!({ "name": p.cpu_name() }),
        "irq" => json!({ "ok": true, "devices": gridlock_platform::irq::devices(p), "cpus": gridlock_platform::irq::cpu_count(p) }),
        "debloat.removable" => to_value(gridlock_platform::debloat::removable(p)),
        #[cfg(windows)]
        "debloat.programs" => gridlock_platform::winprograms::list(p),
        "update" => gridlock_platform::update::status(p),
        "debloat.catalog" => {
            let (cats, apps) = gridlock_platform::debloat::catalog();
            json!({ "categories": cats, "apps": apps })
        }
        "diagnose" => gridlock_platform::troubleshoot::diagnose(p),
        "watchdog" => match p.watchdog().status() {
            Ok(s) => json!({ "ok": true, "pending": s, "service": p.watchdog_service_ready() }),
            Err(e) => json!({ "ok": false, "error": e }),
        },
        "oc" => oc(p),
        "displays" => gridlock_platform::display::list(p),
        "proofrun.avail" => gridlock_platform::proofrun::available(p),
        "proofrun.reports" => gridlock_platform::proofrun::list_reports(p),
        "latency.detect" => gridlock_platform::latency::detect::detect(p),
        "result:latency" => gridlock_platform::latency::saved::load(p),
        "result:gamepath" => gridlock_platform::latency::saved::gamepath_state(p),
        "vpn.live" => {
            let mut v = serde_json::to_value(p.vpn_status()).unwrap_or_default();
            v["at"] = json!(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0));
            v
        }
        "vpn.locs" => json!({ "ok": true, "locs": gridlock_platform::vpnloc::list(p, &p.vpn_status().configs) }),
        "vpn.pings" => gridlock_platform::vpnloc::ping_all(p, &p.vpn_status().configs),
        "vt.key" => gridlock_platform::scan::vt::key_status(p),
        "scan.recent" => gridlock_platform::scan::recent_downloads(p),
        "quarantine" => gridlock_platform::scan::quarantine::list(p),
        "interceptor" => gridlock_platform::scan::interceptor::status(p),
        #[cfg(not(windows))]
        "clamav" => gridlock_platform::scan::engine::status(),
        #[cfg(windows)]
        "policy_guard" => gridlock_platform::windows::compat::block_on(gridlock_platform::windows::policy_guard::policy_guard_status()),
        #[cfg(windows)]
        "mb.status" => gridlock_platform::windows::compat::block_on(gridlock_platform::windows::malwarebytes::mb_status()),
        #[cfg(windows)]
        "mb.detections" => gridlock_platform::windows::compat::block_on(gridlock_platform::windows::malwarebytes::mb_detections()),
        #[cfg(target_os = "linux")]
        "games" => {
            let f = gridlock_platform::games::facts(p);
            json!({
                "ok": true,
                "report": gridlock_platform::games::report(p),
                "facts": {
                    "host_gamemode": f.host_gamemode,
                    "host_mangohud": f.host_mangohud,
                    "gamemode_missing_group": f.gamemode_missing_group,
                },
            })
        }
        "nvidia.driver" => gridlock_platform::nvdriver::status(p, true),
        "nvidia.local" => gridlock_platform::nvdriver::status(p, false),
        "cpu.throttle" => gridlock_platform::cpuinfo::throttle(p),
        #[cfg(target_os = "linux")]
        "amd.cpu" => gridlock_platform::cpuinfo::amd_cpu(p),
        #[cfg(target_os = "linux")]
        "amd.gpu" => gridlock_platform::cpuinfo::amd_gpu(p),
        #[cfg(target_os = "linux")]
        "amd.checks" => gridlock_platform::cpuinfo::amd_checks(p),
        #[cfg(target_os = "linux")]
        "firmware" => {
            if p.is_simulated() {
                return json!({ "ok": true, "updates": [] });
            }
            match gridlock_platform::troubleshoot::linux::firmware_updates() {
                Ok(u) => json!({ "ok": true, "updates": u }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        #[cfg(windows)]
        "drivers" => gridlock_platform::windows::drivers::drv_inventory(),
        #[cfg(windows)]
        "drivers.wu" => gridlock_platform::windows::drivers::drv_wu_search(),
        #[cfg(windows)]
        "anticheat" => gridlock_platform::windows::anticheat::anticheat_detect(),
        #[cfg(windows)]
        "amd.cpu" => gridlock_platform::windows::compat::block_on(gridlock_platform::windows::amd::amd_cpu_status()),
        #[cfg(windows)]
        "amd.checks" => gridlock_platform::windows::compat::block_on(gridlock_platform::windows::amd::amd_checks()),
        #[cfg(windows)]
        "amd.gpu" => gridlock_platform::windows::compat::block_on(gridlock_platform::windows::amd::amd_gpu_status()),
        #[cfg(windows)]
        "defender.boosters" => gridlock_platform::windows::defense::defender_boosters(),
        #[cfg(windows)]
        "defender.eta" => gridlock_platform::windows::defense::defender_eta(),
        _ => json!({ "ok": false, "error": format!("nothing to read for {key}") }),
    }
}

/// Overclock Suite: limits, profiles and throttle state per NVIDIA GPU.
fn oc(p: &Platform) -> Value {
    let mut out = Vec::new();
    for g in p.gpus() {
        let Some(uuid) = g.nvidia_uuid.clone() else { continue };
        let short = gridlock_gpu::oc::lever_suffix(&uuid);
        match gridlock_gpu::oc::limits(&uuid, &g.name, g.vram_total_mb) {
            Ok(l) => out.push(json!({
                "name": g.name, "uuid": uuid, "suffix": short, "ok": true,
                "limits": l, "profiles": gridlock_gpu::oc::profiles(&l),
                "throttle": gridlock_gpu::oc::throttle(&uuid).ok(),
            })),
            Err(e) => out.push(json!({ "name": g.name, "uuid": uuid, "suffix": short, "ok": false, "error": e })),
        }
    }
    json!({ "ok": true, "gpus": out })
}
