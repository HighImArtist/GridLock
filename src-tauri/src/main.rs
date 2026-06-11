// GridLock v2.1.0 — Tauri Backend
// Native metrics (sysinfo) — NO PowerShell popups for monitoring
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use sysinfo::{Disks, System};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIconBuilder, TrayIconEvent, MouseButton, MouseButtonState},
    Emitter, Manager, WindowEvent,
};

#[cfg(target_os = "windows")]
const NO_WINDOW: u32 = 0x08000000;

static SYS: Lazy<Mutex<System>> = Lazy::new(|| Mutex::new(System::new_all()));

// Continuously-updated global CPU usage (percent). A single sysinfo refresh
// always reports 0 — usage is a delta between two refreshes taken at least
// MINIMUM_CPU_UPDATE_INTERVAL apart. A dedicated background sampler keeps this
// value fresh and accurate regardless of how often the UI polls it.
static CPU_USAGE: AtomicU32 = AtomicU32::new(0);

// Metrics push cadence (ms). 250 while the window is focused for a fluid live
// feel; 1000 when hidden/minimised to tray to stay near-idle. Flipped by the
// `set_metrics_active` command from the frontend's visibility listeners.
static METRICS_INTERVAL_MS: AtomicU32 = AtomicU32::new(1000);

fn spawn_cpu_sampler() {
    std::thread::spawn(|| {
        // new_all() guarantees the per-core CPU list is populated up front.
        // A bare System::new() leaves the CPU list empty, so global_cpu_usage()
        // can stay pinned at 0 — which is exactly the "CPU usage not working"
        // symptom. Prime it with a full CPU refresh before the sampling loop.
        let mut s = System::new_all();
        s.refresh_cpu_all();
        loop {
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
            s.refresh_cpu_all();
            let usage = s.global_cpu_usage().round().clamp(0.0, 100.0) as u32;
            CPU_USAGE.store(usage, Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
}

// Locate and run an nvidia-smi query, trying PATH first and then the standard
// install locations (the driver drops it in System32, older drivers in NVSMI).
// Returns the trimmed stdout of the first invocation that succeeds.
const NVSMI_CANDIDATES: [&str; 3] = [
    "nvidia-smi",
    "C:\\Windows\\System32\\nvidia-smi.exe",
    "C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvidia-smi.exe",
];

fn nvidia_smi(query_args: &str) -> Option<String> {
    for exe in NVSMI_CANDIDATES {
        let (out, _, ok) = ps(&format!("(& '{}' {} 2>$null)", exe, query_args));
        if ok && !out.trim().is_empty() {
            return Some(out.trim().to_string());
        }
    }
    None
}

// Resolve a working nvidia-smi path for write operations (where we need the
// exit status, not just stdout). Falls back to the bare name if none respond.
fn nvidia_smi_exe() -> String {
    for exe in NVSMI_CANDIDATES {
        let (_, _, ok) = ps(&format!("(& '{}' -L 2>$null)", exe));
        if ok {
            return exe.to_string();
        }
    }
    NVSMI_CANDIDATES[0].to_string()
}

fn ps(cmd: &str) -> (String, String, bool) {
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        cmd,
    ]);
    #[cfg(target_os = "windows")]
    c.creation_flags(NO_WINDOW);
    match c.output() {
        Ok(o) => (
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
            String::from_utf8_lossy(&o.stderr).trim().to_string(),
            o.status.success(),
        ),
        Err(e) => (String::new(), e.to_string(), false),
    }
}

// Run a PowerShell command and return the standard { ok, error } envelope.
fn ps_result(cmd: &str) -> serde_json::Value {
    let (_, stderr, ok) = ps(cmd);
    serde_json::json!({ "ok": ok, "error": stderr })
}

#[tauri::command]
fn get_cpu_usage() -> u32 {
    CPU_USAGE.load(Ordering::Relaxed)
}

#[tauri::command]
fn get_ram_usage() -> u32 {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_memory();
    let total = sys.total_memory() as f64;
    if total == 0.0 {
        return 0;
    }
    ((sys.used_memory() as f64 / total) * 100.0).round() as u32
}

#[tauri::command]
fn get_disk_usage() -> u32 {
    let disks = Disks::new_with_refreshed_list();
    if let Some(d) = disks.list().first() {
        let total = d.total_space() as f64;
        if total == 0.0 {
            return 0;
        }
        let used = total - d.available_space() as f64;
        return ((used / total) * 100.0).round() as u32;
    }
    0
}

#[tauri::command]
fn get_gpu_temp() -> u32 {
    nvidia_smi("--query-gpu=temperature.gpu --format=csv,noheader,nounits")
        .and_then(|o| o.lines().next().map(|l| l.trim().to_string()))
        .and_then(|l| l.parse().ok())
        .unwrap_or(0)
}

#[tauri::command]
fn get_gpu_usage() -> u32 {
    nvidia_smi("--query-gpu=utilization.gpu --format=csv,noheader,nounits")
        .and_then(|o| {
            o.lines()
                .next()
                .map(|l| l.replace('%', "").trim().to_string())
        })
        .and_then(|l| l.parse().ok())
        .unwrap_or(0)
}

#[tauri::command]
fn get_uptime() -> String {
    let secs = System::uptime();
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

// Detect the primary GPU's marketing name and VRAM in GB. Prefers nvidia-smi
// (reports real VRAM and the full "NVIDIA GeForce RTX 3060" name) and falls
// back to WMI. NOTE: WMI's Win32_VideoController.AdapterRAM is a 32-bit field
// that overflows/caps at 4 GB for larger cards, so nvidia-smi is authoritative
// for VRAM whenever it is present.
fn detect_gpu() -> (String, u32) {
    // nvidia-smi: name + total memory (MiB).
    if let Some(nv) = nvidia_smi("--query-gpu=name,memory.total --format=csv,noheader,nounits") {
        if let Some(line) = nv.lines().next() {
            let parts: Vec<&str> = line.split(',').collect();
            let name = parts
                .get(0)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let vram_mib = parts
                .get(1)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(0.0);
            let vram_gb = (vram_mib / 1024.0).round() as u32;
            if !name.is_empty() {
                return (name, vram_gb);
            }
        }
    }
    // WMI fallback for the name (works for any vendor: AMD, Intel, NVIDIA).
    let (gpu, _, _) = ps("(Get-CimInstance Win32_VideoController | Where-Object { $_.AdapterRAM -gt 0 } | Sort-Object AdapterRAM -Descending | Select-Object -First 1).Name");

    // VRAM via the 64-bit registry value (HardwareInformation.qwMemorySize).
    // Win32_VideoController.AdapterRAM is a signed 32-bit field that caps at
    // 4 GB, so the registry is the only reliable WMI-era source for big cards.
    let (qw, _, _) = ps(
        "$best=0; Get-ChildItem 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}' -ErrorAction SilentlyContinue | ForEach-Object { $v=(Get-ItemProperty $_.PSPath -Name 'HardwareInformation.qwMemorySize' -ErrorAction SilentlyContinue).'HardwareInformation.qwMemorySize'; if ($v -and $v -gt $best) { $best=$v } }; if ($best -gt 0) { [math]::Round($best/1GB) } else { 0 }"
    );
    let mut vram = qw
        .lines()
        .next()
        .unwrap_or("0")
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    if vram == 0 {
        // Last resort: AdapterRAM (capped, but better than nothing for small cards).
        let (gpu_mem, _, _) = ps("[math]::Round((Get-CimInstance Win32_VideoController | Where-Object { $_.AdapterRAM -gt 0 } | Sort-Object AdapterRAM -Descending | Select-Object -First 1).AdapterRAM / 1GB)");
        vram = gpu_mem.trim().parse::<u32>().unwrap_or(0);
    }
    (
        if gpu.trim().is_empty() {
            "Unknown GPU".into()
        } else {
            gpu.trim().to_string()
        },
        vram,
    )
}

#[tauri::command]
fn get_hardware_info() -> serde_json::Value {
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

#[tauri::command]
fn get_processes() -> serde_json::Value {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);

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
            .partial_cmp(&a["ram"].as_f64().unwrap_or(0.0))
            .unwrap()
    });
    grouped.truncate(50);
    serde_json::json!(grouped)
}

#[tauri::command]
fn apply_registry(key: String, name: String, value: String, kind: String) -> serde_json::Value {
    let allowed = [
        "HKCU:\\",
        "HKLM:\\SYSTEM\\CurrentControlSet",
        "HKLM:\\SOFTWARE\\Policies",
        "HKLM:\\SOFTWARE\\Microsoft\\Windows",
    ];
    if !allowed.iter().any(|p| key.starts_with(p)) {
        return serde_json::json!({ "ok": false, "error": "Registry path not in allowlist" });
    }
    let safe_key = key.replace('\'', "");
    let safe_name = name.replace('\'', "");
    // The value is the only field PowerShell would otherwise see unquoted:
    // DWords must parse as integers, strings are single-quoted with '' escaping
    // so no frontend input can ever break out into the command stream.
    let (safe_val, ktype) = if kind == "string" {
        (format!("'{}'", value.replace('\'', "''")), "String")
    } else {
        match value.trim().parse::<i64>() {
            Ok(n) => (n.to_string(), "DWord"),
            Err(_) => {
                return serde_json::json!({ "ok": false, "error": "DWord value must be an integer" })
            }
        }
    };
    let cmd = format!(
        "if (-not (Test-Path '{0}')) {{ New-Item -Path '{0}' -Force | Out-Null }}; Set-ItemProperty -Path '{0}' -Name '{1}' -Value {2} -Type {3} -Force",
        safe_key, safe_name, safe_val, ktype
    );
    ps_result(&cmd)
}

#[tauri::command]
async fn scan_security() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
    let (def, _, _) = ps("(Get-MpComputerStatus).RealTimeProtectionEnabled");
    // All firewall profiles must be enabled to count as protected.
    let (fw, _, _) = ps(
        "(Get-NetFirewallProfile | Where-Object { $_.Enabled -eq $false } | Measure-Object).Count",
    );
    let (smb1, _, _) = ps("(Get-SmbServerConfiguration).EnableSMB1Protocol");
    let (uac, _, _) = ps("(Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System').EnableLUA");
    let defender = def.to_lowercase().contains("true");
    let firewall = fw.trim() == "0"; // zero disabled profiles == all on
    let smb1_on = smb1.to_lowercase().contains("true");
    let uac_on = uac.trim() == "1";

    let mut score = 40u32;
    let mut issues: Vec<String> = vec![];
    if defender {
        score += 25;
    } else {
        issues.push("Windows Defender real-time protection disabled".into());
    }
    if firewall {
        score += 20;
    } else {
        issues.push("One or more firewall profiles disabled".into());
    }
    if !smb1_on {
        score += 10;
    } else {
        issues.push("SMBv1 is enabled — legacy vulnerability".into());
    }
    if uac_on {
        score += 5;
    } else {
        issues.push("User Account Control (UAC) is disabled".into());
    }
    serde_json::json!({
        "score": score.min(100), "issues": issues,
        "defender": defender, "firewall": firewall, "smb1": smb1_on, "uac": uac_on
    })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Live Windows Security posture — the exact signals the built-in Windows Security
/// app surfaces: Defender real-time/AV/antispyware/NIS, tamper protection,
/// signature freshness, last scan age, the three firewall profiles, memory
/// integrity (core isolation), UAC, and recent Defender threat names. Collected in
/// a single PowerShell spawn that emits compact JSON, parsed verbatim. Unlike the
/// old frontend "protection stack", every field here is independently verifiable.
#[tauri::command]
async fn get_security_status() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
    // Single round-trip: every probe runs in one hidden PowerShell, serialized via
    // ConvertTo-Json. `threats` is joined to a string to dodge PS's single-element
    // array-unwrap quirk. [bool]/[int] casts force stable JSON scalar types.
    const SCRIPT: &str = r#"$ErrorActionPreference='SilentlyContinue'
$mp = Get-MpComputerStatus
$ci = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity').Enabled
$uac = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System').EnableLUA
$t = @(Get-MpThreat | Sort-Object InitialDetectionTime -Descending | Select-Object -First 5 | ForEach-Object { $_.ThreatName })
[PSCustomObject]@{
  realtime=[bool]$mp.RealTimeProtectionEnabled
  antivirus=[bool]$mp.AntivirusEnabled
  antispyware=[bool]$mp.AntispywareEnabled
  nis=[bool]$mp.NISEnabled
  tamper=[bool]$mp.IsTamperProtected
  sig_age=[int]$mp.AntivirusSignatureAge
  sig_version="$($mp.AntivirusSignatureVersion)"
  quick_scan_age=[int]$mp.QuickScanAge
  full_scan_age=[int]$mp.FullScanAge
  fw_domain=[bool]((Get-NetFirewallProfile -Name Domain).Enabled)
  fw_private=[bool]((Get-NetFirewallProfile -Name Private).Enabled)
  fw_public=[bool]((Get-NetFirewallProfile -Name Public).Enabled)
  memory_integrity=($ci -eq 1)
  uac=($uac -eq 1)
  threats=($t -join '; ')
  threat_count=$t.Count
} | ConvertTo-Json -Compress"#;
    let (out, err, ok) = ps(SCRIPT);
    if !ok || out.is_empty() {
        return serde_json::json!({ "ok": false, "error": if err.is_empty() { "no output".into() } else { err } });
    }
    match serde_json::from_str::<serde_json::Value>(&out) {
        Ok(mut v) => {
            if let Some(obj) = v.as_object_mut() {
                obj.insert("ok".into(), serde_json::Value::Bool(true));
            }
            v
        }
        Err(e) => serde_json::json!({ "ok": false, "error": format!("parse error: {e}") }),
    }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command]
