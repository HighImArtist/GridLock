// Native system metrics (sysinfo) + the background push pipeline.
// NO PowerShell popups for monitoring — GPU reads go through nvidia-smi only.
use crate::gpu;
use crate::util::{detect_gpu, ps, SYS};
use std::sync::atomic::{AtomicU32, Ordering};
use sysinfo::{Disks, System};
use tauri::Emitter;

// Continuously-updated global CPU usage (percent). A single sysinfo refresh
// always reports 0 — usage is a delta between two refreshes taken at least
// MINIMUM_CPU_UPDATE_INTERVAL apart. A dedicated background sampler keeps this
// value fresh and accurate regardless of how often the UI polls it.
static CPU_USAGE: AtomicU32 = AtomicU32::new(0);

// Metrics push cadence (ms). 1000 while the window is focused — Task Manager's
// own cadence; every push re-renders each live readout, and 4 Hz made the UI
// busy without making numbers more useful. 3000 when hidden/minimised to tray. Flipped by the
// `set_metrics_active` command from the frontend's visibility listeners.
static METRICS_INTERVAL_MS: AtomicU32 = AtomicU32::new(1000);

pub fn spawn_cpu_sampler() {
    std::thread::spawn(|| {
        // new_all() guarantees the per-core CPU list is populated up front.
        // A bare System::new() leaves the CPU list empty, so global_cpu_usage()
        // can stay pinned at 0 — which is exactly the "CPU usage not working"
        // symptom. Prime it with a full CPU refresh before the sampling loop.
        // CPU-only System: new_all() also enumerated every process (with
        // command lines and environments) just to read one percentage.
        let mut s = System::new_with_specifics(
            sysinfo::RefreshKind::new().with_cpu(sysinfo::CpuRefreshKind::everything()),
        );
        s.refresh_cpu_all();
        loop {
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
            s.refresh_cpu_all();
            let usage = s.global_cpu_usage().round().clamp(0.0, 100.0) as u32;
            CPU_USAGE.store(usage, Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(750));
        }
    });
}

// RAM percentage from the emitter's own System — not the shared SYS, whose
// lock is held through every full process-table refresh, which used to stall
// the metrics push behind System Monitor's polling.
fn ram_usage(sys: &mut System) -> u32 {
    sys.refresh_memory();
    let total = sys.total_memory() as f64;
    if total == 0.0 {
        return 0;
    }
    ((sys.used_memory() as f64 / total) * 100.0).round() as u32
}

// Used-space percentage of the Windows system drive. The volume list is built
// once by the caller and only its space figures are refreshed — enumerating
// volumes (incl. removable/network ones) every push was the costliest part of it.
fn disk_usage(disks: &mut Disks) -> u32 {
    disks.refresh();
    let sys_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let pick = disks
        .list()
        .iter()
        .find(|d| d.mount_point().to_string_lossy().to_ascii_uppercase().starts_with(&sys_drive.to_ascii_uppercase()))
        .or_else(|| disks.list().first());
    match pick {
        Some(d) if d.total_space() > 0 => {
            let total = d.total_space() as f64;
            (((total - d.available_space() as f64) / total) * 100.0).round() as u32
        }
        _ => 0,
    }
}

