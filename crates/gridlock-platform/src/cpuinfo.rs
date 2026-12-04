//! Read-only CPU / AMD status for the Overclock Suite and AMD Optimizer, as
//! `{ok, rows: [{name, detail, state, severity}]}`.
//!
//! * Windows: clock cap from `CallNtPowerInformation` (legacy `power.rs`);
//!   the AMD tabs use the ported legacy `windows::amd` instead.
//! * Linux: sysfs — thermal-throttle counters, clocks, temperatures,
//!   amd-pstate mode, the X3D cache switch, microcode, amdgpu state.

use crate::Platform;
use serde_json::{Value, json};

pub fn r(name: &str, detail: impl Into<String>, state: impl Into<String>, severity: &str) -> Value {
    json!({ "name": name, "detail": detail.into(), "state": state.into(), "severity": severity })
}

#[cfg(windows)]
pub fn throttle(_p: &Platform) -> Value {
    use ::windows::Win32::System::Power::{CallNtPowerInformation, PROCESSOR_POWER_INFORMATION, ProcessorInformation};
    let n = std::thread::available_parallelism().map(|x| x.get()).unwrap_or(1);
    // SAFETY: plain-data structs, zero is a valid bit pattern.
    let mut buf: Vec<PROCESSOR_POWER_INFORMATION> = (0..n).map(|_| unsafe { std::mem::zeroed() }).collect();
    let len = (std::mem::size_of::<PROCESSOR_POWER_INFORMATION>() * n) as u32;
    // SAFETY: `buf` holds `len` bytes and outlives the call.
    let st = unsafe { CallNtPowerInformation(ProcessorInformation, None, 0, Some(buf.as_mut_ptr().cast()), len) };
    if st.is_err() {
        return json!({ "ok": false, "error": "Windows didn't report processor clocks." });
    }
    let max = buf.iter().map(|p| p.MaxMhz).max().unwrap_or(0);
    let cur = buf.iter().map(|p| p.CurrentMhz).max().unwrap_or(0);
    // MhzLimit below MaxMhz = the OS/firmware is capping the clock (thermal/power).
    let limit = buf.iter().map(|p| p.MhzLimit).min().unwrap_or(0);
    let limited = limit > 0 && limit < max;
    json!({ "ok": true, "rows": [
        r("Clock", format!("{cur} MHz now, rated {max} MHz"), format!("{cur} mhz"), "info"),
        r("Clock limit", if limited { format!("Capped at {limit} MHz by power or temperature.") } else { "No cap: the CPU may boost to its rated clock.".into() },
          if limited { "limited" } else { "clear" }, if limited { "warn" } else { "ok" }),
    ]})
}

#[cfg(target_os = "linux")]
fn read(root: &std::path::Path, p: &str) -> Option<String> {
    std::fs::read_to_string(root.join(p.trim_start_matches('/'))).ok().map(|s| s.trim().to_string())
}