fn apply_hardening(action: String) -> serde_json::Value {
    let cmd = match action.as_str() {
        "disable_smb1" => "Set-SmbServerConfiguration -EnableSMB1Protocol $false -Force",
        "enable_defender" => "Set-MpPreference -DisableRealtimeMonitoring $false",
        "enable_firewall" => "Set-NetFirewallProfile -Profile Domain,Public,Private -Enabled True",
        "disable_remote" => "Set-ItemProperty -Path 'HKLM:\\System\\CurrentControlSet\\Control\\Terminal Server' -Name 'fDenyTSConnections' -Value 1",
        _ => return serde_json::json!({ "ok": false, "error": "Unknown action" }),
    };
    ps_result(cmd)
}

// Trigger a real Microsoft Defender scan (QuickScan by default, FullScan when
// `full` is true), then report any threats Defender has detected.
// Estimated scan duration (seconds) derived from the last scan of this type.
// Used by the UI to drive a progress bar + ETA. Falls back to a sane default
// when Defender has no prior scan recorded.
#[tauri::command]
async fn defender_eta(full: bool) -> u64 {
    tauri::async_runtime::spawn_blocking(move || {
    let (start, end, default) = if full {
        ("FullScanStartTime", "FullScanEndTime", 1800u64)
    } else {
        ("QuickScanStartTime", "QuickScanEndTime", 120u64)
    };
    let cmd = format!(
        "$s = Get-MpComputerStatus; \
         if ($s.{0} -and $s.{1} -and $s.{1} -gt $s.{0}) \
            {{ [int]($s.{1} - $s.{0}).TotalSeconds }} else {{ 0 }}",
        start, end
    );
    let (out, _, ok) = ps(&cmd);
    if ok {
        match out.trim().parse::<u64>() {
            Ok(n) if n > 0 => n,
            _ => default,
        }
    } else {
        default
    }
    })
    .await
    .unwrap_or(if full { 1800 } else { 120 })
}