#[tauri::command]
pub fn get_uptime() -> String {
    let secs = System::uptime();
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

// Specs never change while the app runs, but collecting them spawns nvidia-smi
// + 2-3 PowerShells (~1-2s). Computed once on a blocking worker (a sync command
// would stall the main thread for that long), then served from cache instantly.
static HW_CACHE: once_cell::sync::Lazy<std::sync::Mutex<Option<serde_json::Value>>> =
    once_cell::sync::Lazy::new(|| std::sync::Mutex::new(None));

#[tauri::command]
pub async fn get_hardware_info() -> serde_json::Value {
    if let Some(cached) = HW_CACHE.lock().unwrap().clone() {
        return cached;
    }
    tauri::async_runtime::spawn_blocking(|| {
        let info = hardware_info_uncached();
        *HW_CACHE.lock().unwrap() = Some(info.clone());
        info
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

fn hardware_info_uncached() -> serde_json::Value {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_cpu_all();
    let cpu = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    let cores = sys.physical_core_count().unwrap_or(0);
    let total_ram = sys.total_memory() / 1024 / 1024 / 1024;
    drop(sys);
    let (gpu, gpu_vram) = detect_gpu();
    let (gpu_driver, _, _) = ps("(Get-CimInstance Win32_VideoController | Where-Object { $_.AdapterRAM -gt 0 } | Sort-Object AdapterRAM -Descending | Select-Object -First 1).DriverVersion");
    let (os, _, _) = ps("(Get-CimInstance Win32_OperatingSystem).Caption");
    serde_json::json!({
        "cpu": if cpu.is_empty() { "Unknown CPU".into() } else { cpu },
        "cores": cores,
        "gpu": gpu,
        "gpu_vram": gpu_vram,
        "gpu_driver": if gpu_driver.is_empty() { "Unknown".into() } else { gpu_driver },
        "ram": format!("{}GB", total_ram),
        "os": if os.is_empty() { "Windows".into() } else { os }
    })
}

#[tauri::command(async)]
pub fn get_processes() -> serde_json::Value {
    let mut sys = SYS.lock().unwrap();
    // CPU + memory only: a plain refresh_processes also re-reads every
    // process's command line, environment, exe path and disk counters each
    // second — none of which this table shows.
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::new().with_cpu().with_memory(),
    );

    // Collect every running process as a flat "instance" record.
    let instances: Vec<serde_json::Value> = sys
        .processes()
        .values()
        .map(|p| {
            serde_json::json!({
                "name": p.name().to_string_lossy(),
                "pid": p.pid().as_u32(),
                "cpu": (p.cpu_usage() as f64 * 10.0).round() / 10.0,
                "ram": ((p.memory() as f64 / 1024.0 / 1024.0) * 10.0).round() / 10.0,
                "status": format!("{:?}", p.status()),
                "priority": "Normal"
            })
        })
        .collect();
    drop(sys);

    // Group by process name (Task-Manager style): one row per app, with each
    // individual instance folded away as a child you can expand. No duplicate
    // top-level names. CPU/RAM are summed across the group.
    let mut order: Vec<String> = Vec::new();
    let mut groups: std::collections::HashMap<String, Vec<serde_json::Value>> =
        std::collections::HashMap::new();
    for inst in instances {
        let name = inst["name"].as_str().unwrap_or("unknown").to_string();
        if !groups.contains_key(&name) {
            order.push(name.clone());
        }
        groups.entry(name).or_default().push(inst);
    }

    let mut grouped: Vec<serde_json::Value> = order
        .into_iter()
        .map(|name| {
            let mut members = groups.remove(&name).unwrap_or_default();
            // Sort instances within the group by RAM so the heaviest shows first.
            members.sort_by(|a, b| {
                b["ram"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .partial_cmp(&a["ram"].as_f64().unwrap_or(0.0))
                    .unwrap()
            });
            let total_cpu = members
                .iter()
                .map(|m| m["cpu"].as_f64().unwrap_or(0.0))
                .sum::<f64>();
            let total_ram = members
                .iter()
                .map(|m| m["ram"].as_f64().unwrap_or(0.0))
                .sum::<f64>();
            let count = members.len();
            let lead_pid = members.first().and_then(|m| m["pid"].as_u64()).unwrap_or(0);
            let status = members
                .first()
                .and_then(|m| m["status"].as_str())
                .unwrap_or("Run")
                .to_string();
            // Only attach children when there is more than one instance to fold.
            let children = if count > 1 {
                serde_json::json!(members)
            } else {
                serde_json::json!([])
            };
            serde_json::json!({
                "name": name,
                "pid": lead_pid,
                "count": count,
                "cpu": (total_cpu * 10.0).round() / 10.0,
                "ram": (total_ram * 10.0).round() / 10.0,
                "status": status,
                "priority": "Normal",
                "children": children
            })
        })
        .collect();

    grouped.sort_by(|a, b| {
        b["ram"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["ram"].as_f64().unwrap_or(0.0))
    });
    grouped.truncate(50);
    serde_json::json!(grouped)
}

// Processes whose termination bugchecks Windows, logs the user out or takes
// down GridLock's own safety net. GridLock may be elevated, so the kill button
// must not be a one-click blue screen.
const UNKILLABLE: &[&str] = &[
    "system", "registry", "memory compression", "secure system",
    "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe",
    "lsass.exe", "lsaiso.exe", "gridlock-svc.exe",
];

// Async + spawn_blocking: the process-table refresh can take a while and sync
// commands run on the UI thread.
#[tauri::command]
pub async fn kill_process(pid: u32) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || kill_process_sync(pid))
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

fn kill_process_sync(pid: u32) -> serde_json::Value {
    if pid <= 4 || pid == std::process::id() {
        return serde_json::json!({ "ok": false, "error": "That process can't be ended from GridLock." });
    }
    let mut sys = SYS.lock().unwrap();
    let target = sysinfo::Pid::from_u32(pid);
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[target]), true);
    let Some(proc) = sys.process(target) else {
        return serde_json::json!({ "ok": false, "error": "Process not found" });
    };
    let name = proc.name().to_string_lossy().to_ascii_lowercase();
    if UNKILLABLE.contains(&name.as_str()) {
        return serde_json::json!({ "ok": false,
            "error": format!("{name} is a critical Windows process — ending it would crash or sign out the system.") });
    }
    serde_json::json!({ "ok": proc.kill() })
}

// Push pipeline: stream system metrics to the UI on a background thread so the
// frontend never polls. CPU/RAM/disk/uptime are cheap native reads emitted at the
// UI cadence (1 s focused). GPU stats are now read natively via NVML — still
// decoupled to ~1s since temps/clocks don't move meaningfully faster, and cached
// between refreshes. Replaces the old per-metric IPC pull loop.
pub fn spawn_metrics_emitter(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut g = gpu::GpuTelemetry::default();
        let mut mem_sys = System::new();
        let mut disks = Disks::new_with_refreshed_list();
        let mut disk = disk_usage(&mut disks);
        // Force a GPU read on the first iteration.
        let mut last_gpu = std::time::Instant::now() - std::time::Duration::from_secs(10);
        let mut last_disk = std::time::Instant::now();
        loop {
            let cpu = CPU_USAGE.load(Ordering::Relaxed);
            let ram = ram_usage(&mut mem_sys);
            // Disk fill level moves slowly — refresh it every 10 s.
            if last_disk.elapsed() >= std::time::Duration::from_secs(10) {
                disk = disk_usage(&mut disks);
                last_disk = std::time::Instant::now();
            }
            let uptime = get_uptime();
            // GPU telemetry is decoupled from the metrics cadence: it changes
            // slowly and a single NVML snapshot covers temp/usage/clocks/power.
            if last_gpu.elapsed() >= std::time::Duration::from_millis(1000) {
                g = gpu::sample();
                last_gpu = std::time::Instant::now();
            }
            let _ = app.emit(
                "metrics",
                serde_json::json!({
                    "cpu": cpu,
                    "ram": ram,
                    "disk": disk,
                    "uptime": uptime,
                    "gpu_temp": g.temp_c,
                    "gpu_usage": g.usage_pct,
                    "gpu_core_clock": g.core_clock_mhz,
                    "gpu_mem_clock": g.mem_clock_mhz,
                    "gpu_power": g.power_w,
                }),
            );
            let interval = METRICS_INTERVAL_MS.load(Ordering::Relaxed).max(50) as u64;
            std::thread::sleep(std::time::Duration::from_millis(interval));
        }
    });
}

// Frontend visibility signal: 1 s cadence when the window is focused/visible,
// 3 s when hidden or minimised to the tray. Keeps the live UI fluid without
// burning cycles while the user isn't looking.
#[tauri::command]
pub fn set_metrics_active(active: bool) {
    METRICS_INTERVAL_MS.store(if active { 1000 } else { 3000 }, Ordering::Relaxed);
}