#[cfg(target_os = "linux")]
fn cpu_dirs(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(root.join("sys/devices/system/cpu")) else { return Vec::new() };
    let mut v: Vec<_> = rd
        .flatten()
        .filter(|e| {
            e.file_name().to_string_lossy().strip_prefix("cpu").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// The CPU temperature sensor (coretemp / k10temp / zenpower), °C.
#[cfg(target_os = "linux")]
pub fn cpu_temp(root: &std::path::Path) -> Option<f64> {
    let rd = std::fs::read_dir(root.join("sys/class/hwmon")).ok()?;
    for e in rd.flatten() {
        let name = std::fs::read_to_string(e.path().join("name")).unwrap_or_default();
        if matches!(name.trim(), "coretemp" | "k10temp" | "zenpower") {
            let t: f64 = std::fs::read_to_string(e.path().join("temp1_input")).ok()?.trim().parse().ok()?;
            return Some(t / 1000.0);
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn throttle(p: &Platform) -> Value {
    let root = p.root();
    let cpus = cpu_dirs(root);
    let (mut core, mut pkg, mut have) = (0u64, 0u64, false);
    let mut cur_khz = 0u64;
    let mut max_khz = 0u64;
    for c in &cpus {
        let t = c.join("thermal_throttle");
        if let Some(n) = std::fs::read_to_string(t.join("core_throttle_count")).ok().and_then(|s| s.trim().parse::<u64>().ok()) {
            core += n;
            have = true;
        }
        if let Some(n) = std::fs::read_to_string(t.join("package_throttle_count")).ok().and_then(|s| s.trim().parse::<u64>().ok()) {
            pkg = pkg.max(n);
        }
        let f = c.join("cpufreq");
        cur_khz = cur_khz.max(std::fs::read_to_string(f.join("scaling_cur_freq")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0));
        max_khz = max_khz.max(std::fs::read_to_string(f.join("cpuinfo_max_freq")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0));
    }
    let mut rows = vec![r(
        "Clock",
        format!("{} MHz now (fastest core), rated {} MHz", cur_khz / 1000, max_khz / 1000),
        format!("{} mhz", cur_khz / 1000),
        "info",
    )];
    if let Some(t) = cpu_temp(root) {
        rows.push(r(
            "Temperature",
            format!("{t:.0} °C"),
            format!("{t:.0}°c"),
            if t >= 95.0 {
                "danger"
            } else if t >= 85.0 {
                "warn"
            } else {
                "ok"
            },
        ));
    }
    if have {
        let any = core + pkg > 0;
        rows.push(r(
            "Thermal throttling since boot",
            if any {
                format!("The CPU slowed itself down for heat {core} time(s) on cores and {pkg} time(s) on the package. Check cooling (dust, paste, fan curve) before raising limits.")
            } else {
                "Never — the CPU hasn't hit its temperature limit since boot.".into()
            },
            if any { "throttled" } else { "clear" },
            if any { "warn" } else { "ok" },
        ));
    } else {
        rows.push(r(
            "Thermal throttling",
            "This CPU driver doesn't expose throttle counters (they exist on Intel CPUs).",
            "unknown",
            "info",
        ));
    }
    if let Some(nt) = read(root, "/sys/devices/system/cpu/intel_pstate/no_turbo") {
        let off = nt == "1";
        rows.push(r(
            "Turbo",
            if off { "Turned off (intel_pstate no_turbo)." } else { "Allowed." },
            if off { "off" } else { "on" },
            if off { "warn" } else { "ok" },
        ));
    } else if let Some(b) = read(root, "/sys/devices/system/cpu/cpufreq/boost") {
        let off = b == "0";
        rows.push(r(
            "Turbo",
            if off { "Turned off (cpufreq boost = 0)." } else { "Allowed." },
            if off { "off" } else { "on" },
            if off { "warn" } else { "ok" },
        ));
    }
    json!({ "ok": true, "rows": rows })
}

/// Linux AMD Optimizer, Processor tab.
#[cfg(target_os = "linux")]
pub fn amd_cpu(p: &Platform) -> Value {
    let root = p.root();
    let name = p.cpu_name();
    let up = name.to_ascii_uppercase();
    let mut rows = vec![r("Processor", name.clone(), if up.contains("AMD") { "amd" } else { "not amd" }, "info")];
    let x3d = crate::winpower::x3d_kind(&name);
    rows.push(r(
        "3D V-Cache",
        match x3d {
            crate::winpower::X3dKind::None => "Not an X3D processor.",
            crate::winpower::X3dKind::SingleCcd => "Single-CCD X3D: every core has the extra cache, nothing to steer.",
            crate::winpower::X3dKind::DualCcd => {
                "Dual-CCD X3D: only one CCD has the extra cache. The kernel's amd_x3d_vcache switch (6.13+) can prefer it for games."
            }
        },
        match x3d {
            crate::winpower::X3dKind::None => "none",
            crate::winpower::X3dKind::SingleCcd => "single ccd",
            crate::winpower::X3dKind::DualCcd => "dual ccd",
        },
        "info",
    ));
    if x3d == crate::winpower::X3dKind::DualCcd {
        match crate::linux::cpu::x3d_device(root).and_then(|d| read(root, &d)) {
            Some(m) => rows.push(r("X3D mode", format!("The kernel prefers the {m} CCD for new work."), m, "ok")),
            None => rows.push(r(
                "X3D mode",
                "No amd_x3d_vcache device: needs kernel 6.13+ and the AMDI0101 ACPI device (BIOS: X3D/CPPC preferred cores on).",
                "missing",
                "warn",
            )),
        }
    }
    let status = read(root, "/sys/devices/system/cpu/amd_pstate/status");
    let driver = read(root, "/sys/devices/system/cpu/cpufreq/policy0/scaling_driver");
    rows.push(r(
        "CPU frequency driver",
        match (status.as_deref(), driver.as_deref()) {
            (Some("active"), _) => "amd-pstate in active (EPP) mode: the CPU picks its own clocks — the modern default.".to_string(),
            (Some("guided"), _) => "amd-pstate in guided mode.".to_string(),
            (Some("passive"), _) => "amd-pstate in passive mode: the kernel governor picks clocks.".to_string(),
            (_, Some(d)) => format!("{d} (amd-pstate not in use; enable CPPC in the BIOS to get it)"),
            _ => "unknown".to_string(),
        },
        status.or(driver).unwrap_or_else(|| "unknown".into()),
        "info",
    ));
    if let Some(g) = read(root, "/sys/devices/system/cpu/cpufreq/policy0/scaling_governor") {
        rows.push(r("Governor", g.clone(), g, "info"));
    }
    if let Some(e) = read(root, "/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference") {
        rows.push(r("Energy preference", e.clone(), e, "info"));
    }
    json!({ "ok": true, "rows": rows })
}

/// Linux AMD Optimizer, Graphics tab.
#[cfg(target_os = "linux")]
pub fn amd_gpu(p: &Platform) -> Value {
    let root = p.root();
    let mut rows = Vec::new();
    for g in p.gpus().iter().filter(|g| g.vendor == gridlock_gpu::Vendor::Amd) {
        let Some(card) = &g.drm_card else { continue };
        let dev = format!("/sys/class/drm/{card}/device");
        rows.push(r(&g.name, format!("driver {}", g.driver.clone().unwrap_or_default()), card.clone(), "info"));
        if let Some(l) = read(root, &format!("{dev}/power_dpm_force_performance_level")) {
            rows.push(r("Performance level", "auto lets the driver clock up and down; high pins it at maximum.", l, "info"));
        }
        if let Some(m) = read(root, &format!("{dev}/pp_power_profile_mode"))
            && let Some(active) = m.lines().find(|l| l.contains('*'))
        {
            rows.push(r(
                "Power profile",
                active.split_whitespace().nth(1).unwrap_or("").trim_end_matches('*').to_string(),
                "active",
                "info",
            ));
        }
        if let Some(v) = read(root, &format!("{dev}/vbios_version")) {
            rows.push(r("VBIOS", v.clone(), v, "info"));
        }
    }
    if rows.is_empty() {
        rows.push(r("No Radeon GPU", "No AMD graphics card was found.", "none", "info"));
    }
    json!({ "ok": true, "rows": rows })
}

/// Linux AMD Optimizer, Checks tab.
#[cfg(target_os = "linux")]
pub fn amd_checks(p: &Platform) -> Value {
    let root = p.root();
    let mut rows = Vec::new();
    let cpuinfo = read(root, "/proc/cpuinfo").unwrap_or_default();
    if let Some(m) = cpuinfo.lines().find(|l| l.starts_with("microcode")).and_then(|l| l.split(':').nth(1)) {
        rows.push(r(
            "CPU microcode",
            format!("Revision {} (updated by the amd64-microcode / linux-firmware package).", m.trim()),
            m.trim().to_string(),
            "info",
        ));
    }
    if let Some(k) = read(root, "/proc/sys/kernel/osrelease") {
        let mut it = k.split(|c: char| !c.is_ascii_digit()).map(|x| x.parse::<u32>().unwrap_or(0));
        let (maj, min) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
        let new = (maj, min) >= (6, 13);
        rows.push(r(
            "Kernel",
            if new {
                format!("{k}: has the X3D cache switch and current amd-pstate.")
            } else {
                format!("{k}: older than 6.13, so no X3D cache switch.")
            },
            k.clone(),
            if new { "ok" } else { "info" },
        ));
    }
    let smt = read(root, "/sys/devices/system/cpu/smt/control");
    if let Some(s) = smt {
        rows.push(r("SMT", "Simultaneous multithreading (two threads per core).", s, "info"));
    }
    let vulns = std::fs::read_dir(root.join("sys/devices/system/cpu/vulnerabilities"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|s| s.starts_with("Vulnerable")))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    rows.push(r(
        "CPU vulnerability mitigations",
        if vulns.is_empty() {
            "Every known CPU vulnerability is mitigated (or not affected).".to_string()
        } else {
            format!("Not mitigated: {}. Update the kernel and microcode.", vulns.join(", "))
        },
        if vulns.is_empty() { "ok" } else { "vulnerable" },
        if vulns.is_empty() { "ok" } else { "warn" },
    ));
    json!({ "ok": true, "rows": rows })
}