// async + spawn_blocking: a full Defender scan runs for many minutes. A sync
// command would block Tauri's main thread and the OS would kill the app as
// "Not Responding". Running it on a blocking worker keeps the UI alive.
#[tauri::command]
async fn defender_scan(full: bool) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let scan_type = if full { "FullScan" } else { "QuickScan" };
        // -ErrorAction Stop makes Start-MpScan failures terminating so they
        // surface as a non-zero exit (e.g. "a scan is already in progress")
        // instead of silently exiting 0 and looking like a clean result.
        let cmd = format!(
            "Start-MpScan -ScanType {} -ErrorAction Stop; \
             $t = Get-MpThreatDetection -ErrorAction SilentlyContinue | \
                  Sort-Object InitialDetectionTime -Descending; \
             ($t | Select-Object -First 10 -ExpandProperty ThreatID | \
                  ForEach-Object {{ (Get-MpThreat -ThreatID $_).ThreatName }}) -join '|'",
            scan_type
        );
        let (out, stderr, ok) = ps(&cmd);
        if !ok {
            let msg = if stderr.contains("already in progress") {
                "A Defender scan is already running — wait for it to finish."
            } else {
                "Scan could not start (admin rights / Defender required)."
            };
            return serde_json::json!({ "ok": false, "error": stderr, "msg": msg });
        }
        let threats: Vec<&str> = out
            .lines()
            .flat_map(|l| l.split('|'))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        serde_json::json!({
            "ok": true, "scan_type": scan_type,
            "threats": threats, "threat_count": threats.len(),
            "clean": threats.is_empty()
        })
    })
    .await
    .unwrap_or_else(|e| {
        serde_json::json!({ "ok": false,
        "error": e.to_string(), "msg": "Scan worker failed" })
    })
}

#[tauri::command]
fn vpn_connect(server: String) -> serde_json::Value {
    let safe = server
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>();
    let conf = format!("C:\\ProgramData\\GridLock\\vpn\\{}.conf", safe);
    if !std::path::Path::new(&conf).exists() {
        return serde_json::json!({ "ok": false, "error": "No config imported for this server" });
    }
    let cmd = format!(
        "& 'C:\\Program Files\\WireGuard\\wireguard.exe' /installtunnelservice '{}'",
        conf
    );
    let (_, stderr, ok) = ps(&cmd);
    serde_json::json!({ "ok": ok, "error": stderr, "ip": "tunnel-active" })
}

#[tauri::command]
fn vpn_disconnect() -> serde_json::Value {
    let (_, _, _) = ps(
        "Get-Service -Name 'WireGuardTunnel*' | Stop-Service -Force -ErrorAction SilentlyContinue",
    );
    serde_json::json!({ "ok": true })
}

#[tauri::command]
fn vpn_killswitch(enable: bool) -> serde_json::Value {
    let cmd = if enable {
        "New-NetFirewallRule -DisplayName 'GridLockKillSwitch' -Direction Outbound -Action Block -RemoteAddress Any -Enabled True -ErrorAction SilentlyContinue"
    } else {
        "Remove-NetFirewallRule -DisplayName 'GridLockKillSwitch' -ErrorAction SilentlyContinue"
    };
    ps_result(cmd)
}

#[tauri::command]
fn import_wg_config(raw: String, name: String) -> serde_json::Value {
    let clean: String = raw
        .chars()
        .filter(|c| (*c >= ' ' && *c <= '~') || *c == '\n' || *c == '\r')
        .collect();
    if !clean.contains("[Interface]") || !clean.contains("[Peer]") {
        return serde_json::json!({ "ok": false, "error": "Invalid WireGuard config structure" });
    }
    let safe = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>();
    let dir = "C:\\ProgramData\\GridLock\\vpn";
    let _ = std::fs::create_dir_all(dir);
    let path = format!(
        "{}\\{}.conf",
        dir,
        if safe.is_empty() {
            "imported".to_string()
        } else {
            safe
        }
    );
    match std::fs::write(&path, clean) {
        Ok(_) => serde_json::json!({ "ok": true, "path": path }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    }
}

#[tauri::command]
fn apply_oc_profile(profile: String) -> serde_json::Value {
    let cmd = match profile.as_str() {
        "performance" => "powercfg -setactive SCHEME_MIN; powercfg -change -monitor-timeout-ac 30; powercfg -change -disk-timeout-ac 0; powercfg -change -standby-timeout-ac 0",
        "balanced" => "powercfg -setactive SCHEME_BALANCED",
        "ultra" => "powercfg -duplicatescheme e9a42b02-d5df-448d-aa00-03f14749eb61 2>$null; powercfg -setactive e9a42b02-d5df-448d-aa00-03f14749eb61",
        _ => return serde_json::json!({ "ok": false, "error": "Unknown profile" }),
    };
    let (_, stderr, ok) = ps(cmd);
    serde_json::json!({ "ok": ok, "error": stderr, "msg": "Power profile applied" })
}

#[tauri::command]
fn run_repair(target: String) -> serde_json::Value {
    let cmd = match target.as_str() {
        "sfc" => "sfc /scannow",
        "dism" => "DISM /Online /Cleanup-Image /RestoreHealth",
        "network" => "ipconfig /flushdns; netsh winsock reset; netsh int ip reset",
        "windows_update" => "net stop wuauserv; net stop bits; net start wuauserv; net start bits",
        "disk" => "chkdsk C: /scan",
        _ => return serde_json::json!({ "ok": false, "error": "Unknown repair target" }),
    };
    let (stdout, stderr, ok) = ps(cmd);
    serde_json::json!({ "ok": ok, "stdout": stdout, "stderr": stderr })
}

// ════════════════════════════════════════════════════════════
// FILE SCANNER — signature, hash, entropy, PE inspection
// ════════════════════════════════════════════════════════════
// VirusTotal API key — injected at compile time from src-tauri/.env (gitignored).
const VT_API_KEY: &str = match option_env!("VT_API_KEY") {
    Some(k) => k,
    None => "",
};

// Known-good SHA256 hashes (lowercase). A match drops risk by 100 → always LOW.
// Extend this list with hashes you have personally verified as trusted.
const WHITELISTED_HASHES: &[&str] = &[];

// Substrings (lowercase) identifying highly-trusted publishers in the cert subject.
const TRUSTED_SIGNERS: &[&str] = &[
    "microsoft corporation",
    "microsoft windows",
    "google llc",
    "google inc",
    "apple inc",
    "amazon",
    "mozilla",
    "intel",
    "nvidia",
    "advanced micro devices",
    "valve",
    "adobe",
    "oracle",
    "dell",
    "hewlett",
    "lenovo",
    "canonical",
];

// Async + spawn_blocking: this spawns PowerShell (Authenticode) and a VT HTTP
// lookup, which would freeze the window for seconds on the main thread.
#[tauri::command]
async fn scan_file(path: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || scan_file_sync(path))
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

fn scan_file_sync(path: String) -> serde_json::Value {
    let p = std::path::Path::new(&path);
    if !p.exists() {
        return serde_json::json!({ "ok": false, "error": "File not found" });
    }
    let meta = std::fs::metadata(&path).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);

    // SHA256 hash (native)
    let hash = sha256_file(&path).unwrap_or_default();

    // Authenticode signature via hidden PS
    let ps_path = path.replace('\'', "''");
    let sig_cmd = format!("(Get-AuthenticodeSignature '{}').Status", ps_path);
    let (sig_status, _, _) = ps(&sig_cmd);
    let signer_cmd = format!(
        "(Get-AuthenticodeSignature '{}').SignerCertificate.Subject",
        ps_path
    );
    let (signer, _, _) = ps(&signer_cmd);

    // Entropy (packing indicator)
    let entropy = file_entropy(&path);

    // PE check — read first 2 bytes for MZ header
    let is_pe = read_mz_header(&path);

    let signed = sig_status.to_lowercase() == "valid";
    let signer_lc = signer.to_lowercase();
    let trusted_signer = signed && TRUSTED_SIGNERS.iter().any(|s| signer_lc.contains(s));
    let whitelisted = !hash.is_empty()
        && WHITELISTED_HASHES
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&hash));

    // VirusTotal hash reputation lookup (free tier: 4 req/min)
    let vt = vt_lookup(&hash);

    // ── Weighted risk scoring (can go negative) ───────────────
    let mut risk: i32 = 0;
    let mut findings: Vec<String> = vec![];

    if entropy > 5.50 {
        risk += 30;
        findings.push(format!(
            "High entropy ({:.2}) — likely packed/encrypted",
            entropy
        ));
    }
    if is_pe {
        risk += 5;
        findings.push("PE executable".into());
    }
    if signed {
        risk -= 40;
        findings.push("Valid digital signature".into());
        if trusted_signer {
            risk -= 20;
            findings.push("Signed by a trusted publisher".into());
        }
    } else {
        findings.push(format!(
            "No valid Authenticode signature (status: {})",
            if sig_status.is_empty() {
                "unknown"
            } else {
                &sig_status
            }
        ));
    }
    if whitelisted {
        risk -= 100;
        findings.push("Hash is on the trusted whitelist".into());
    }

    // VirusTotal: malicious detections are a strong positive signal of risk
    let mut vt_malicious = 0u32;
    let mut vt_total = 0u32;
    let vt_status = match &vt {
        VtResult::Found {
            malicious,
            suspicious,
            total,
        } => {
            vt_malicious = malicious + suspicious;
            vt_total = *total;
            if vt_malicious > 0 {
                risk += 60 + (vt_malicious as i32 * 5);
                findings.push(format!(
                    "VirusTotal: {}/{} engines flagged this file",
                    vt_malicious, vt_total
                ));
            } else {
                risk -= 10;
                findings.push(format!("VirusTotal: clean ({} engines)", vt_total));
            }
            "found"
        }
        VtResult::NotFound => {
            findings.push("VirusTotal: hash not previously seen".into());
            "unknown"
        }
        VtResult::RateLimited => {
            findings.push("VirusTotal: rate limit reached (4/min) — try again shortly".into());
            "rate_limited"
        }
        VtResult::Unavailable => "unavailable",
    };

    // Thresholds: <21 LOW/safe · 21–50 MEDIUM · 51+ HIGH
    let risk_label = if risk >= 51 {
        "HIGH"
    } else if risk >= 21 {
        "MEDIUM"
    } else {
        "LOW"
    };
    let display_risk = risk.clamp(0, 100);

    serde_json::json!({
        "ok": true,
        "path": path,
        "size": size,
        "sha256": hash,
        "signature": sig_status,
        "signer": signer,
        "signed": signed,
        "trusted_signer": trusted_signer,
        "whitelisted": whitelisted,
        "entropy": (entropy * 100.0).round() / 100.0,
        "is_pe": is_pe,
        "risk_raw": risk,
        "risk": display_risk,
        "risk_label": risk_label,
        "vt_status": vt_status,
        "vt_malicious": vt_malicious,
        "vt_total": vt_total,
        "findings": findings
    })
}

enum VtResult {
    Found {
        malicious: u32,
        suspicious: u32,
        total: u32,
    },
    NotFound,
    RateLimited,
    Unavailable,
}

// Extract (malicious, suspicious, harmless, undetected) from a VT stats object.
fn vt_stats(stats: &serde_json::Value) -> (u32, u32, u32, u32) {
    let g = |k: &str| stats[k].as_u64().unwrap_or(0) as u32;
    (
        g("malicious"),
        g("suspicious"),
        g("harmless"),
        g("undetected"),
    )
}

// Simple in-process throttle: VirusTotal free tier allows 4 requests / minute.
static VT_CALLS: Lazy<Mutex<Vec<std::time::Instant>>> = Lazy::new(|| Mutex::new(Vec::new()));

// Consume one token from the shared 4-per-60s budget. Returns false if spent.
fn vt_take_token() -> bool {
    let mut calls = VT_CALLS.lock().unwrap();
    let now = std::time::Instant::now();
    calls.retain(|t| now.duration_since(*t).as_secs() < 60);
    if calls.len() >= 4 {
        return false;
    }
    calls.push(now);
    true
}

fn vt_lookup(hash: &str) -> VtResult {
    if VT_API_KEY.is_empty() || hash.is_empty() {
        return VtResult::Unavailable;
    }
    if !vt_take_token() {
        return VtResult::RateLimited;
    }

    let url = format!("https://www.virustotal.com/api/v3/files/{}", hash);
    let resp = ureq::get(&url)
        .set("x-apikey", VT_API_KEY)
        .timeout(std::time::Duration::from_secs(15))
        .call();

    match resp {
        Ok(r) => {
            let json: serde_json::Value = match r.into_json() {
                Ok(j) => j,
                Err(_) => return VtResult::Unavailable,
            };
            let (malicious, suspicious, harmless, undetected) =
                vt_stats(&json["data"]["attributes"]["last_analysis_stats"]);
            let total = malicious + suspicious + harmless + undetected;
            VtResult::Found {
                malicious,
                suspicious,
                total,
            }
        }
        Err(ureq::Error::Status(404, _)) => VtResult::NotFound,
        Err(ureq::Error::Status(429, _)) => VtResult::RateLimited,
        Err(_) => VtResult::Unavailable,
    }
}

// VirusTotal v3 URL reputation scan. Uses the compiled-in key (never exposed to
// the frontend). Submits the URL, then polls the analysis until completed.
#[tauri::command]
async fn scan_url(url: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
    if VT_API_KEY.is_empty() {
        return serde_json::json!({ "ok": false, "status": "unavailable",
            "error": "URL scanner is offline" });
    }
    // Strict validation — must be a clean http(s) URL with no whitespace/control chars.
    let valid = (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    if !valid {
        return serde_json::json!({ "ok": false, "status": "error",
            "error": "Invalid URL — must start with http:// or https://" });
    }

    if !vt_take_token() {
        return serde_json::json!({ "ok": false, "status": "rate_limited",
            "error": "VirusTotal free-tier limit (4/min) reached — try again shortly" });
    }

    // 1) Submit the URL for analysis.
    let submit = ureq::post("https://www.virustotal.com/api/v3/urls")
        .set("x-apikey", VT_API_KEY)
        .timeout(std::time::Duration::from_secs(20))
        .send_form(&[("url", url.as_str())]);

    let analysis_id = match submit {
        Ok(r) => match r.into_json::<serde_json::Value>() {
            Ok(j) => j["data"]["id"].as_str().map(|s| s.to_string()),
            Err(_) => None,
        },
        Err(ureq::Error::Status(401, _)) => {
            return serde_json::json!({ "ok": false, "status": "error",
                "error": "Scanner authentication failed" });
        }
        Err(ureq::Error::Status(429, _)) => {
            return serde_json::json!({ "ok": false, "status": "rate_limited",
                "error": "VirusTotal returned HTTP 429 (quota exceeded)" });
        }
        Err(e) => {
            return serde_json::json!({ "ok": false, "status": "error",
                "error": format!("Network error: {}", e) });
        }
    };
    let id = match analysis_id {
        Some(i) => i,
        None => {
            return serde_json::json!({ "ok": false, "status": "error",
            "error": "Unexpected VirusTotal response" })
        }
    };

    // 2) Poll the analysis until completed (cap polls to respect the budget).
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_secs(3));
        if !vt_take_token() {
            break;
        }
        let report = ureq::get(&format!(
            "https://www.virustotal.com/api/v3/analyses/{}",
            id
        ))
        .set("x-apikey", VT_API_KEY)
        .timeout(std::time::Duration::from_secs(20))
        .call();
        if let Ok(r) = report {
            if let Ok(j) = r.into_json::<serde_json::Value>() {
                let attr = &j["data"]["attributes"];
                if attr["status"].as_str() == Some("completed") {
                    let (malicious, suspicious, harmless, undetected) = vt_stats(&attr["stats"]);
                    let verdict = if malicious > 0 {
                        "MALICIOUS"
                    } else if suspicious > 0 {
                        "SUSPICIOUS"
                    } else {
                        "CLEAN"
                    };
                    return serde_json::json!({
                        "ok": true, "status": "completed", "url": url, "verdict": verdict,
                        "malicious": malicious, "suspicious": suspicious,
                        "harmless": harmless, "undetected": undetected
                    });
                }
            }
        }
    }
    serde_json::json!({ "ok": true, "status": "queued", "url": url,
        "error": "Analysis queued at VirusTotal — re-scan in a moment for the verdict" })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "status": "error", "error": e.to_string() }))
}

// ════════════════════════════════════════════════════════════
// API VAULT — Anthropic BYO key in Windows Credential Manager
// ════════════════════════════════════════════════════════════
// The key is written to / read from the OS credential store (DPAPI-backed) and
// NEVER returned to the frontend: status exposes only a masked hint, and all
// Anthropic traffic goes through the blind `ai_chat` proxy below.
const VAULT_SERVICE: &str = "GridLock";
const VAULT_USER: &str = "anthropic_api_key";

fn vault_entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(VAULT_SERVICE, VAULT_USER).map_err(|e| e.to_string())
}

fn vault_read_key() -> Option<String> {
    vault_entry().ok()?.get_password().ok()
}

// Masked hint shown in the UI: "sk-ant-…wxyz" — never the key itself.
fn key_hint(key: &str) -> String {
    let tail: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("sk-ant-…{}", tail)
}

#[tauri::command]
fn vault_set_key(key: String) -> serde_json::Value {
    let key = key.trim().to_string();
    if !key.starts_with("sk-ant-") || key.len() < 20 || key.len() > 512
        || key.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return serde_json::json!({ "ok": false,
            "error": "That doesn't look like an Anthropic API key (expected sk-ant-…)" });
    }
    match vault_entry().and_then(|e| e.set_password(&key).map_err(|e| e.to_string())) {
        Ok(_) => serde_json::json!({ "ok": true, "present": true, "hint": key_hint(&key) }),
        Err(e) => serde_json::json!({ "ok": false, "error": format!("Credential Manager: {e}") }),
    }
}

#[tauri::command]
fn vault_key_status() -> serde_json::Value {
    match vault_read_key() {
        Some(k) => serde_json::json!({ "ok": true, "present": true, "hint": key_hint(&k) }),
        None => serde_json::json!({ "ok": true, "present": false }),
    }
}

#[tauri::command]
fn vault_delete_key() -> serde_json::Value {
    match vault_entry().and_then(|e| e.delete_credential().map_err(|e| e.to_string())) {
        Ok(_) => serde_json::json!({ "ok": true, "present": false }),
        Err(e) => serde_json::json!({ "ok": false, "error": format!("Credential Manager: {e}") }),
    }
}

// Blind proxy to the Anthropic Messages API: the frontend sends the chat
// history, Rust attaches the vaulted key server-side. Key never crosses IPC.
#[tauri::command]
async fn ai_chat(messages: Vec<serde_json::Value>) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
    let key = match vault_read_key() {
        Some(k) => k,
        None => return serde_json::json!({ "ok": false, "status": "no_key",
            "error": "No API key in the vault — add your Anthropic key first." }),
    };
    // Validate the history shape: only role/content pairs pass through.
    let msgs: Vec<serde_json::Value> = messages
        .iter()
        .filter_map(|m| {
            let role = m["role"].as_str()?;
            let content = m["content"].as_str()?;
            if (role == "user" || role == "assistant") && !content.is_empty() {
                Some(serde_json::json!({ "role": role, "content": content }))
            } else {
                None
            }
        })
        .collect();
    if msgs.is_empty() {
        return serde_json::json!({ "ok": false, "status": "error", "error": "Empty prompt" });
    }
    let body = serde_json::json!({
        "model": "claude-opus-4-8",
        "max_tokens": 2048,
        "system": "You are GridLock's built-in assistant inside a Windows optimizer & security app. Be concise and practical; answer questions about Windows performance, security hardening, processes, and the user's PC.",
        "messages": msgs,
    });
    let resp = ureq::post("https://api.anthropic.com/v1/messages")
        .set("x-api-key", &key)
        .set("anthropic-version", "2023-06-01")
        .set("content-type", "application/json")
        .timeout(std::time::Duration::from_secs(120))
        .send_json(body);
    match resp {
        Ok(r) => match r.into_json::<serde_json::Value>() {
            Ok(j) => {
                let text: String = j["content"]
                    .as_array()
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter(|b| b["type"] == "text")
                            .filter_map(|b| b["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                if text.is_empty() {
                    serde_json::json!({ "ok": false, "status": "error",
                        "error": "Empty response from the model" })
                } else {
                    serde_json::json!({ "ok": true, "status": "completed", "text": text,
                        "model": j["model"] })
                }
            }
            Err(e) => serde_json::json!({ "ok": false, "status": "error",
                "error": format!("Bad response: {e}") }),
        },
        Err(ureq::Error::Status(401, _)) => serde_json::json!({ "ok": false, "status": "bad_key",
            "error": "Anthropic rejected the key (401) — re-enter your API key." }),
        Err(ureq::Error::Status(429, _)) => serde_json::json!({ "ok": false, "status": "rate_limited",
            "error": "Rate limited by the Anthropic API — wait a moment and retry." }),
        Err(ureq::Error::Status(code, r)) => {
            let detail = r.into_json::<serde_json::Value>().ok()
                .and_then(|j| j["error"]["message"].as_str().map(String::from))
                .unwrap_or_default();
            serde_json::json!({ "ok": false, "status": "error",
                "error": format!("API error {code}: {detail}") })
        }
        Err(e) => serde_json::json!({ "ok": false, "status": "error",
            "error": format!("Network error: {e}") }),
    }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "status": "error", "error": e.to_string() }))
}

fn sha256_file(path: &str) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(format!("{:x}", hasher.finalize()))
}

fn file_entropy(path: &str) -> f64 {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return 0.0,
    };
    let mut counts = [0u64; 256];
    let mut total = 0u64;
    let mut buf = [0u8; 8192];
    // Sample up to ~1MB for speed
    let mut read_total = 0u64;
    loop {
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            counts[b as usize] += 1;
            total += 1;
        }
        read_total += n as u64;
        if read_total > 1_000_000 {
            break;
        }
    }
    if total == 0 {
        return 0.0;
    }
    let mut entropy = 0.0;
    for &c in &counts {
        if c > 0 {
            let prob = c as f64 / total as f64;
            entropy -= prob * prob.log2();
        }
    }
    entropy
}

fn read_mz_header(path: &str) -> bool {
    use std::io::Read;
    if let Ok(mut f) = std::fs::File::open(path) {
        let mut sig = [0u8; 2];
        if f.read_exact(&mut sig).is_ok() {
            return sig == [0x4D, 0x5A]; // "MZ"
        }
    }
    false
}

// ════════════════════════════════════════════════════════════
// EXE/MSI INTERCEPTOR — in-process notify watcher + WinVerifyTrust + TOCTOU lock
// ════════════════════════════════════════════════════════════
// Replaces the legacy PowerShell scheduled-task watcher: no persistent external
// process, no script on disk, no Register-WmiEvent. A `notify` (ReadDirectory-
// ChangesW) watcher on Downloads + Desktop catches new .exe/.msi files, locks
// each one against modification, validates its Authenticode signature natively,
// and streams a verdict to the UI as a `security_event`.

// Live watcher handle; Some(_) while armed. Dropping it tears down the
// underlying directory subscriptions.
static INTERCEPTOR: Lazy<Mutex<Option<notify::RecommendedWatcher>>> =
    Lazy::new(|| Mutex::new(None));

// ReadDirectoryChangesW fires Create + several Modify/Rename events for a
// single download — analyze each path at most once per window.
static INTERCEPT_SEEN: Lazy<Mutex<std::collections::HashMap<std::path::PathBuf, std::time::Instant>>> =
    Lazy::new(|| Mutex::new(std::collections::HashMap::new()));

const INTERCEPT_DEBOUNCE_SECS: u64 = 20;

fn emit_security_event(app: &tauri::AppHandle, action: &str, detail: &str, level: &str) {
    let _ = app.emit(
        "security_event",
        serde_json::json!({ "action": action, "detail": detail, "level": level }),
    );
}

// Directories the interceptor guards — where browsers drop new binaries.
fn watch_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        for sub in ["Downloads", "Desktop"] {
            let d = std::path::Path::new(&profile).join(sub);
            if d.is_dir() {
                dirs.push(d);
            }
        }
    }
    dirs
}

// TOCTOU guard: open with FILE_SHARE_READ only, so no other process can write,
// rename, or delete the file while we hold the handle — the bytes we hash and
// the bytes WinVerifyTrust validates are the bytes that stay on disk after the
// verdict. Retries while the browser still holds its own write handle finishing
// the download; bails if the file disappears (e.g. a .crdownload swap).
fn lock_deny_write(path: &std::path::Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    for _ in 0..30 {
        match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
        {
            Ok(f) => return Some(f),
            Err(_) => {
                if !path.exists() {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(1000));
            }
        }
    }
    None
}

// SHA256 + entropy (first 1MB, same budget as file_entropy) + MZ header in one
// streaming pass over the LOCKED handle — never re-opens by path.
fn analyze_locked(file: &mut std::fs::File) -> (String, f64, bool, u64) {
    use std::io::{Read, Seek};
    let _ = file.seek(std::io::SeekFrom::Start(0));
    let mut hasher = Sha256::new();
    let mut counts = [0u64; 256];
    let mut entropy_seen = 0usize;
    let mut first2 = [0u8; 2];
    let mut got = 0usize;
    let mut total = 0u64;
    let mut buf = [0u8; 65536];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        hasher.update(&buf[..n]);
        while got < 2 && got < n {
            first2[got] = buf[got];
            got += 1;
        }
        if entropy_seen < 1_000_000 {
            let take = n.min(1_000_000 - entropy_seen);
            for &b in &buf[..take] {
                counts[b as usize] += 1;
            }
            entropy_seen += take;
        }
        total += n as u64;
    }
    let mut entropy = 0.0;
    if entropy_seen > 0 {
        for &c in &counts {
            if c > 0 {
                let prob = c as f64 / entropy_seen as f64;
                entropy -= prob * prob.log2();
            }
        }
    }
    let is_pe = got == 2 && first2 == [0x4D, 0x5A];
    (format!("{:x}", hasher.finalize()), entropy, is_pe, total)
}

enum SigVerdict {
    Valid,
    Unsigned,
    NotSignable, // SIP can't parse it — malformed/truncated PE or unknown format
    Tampered,
    Untrusted(&'static str),
    Failed(String),
}

// Native Authenticode validation via WinVerifyTrust on the locked handle.
// WTD_UI_NONE + no online revocation fetch: fast and offline-safe.
fn verify_authenticode(path: &std::path::Path, file: &std::fs::File) -> SigVerdict {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOKED, CERT_E_UNTRUSTEDROOT, HANDLE, HWND,
        TRUST_E_BAD_DIGEST, TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE,
        TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN, TRUST_E_SUBJECT_NOT_TRUSTED,
    };
    use windows::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        // The locked handle — WinVerifyTrust reads the same bytes we hashed.
        hFile: HANDLE(file.as_raw_handle()),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &file_info as *const _ as *mut _ },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let hwnd = HWND(std::ptr::null_mut());
    let status = unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };
    // Always release the provider's verification state.
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };

    let hr = windows::core::HRESULT(status);
    if hr.is_ok() {
        SigVerdict::Valid
    } else if hr == TRUST_E_NOSIGNATURE {
        SigVerdict::Unsigned
    } else if hr == TRUST_E_SUBJECT_FORM_UNKNOWN || hr == TRUST_E_PROVIDER_UNKNOWN {
        SigVerdict::NotSignable
    } else if hr == TRUST_E_BAD_DIGEST {
        SigVerdict::Tampered
    } else if hr == TRUST_E_EXPLICIT_DISTRUST || hr == CERT_E_REVOKED {
        SigVerdict::Untrusted("certificate revoked/distrusted")
    } else if hr == CERT_E_UNTRUSTEDROOT || hr == CERT_E_CHAINING {
        SigVerdict::Untrusted("self-signed or untrusted certificate chain")
    } else if hr == CERT_E_EXPIRED {
        SigVerdict::Untrusted("expired certificate")
    } else if hr == TRUST_E_SUBJECT_NOT_TRUSTED {
        SigVerdict::Untrusted("publisher not trusted")
    } else {
        SigVerdict::Failed(format!("0x{:08X}", status as u32))
    }
}

// Full per-file pipeline, run on its own thread per intercepted binary:
// lock → hash/entropy/PE → WinVerifyTrust → VT hash reputation → emit verdict.
fn intercept_analyze(app: tauri::AppHandle, path: std::path::PathBuf) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let kind = if path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("msi"))
        .unwrap_or(false)
    {
        "MSI"
    } else {
        "EXE"
    };

    let Some(mut file) = lock_deny_write(&path) else {
        if path.exists() {
            emit_security_event(
                &app,
                &format!("{} INTERCEPTED", kind),
                &format!("{} — could not lock for analysis (held open by another process)", name),
                "warn",
            );
        }
        return;
    };

    let (sha256, entropy, is_pe, _size) = analyze_locked(&mut file);
    let sig = verify_authenticode(&path, &file);

    let (sig_txt, mut level) = match &sig {
        SigVerdict::Valid => ("valid signature".to_string(), "ok"),
        SigVerdict::Unsigned => ("UNSIGNED".to_string(), "warn"),
        SigVerdict::NotSignable => (
            "no signature (unrecognized or malformed binary format)".to_string(),
            "warn",
        ),
        SigVerdict::Tampered => ("SIGNATURE DIGEST MISMATCH — file tampered".to_string(), "danger"),
        SigVerdict::Untrusted(why) => (format!("untrusted signature ({})", why), "warn"),
        SigVerdict::Failed(code) => (format!("signature check failed ({})", code), "warn"),
    };
    if matches!(sig, SigVerdict::Untrusted(_)) {
        level = "danger";
    }

    let mut notes: Vec<String> = Vec::new();
    if entropy > 5.50 && is_pe {
        notes.push(format!("high entropy {:.2} (packed?)", entropy));
    }
    // VT hash reputation (throttled 4/min; the key never leaves Rust).
    match vt_lookup(&sha256) {
        VtResult::Found { malicious, suspicious, total } => {
            let flagged = malicious + suspicious;
            if flagged > 0 {
                level = "danger";
                notes.push(format!("VirusTotal {}/{} engines flagged", flagged, total));
            } else {
                notes.push(format!("VirusTotal clean ({} engines)", total));
            }
        }
        VtResult::NotFound => notes.push("VirusTotal: hash unseen".to_string()),
        VtResult::RateLimited | VtResult::Unavailable => {}
    }

    let short_hash: String = sha256.chars().take(16).collect();
    let mut detail = format!("{} — {}", name, sig_txt);
    if !notes.is_empty() {
        detail.push_str(&format!(" · {}", notes.join(" · ")));
    }
    if !short_hash.is_empty() {
        detail.push_str(&format!(" · sha256 {}…", short_hash));
    }
    emit_security_event(&app, &format!("{} INTERCEPTED", kind), &detail, level);
    // `file` drops here — the deny-write lock holds until the verdict is logged.
}

#[tauri::command]
fn start_interceptor(app: tauri::AppHandle) -> serde_json::Value {
    use notify::Watcher;
    let mut guard = INTERCEPTOR.lock().unwrap();
    if guard.is_some() {
        return serde_json::json!({ "ok": true, "running": true });
    }
    let dirs = watch_dirs();
    if dirs.is_empty() {
        return serde_json::json!({ "ok": false, "running": false,
            "error": "No Downloads/Desktop folders found for this user" });
    }

    let handler_app = app.clone();
    let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        // Create covers direct drops; Modify(Name) covers the browser's final
        // ".crdownload → .exe" rename.
        let relevant = matches!(
            ev.kind,
            notify::EventKind::Create(_)
                | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
        );
        if !relevant {
            return;
        }
        for p in ev.paths {
            let is_bin = p
                .extension()
                .map(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("msi"))
                .unwrap_or(false);
            if !is_bin || !p.is_file() {
                continue;
            }
            {
                let mut seen = INTERCEPT_SEEN.lock().unwrap();
                let now = std::time::Instant::now();
                seen.retain(|_, t| now.duration_since(*t).as_secs() < INTERCEPT_DEBOUNCE_SECS);
                if seen.contains_key(&p) {
                    continue;
                }
                seen.insert(p.clone(), now);
            }
            // Per-file thread: lock retries + PS/VT calls must never stall the
            // watcher callback (it runs on notify's event thread).
            let app = handler_app.clone();
            std::thread::spawn(move || intercept_analyze(app, p));
        }
    }) {
        Ok(w) => w,
        Err(e) => {
            return serde_json::json!({ "ok": false, "running": false, "error": e.to_string() })
        }
    };

    let mut watched: Vec<String> = Vec::new();
    for d in &dirs {
        if watcher.watch(d, notify::RecursiveMode::NonRecursive).is_ok() {
            watched.push(d.display().to_string());
        }
    }
    if watched.is_empty() {
        return serde_json::json!({ "ok": false, "running": false,
            "error": "Could not subscribe to any watch folder" });
    }
    *guard = Some(watcher);
    emit_security_event(&app, "INTERCEPTOR ARMED", &format!("watching {}", watched.join(" · ")), "ok");
    serde_json::json!({ "ok": true, "running": true, "watching": watched })
}

#[tauri::command]
fn stop_interceptor(app: tauri::AppHandle) -> serde_json::Value {
    let had = INTERCEPTOR.lock().unwrap().take().is_some();
    if had {
        emit_security_event(&app, "INTERCEPTOR DISARMED", "real-time EXE/MSI watch stopped", "info");
    }
    serde_json::json!({ "ok": true, "running": false })
}

#[tauri::command]
fn interceptor_status() -> serde_json::Value {
    serde_json::json!({
        "running": INTERCEPTOR.lock().unwrap().is_some(),
        "dirs": watch_dirs().iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
    })
}

// One-time migration: tear down the legacy PowerShell scheduled-task watcher
// (pre-Phase 3 installs) — unregister the task, kill its host, delete the script.
fn cleanup_legacy_watcher() {
    std::thread::spawn(|| {
        let legacy = std::path::Path::new("C:\\ProgramData\\GridLock\\watcher.ps1");
        if !legacy.exists() {
            return;
        }
        let _ = ps(
            "Unregister-ScheduledTask -TaskName 'GridLockWatcher' -Confirm:$false -ErrorAction SilentlyContinue; \
             Get-CimInstance Win32_Process -Filter \"Name='powershell.exe'\" | \
             Where-Object { $_.CommandLine -match 'GridLock\\\\watcher\\.ps1' } | \
             ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }",
        );
        let _ = std::fs::remove_file(legacy);
    });
}

#[tauri::command]
fn kill_process(pid: u32) -> serde_json::Value {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    if let Some(proc) = sys.process(sysinfo::Pid::from_u32(pid)) {
        let ok = proc.kill();
        serde_json::json!({ "ok": ok })
    } else {
        serde_json::json!({ "ok": false, "error": "Process not found" })
    }
}

#[tauri::command]
fn get_oc_limits() -> serde_json::Value {
    // Detect GPU and derive safe overclocking limits from the actual model.
    let (gpu_name, gpu_vram) = detect_gpu();
    let is_nvidia = gpu_name.to_lowercase().contains("nvidia")
        || gpu_name.to_lowercase().contains("geforce")
        || gpu_name.to_lowercase().contains("rtx")
        || gpu_name.to_lowercase().contains("gtx");

    // Live power-limit info from nvidia-smi (current + min/max enforced range).
    let pwr_cur_s =
        nvidia_smi("--query-gpu=power.limit --format=csv,noheader,nounits").unwrap_or_default();
    let pwr_max_s =
        nvidia_smi("--query-gpu=power.max_limit --format=csv,noheader,nounits").unwrap_or_default();
    let pwr_min_s =
        nvidia_smi("--query-gpu=power.min_limit --format=csv,noheader,nounits").unwrap_or_default();
    let parse_w = |s: &str| {
        s.lines()
            .next()
            .unwrap_or("")
            .trim()
            .parse::<f64>()
            .ok()
            .map(|v| v.round() as u32)
    };
    let pwr_current = parse_w(&pwr_cur_s).unwrap_or(0);
    let pwr_hw_max = parse_w(&pwr_max_s).unwrap_or(0);
    let pwr_hw_min = parse_w(&pwr_min_s).unwrap_or(0);

    // Conservative core/memory clock offset envelopes (MHz) by GPU class.
    // These are intentionally well below enthusiast extremes so the sliders
    // can never push the card into a damaging range. Non-overlapping ranges.
    let lc = gpu_name.to_lowercase();
    let (core_max, mem_max) = if !is_nvidia {
        (0, 0) // Only NVIDIA offset OC is supported via nvidia-smi for now.
    } else if lc.contains("4090")
        || lc.contains("4080")
        || lc.contains("3090")
        || lc.contains("3080")
    {
        (200, 1000) // high-end
    } else if lc.contains("4070")
        || lc.contains("3070")
        || lc.contains("4060 ti")
        || lc.contains("3060 ti")
    {
        (180, 800) // upper-mid
    } else if lc.contains("4060")
        || lc.contains("3060")
        || lc.contains("4050")
        || lc.contains("3050")
    {
        (150, 600) // mainstream (e.g. RTX 3060 / 4060)
    } else {
        match gpu_vram {
            // fall back to VRAM-based tiers if model unknown
            v if v >= 16 => (180, 800),
            v if v >= 10 => (150, 600),
            v if v >= 6 => (120, 500),
            _ => (80, 300),
        }
    };

    // Power-limit slider max: prefer the GPU-reported hardware ceiling.
    let pwr_max = if pwr_hw_max > 0 { pwr_hw_max } else { 300 };

    serde_json::json!({
        "gpu_name": gpu_name,
        "gpu_vram": gpu_vram,
        "is_nvidia": is_nvidia,
        "core_clock_max": core_max,
        "mem_clock_max": mem_max,
        "power_limit_max": pwr_max,
        "power_limit_min": pwr_hw_min,
        "power_limit_current": pwr_current,
        "safe": true
    })
}

#[tauri::command]
fn apply_oc_limits(core_offset: i32, mem_offset: i32, power_limit: u32) -> serde_json::Value {
    // Re-derive the safe envelope for THIS machine and hard-clamp every request
    // to it. The frontend caps the sliders, but we never trust the client — the
    // backend is the last line of defence against a value that could damage the
    // card. Requests outside the safe range are clamped, not rejected.
    let limits = get_oc_limits();
    if !limits["is_nvidia"].as_bool().unwrap_or(false) {
        return serde_json::json!({ "ok": false,
            "error": "Automatic overclocking is only supported on NVIDIA GPUs right now." });
    }
    let core_cap = limits["core_clock_max"].as_i64().unwrap_or(0) as i32;
    let mem_cap = limits["mem_clock_max"].as_i64().unwrap_or(0) as i32;
    let pwr_hw_max = limits["power_limit_max"].as_u64().unwrap_or(300) as u32;
    let pwr_hw_min = limits["power_limit_min"].as_u64().unwrap_or(0) as u32;
    let pwr_floor = if pwr_hw_min > 0 { pwr_hw_min } else { 50 };

    // Clamp: core/mem offsets stay within [−(cap/2), +cap]; power within HW range.
    let core = core_offset.clamp(-(core_cap / 2), core_cap);
    let mem = mem_offset.clamp(-(mem_cap / 2), mem_cap);
    let pwr = power_limit.clamp(pwr_floor, pwr_hw_max);

    let nvsmi = nvidia_smi_exe();
    let mut applied: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    // 1) Power limit — fully supported by nvidia-smi on consumer cards (admin).
    let (_, e_pwr, ok_pwr) = ps(&format!("(& '{}' -pl {} 2>&1)", nvsmi, pwr));
    if ok_pwr {
        applied.push(format!("Power limit {}W", pwr));
    } else if !e_pwr.trim().is_empty() {
        errors.push(format!("Power limit: {}", e_pwr.trim()));
    }

    // 2) Core/memory clock offsets via nvidia-smi clock-offset API
    //    (driver R555+; falls back gracefully if unsupported on this driver).
    if core != 0 {
        let (_, e, ok) = ps(&format!("(& '{}' --gpu-clock-offset={} 2>&1)", nvsmi, core));
        if ok {
            applied.push(format!("Core {:+}MHz", core));
        } else {
            errors.push(format!(
                "Core offset unsupported on this driver ({:+}MHz requested)",
                core
            ));
            let _ = e;
        }
    }
    if mem != 0 {
        let (_, e, ok) = ps(&format!("(& '{}' --mem-clock-offset={} 2>&1)", nvsmi, mem));
        if ok {
            applied.push(format!("Mem {:+}MHz", mem));
        } else {
            errors.push(format!(
                "Memory offset unsupported on this driver ({:+}MHz requested)",
                mem
            ));
            let _ = e;
        }
    }

    let ok = !applied.is_empty();
    serde_json::json!({
        "ok": ok,
        "applied": applied,
        "clamped": core != core_offset || mem != mem_offset || pwr != power_limit,
        "core_applied": core, "mem_applied": mem, "power_applied": pwr,
        "error": errors.join("; "),
        "msg": if ok { format!("Applied: {}", applied.join(", ")) }
               else { "Nothing applied — nvidia-smi unavailable or admin rights required.".to_string() }
    })
}

// Push pipeline: stream system metrics to the UI on a background thread so the
// frontend never polls. CPU/RAM/disk/uptime are cheap native reads emitted every
// second; GPU stats spawn nvidia-smi, so they refresh every 5th tick and are
// cached in between. Replaces the old per-metric IPC pull loop.
fn spawn_metrics_emitter(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut gpu_temp = 0u32;
        let mut gpu_usage = 0u32;
        // Force a GPU read on the first iteration.
        let mut last_gpu = std::time::Instant::now() - std::time::Duration::from_secs(10);
        loop {
            let cpu = CPU_USAGE.load(Ordering::Relaxed);
            let ram = get_ram_usage();
            let disk = get_disk_usage();
            let uptime = get_uptime();
            // GPU stats spawn nvidia-smi (expensive), so refresh at most ~once a
            // second regardless of the UI cadence; cached in between.
            if last_gpu.elapsed() >= std::time::Duration::from_millis(1000) {
                gpu_temp = get_gpu_temp();
                gpu_usage = get_gpu_usage();
                last_gpu = std::time::Instant::now();
            }
            let _ = app.emit(
                "metrics",
                serde_json::json!({
                    "cpu": cpu,
                    "ram": ram,
                    "disk": disk,
                    "uptime": uptime,
                    "gpu_temp": gpu_temp,
                    "gpu_usage": gpu_usage,
                }),
            );
            let interval = METRICS_INTERVAL_MS.load(Ordering::Relaxed).max(50) as u64;
            std::thread::sleep(std::time::Duration::from_millis(interval));
        }
    });
}

// Frontend visibility signal: 250ms cadence when the window is focused/visible,
// 1000ms when hidden or minimised to the tray. Keeps the live UI fluid without
// burning cycles while the user isn't looking.
#[tauri::command]
fn set_metrics_active(active: bool) {
    METRICS_INTERVAL_MS.store(if active { 250 } else { 1000 }, Ordering::Relaxed);
}

fn main() {
    spawn_cpu_sampler();
    // Migrate pre-Phase-3 installs: retire the PowerShell scheduled-task watcher.
    cleanup_legacy_watcher();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // System tray (v2): build the menu, then the tray icon, then wire
            // the same show/hide behaviour the v1 SystemTray had.
            let show = MenuItem::with_id(app, "show", "Show GridLock", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&show, &sep, &quit])?;

            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("GridLock")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => std::process::exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    // Left-click toggles window visibility (v1 LeftClick parity).
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(win) = app.get_webview_window("main") {
                            if win.is_visible().unwrap_or(false) {
                                let _ = win.hide();
                            } else {
                                let _ = win.show();
                                let _ = win.set_focus();
                            }
                        }
                    }
                })
                .build(app)?;

            // Start streaming metrics to the UI.
            spawn_metrics_emitter(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Close button hides to tray instead of quitting (v1 parity).
            if let WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_cpu_usage,
            get_ram_usage,
            get_disk_usage,
            get_gpu_temp,
            get_gpu_usage,
            get_uptime,
            set_metrics_active,
            get_hardware_info,
            get_processes,
            apply_registry,
            scan_security,
            get_security_status,
            apply_hardening,
            defender_scan,
            defender_eta,
            vpn_connect,
            vpn_disconnect,
            vpn_killswitch,
            import_wg_config,
            apply_oc_profile,
            run_repair,
            scan_file,
            scan_url,
            vault_set_key,
            vault_key_status,
            vault_delete_key,
            ai_chat,
            start_interceptor,
            stop_interceptor,
            interceptor_status,
            kill_process,
            get_oc_limits,
            apply_oc_limits,
        ])
        .run(tauri::generate_context!())
        .expect("GridLock failed to start");
}
