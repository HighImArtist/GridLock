// GridLock v2.1.0 — Tauri Backend
// Native metrics (sysinfo) — NO PowerShell popups for monitoring
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::Command;
use std::sync::Mutex;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use once_cell::sync::Lazy;
use sysinfo::{System, Disks};
use sha2::{Sha256, Digest};
use tauri::{
    CustomMenuItem, Manager, SystemTray, SystemTrayEvent, SystemTrayMenu, SystemTrayMenuItem,
    WindowEvent,
};

#[cfg(target_os = "windows")]
const NO_WINDOW: u32 = 0x08000000;

static SYS: Lazy<Mutex<System>> = Lazy::new(|| Mutex::new(System::new_all()));

fn ps(cmd: &str) -> (String, String, bool) {
    let mut c = Command::new("powershell");
    c.args([
        "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden",
        "-ExecutionPolicy", "Bypass", "-Command", cmd,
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

#[tauri::command]
fn run_powershell(cmd: String) -> serde_json::Value {
    let (stdout, stderr, ok) = ps(&cmd);
    serde_json::json!({ "stdout": stdout, "stderr": stderr, "ok": ok })
}

#[tauri::command]
fn get_cpu_usage() -> u32 {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_cpu_usage();
    sys.global_cpu_usage().round() as u32
}

#[tauri::command]
fn get_ram_usage() -> u32 {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_memory();
    let total = sys.total_memory() as f64;
    if total == 0.0 { return 0; }
    ((sys.used_memory() as f64 / total) * 100.0).round() as u32
}

#[tauri::command]
fn get_disk_usage() -> u32 {
    let disks = Disks::new_with_refreshed_list();
    if let Some(d) = disks.list().first() {
        let total = d.total_space() as f64;
        if total == 0.0 { return 0; }
        let used = total - d.available_space() as f64;
        return ((used / total) * 100.0).round() as u32;
    }
    0
}

#[tauri::command]
fn get_gpu_temp() -> u32 {
    let (out, _, ok) = ps("(& 'nvidia-smi' --query-gpu=temperature.gpu --format=csv,noheader,nounits 2>$null)");
    if ok { out.lines().next().unwrap_or("0").trim().parse().unwrap_or(0) } else { 0 }
}

#[tauri::command]
fn get_gpu_usage() -> u32 {
    let (out, _, ok) = ps("(& 'nvidia-smi' --query-gpu=utilization.gpu --format=csv,noheader,nounits 2>$null)");
    if ok { out.lines().next().unwrap_or("0").replace('%', "").trim().parse().unwrap_or(0) } else { 0 }
}

#[tauri::command]
fn get_uptime() -> String {
    let secs = System::uptime();
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

#[tauri::command]
fn get_hardware_info() -> serde_json::Value {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_cpu_all();
    let cpu = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let cores = sys.physical_core_count().unwrap_or(0);
    let total_ram = sys.total_memory() / 1024 / 1024 / 1024;
    drop(sys);
    let (gpu, _, _) = ps("(Get-CimInstance Win32_VideoController | Select-Object -First 1).Name");
    let (os, _, _) = ps("(Get-CimInstance Win32_OperatingSystem).Caption");
    serde_json::json!({
        "cpu": if cpu.is_empty() { "Unknown CPU".into() } else { cpu },
        "cores": cores,
        "gpu": if gpu.is_empty() { "Unknown GPU".into() } else { gpu },
        "ram": format!("{}GB", total_ram),
        "os": if os.is_empty() { "Windows".into() } else { os }
    })
}

#[tauri::command]
fn get_processes() -> serde_json::Value {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let mut procs: Vec<serde_json::Value> = sys.processes().values().map(|p| {
        serde_json::json!({
            "name": p.name().to_string_lossy(),
            "pid": p.pid().as_u32(),
            "cpu": (p.cpu_usage() * 10.0).round() / 10.0,
            "ram": ((p.memory() as f64 / 1024.0 / 1024.0) * 10.0).round() / 10.0,
            "status": format!("{:?}", p.status()),
            "priority": "Normal"
        })
    }).collect();
    procs.sort_by(|a, b| {
        let ar = a["ram"].as_f64().unwrap_or(0.0);
        let br = b["ram"].as_f64().unwrap_or(0.0);
        br.partial_cmp(&ar).unwrap()
    });
    procs.truncate(40);
    serde_json::json!(procs)
}

#[tauri::command]
fn apply_registry(key: String, name: String, value: String, kind: String) -> serde_json::Value {
    let allowed = [
        "HKCU:\\", "HKLM:\\SYSTEM\\CurrentControlSet",
        "HKLM:\\SOFTWARE\\Policies", "HKLM:\\SOFTWARE\\Microsoft\\Windows",
    ];
    if !allowed.iter().any(|p| key.starts_with(p)) {
        return serde_json::json!({ "ok": false, "error": "Registry path not in allowlist" });
    }
    let safe_key = key.replace('\'', "");
    let safe_name = name.replace('\'', "");
    let safe_val = value.replace('\'', "");
    let ktype = if kind == "string" { "String" } else { "DWord" };
    let cmd = format!(
        "if (-not (Test-Path '{0}')) {{ New-Item -Path '{0}' -Force | Out-Null }}; Set-ItemProperty -Path '{0}' -Name '{1}' -Value {2} -Type {3} -Force",
        safe_key, safe_name, safe_val, ktype
    );
    let (_, stderr, ok) = ps(&cmd);
    serde_json::json!({ "ok": ok, "error": stderr })
}

#[tauri::command]
fn scan_security() -> serde_json::Value {
    let (def, _, _) = ps("(Get-MpComputerStatus).RealTimeProtectionEnabled");
    let (fw, _, _) = ps("(Get-NetFirewallProfile -Profile Public).Enabled");
    let (smb1, _, _) = ps("(Get-SmbServerConfiguration).EnableSMB1Protocol");
    let defender = def.to_lowercase().contains("true");
    let firewall = fw.to_lowercase().contains("true");
    let smb1_on = smb1.to_lowercase().contains("true");
    let mut score = 55u32;
    let mut issues: Vec<String> = vec![];
    if defender { score += 20; } else { issues.push("Windows Defender real-time protection disabled".into()); }
    if firewall { score += 15; } else { issues.push("Public firewall profile disabled".into()); }
    if !smb1_on { score += 10; } else { issues.push("SMBv1 is enabled - legacy vulnerability".into()); }
    serde_json::json!({ "score": score.min(100), "issues": issues, "defender": defender, "firewall": firewall })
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
    let (_, stderr, ok) = ps(cmd);
    serde_json::json!({ "ok": ok, "error": stderr })
}

#[tauri::command]
fn vpn_connect(server: String) -> serde_json::Value {
    let safe = server.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let conf = format!("C:\\ProgramData\\GridLock\\vpn\\{}.conf", safe);
    if !std::path::Path::new(&conf).exists() {
        return serde_json::json!({ "ok": false, "error": "No config imported for this server" });
    }
    let cmd = format!("& 'C:\\Program Files\\WireGuard\\wireguard.exe' /installtunnelservice '{}'", conf);
    let (_, stderr, ok) = ps(&cmd);
    serde_json::json!({ "ok": ok, "error": stderr, "ip": "tunnel-active" })
}

#[tauri::command]
fn vpn_disconnect() -> serde_json::Value {
    let (_, _, _) = ps("Get-Service -Name 'WireGuardTunnel*' | Stop-Service -Force -ErrorAction SilentlyContinue");
    serde_json::json!({ "ok": true })
}

#[tauri::command]
fn vpn_killswitch(enable: bool) -> serde_json::Value {
    let cmd = if enable {
        "New-NetFirewallRule -DisplayName 'GridLockKillSwitch' -Direction Outbound -Action Block -RemoteAddress Any -Enabled True -ErrorAction SilentlyContinue"
    } else {
        "Remove-NetFirewallRule -DisplayName 'GridLockKillSwitch' -ErrorAction SilentlyContinue"
    };
    let (_, stderr, ok) = ps(cmd);
    serde_json::json!({ "ok": ok, "error": stderr })
}

#[tauri::command]
fn import_wg_config(raw: String, name: String) -> serde_json::Value {
    let clean: String = raw.chars()
        .filter(|c| (*c >= ' ' && *c <= '~') || *c == '\n' || *c == '\r')
        .collect();
    if !clean.contains("[Interface]") || !clean.contains("[Peer]") {
        return serde_json::json!({ "ok": false, "error": "Invalid WireGuard config structure" });
    }
    let safe = name.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let dir = "C:\\ProgramData\\GridLock\\vpn";
    let _ = std::fs::create_dir_all(dir);
    let path = format!("{}\\{}.conf", dir, if safe.is_empty() { "imported".to_string() } else { safe });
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
#[tauri::command]
fn scan_file(path: String) -> serde_json::Value {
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
    let signer_cmd = format!("(Get-AuthenticodeSignature '{}').SignerCertificate.Subject", ps_path);
    let (signer, _, _) = ps(&signer_cmd);

    // Entropy (packing indicator)
    let entropy = file_entropy(&path);

    // PE check — read first 2 bytes for MZ header
    let is_pe = read_mz_header(&path);

    // Risk scoring
    let mut risk = 0u32;
    let mut findings: Vec<String> = vec![];
    let signed = sig_status.to_lowercase() == "valid";
    if !signed { risk += 40; findings.push("No valid Authenticode signature".into()); }
    if entropy > 7.2 { risk += 30; findings.push(format!("High entropy ({:.2}) - likely packed/encrypted", entropy)); }
    if is_pe && !signed { risk += 15; findings.push("Unsigned executable".into()); }
    let risk_label = if risk >= 60 { "HIGH" } else if risk >= 30 { "MEDIUM" } else { "LOW" };

    serde_json::json!({
        "ok": true,
        "path": path,
        "size": size,
        "sha256": hash,
        "signature": sig_status,
        "signer": signer,
        "signed": signed,
        "entropy": (entropy * 100.0).round() / 100.0,
        "is_pe": is_pe,
        "risk": risk.min(100),
        "risk_label": risk_label,
        "findings": findings
    })
}

fn sha256_file(path: &str) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Some(format!("{:x}", hasher.finalize()))
}

fn file_entropy(path: &str) -> f64 {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) { Ok(f) => f, Err(_) => return 0.0 };
    let mut counts = [0u64; 256];
    let mut total = 0u64;
    let mut buf = [0u8; 8192];
    // Sample up to ~1MB for speed
    let mut read_total = 0u64;
    loop {
        let n = match file.read(&mut buf) { Ok(n) => n, Err(_) => break };
        if n == 0 { break; }
        for &b in &buf[..n] { counts[b as usize] += 1; total += 1; }
        read_total += n as u64;
        if read_total > 1_000_000 { break; }
    }
    if total == 0 { return 0.0; }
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

// ── EXE Interceptor: SRP policy + watcher ────────────────────
#[tauri::command]
fn apply_srp_policy() -> serde_json::Value {
    let cmd = "Set-ExecutionPolicy AllSigned -Scope LocalMachine -Force";
    let (_, stderr, ok) = ps(cmd);
    serde_json::json!({ "ok": ok, "error": stderr, "msg": "Signed-only execution policy applied" })
}

#[tauri::command]
fn install_watcher() -> serde_json::Value {
    let script = r#"$dl = "$env:USERPROFILE\Downloads"; $w = New-Object System.IO.FileSystemWatcher $dl, '*.exe'; $w.EnableRaisingEvents = $true"#;
    let dir = "C:\\ProgramData\\GridLock";
    let _ = std::fs::create_dir_all(dir);
    let path = format!("{}\\watcher.ps1", dir);
    let _ = std::fs::write(&path, script);
    let cmd = format!("Register-ScheduledTask -TaskName 'GridLockWatcher' -Trigger (New-ScheduledTaskTrigger -AtLogon) -Action (New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-WindowStyle Hidden -File \"{}\"') -RunLevel Highest -Force", path);
    let (_, stderr, ok) = ps(&cmd);
    serde_json::json!({ "ok": ok, "error": stderr })
}

#[tauri::command]
fn remove_watcher() -> serde_json::Value {
    let (_, stderr, ok) = ps("Unregister-ScheduledTask -TaskName 'GridLockWatcher' -Confirm:$false -ErrorAction SilentlyContinue");
    serde_json::json!({ "ok": ok, "error": stderr })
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

fn main() {
    let show = CustomMenuItem::new("show".to_string(), "Show GridLock");
    let quit = CustomMenuItem::new("quit".to_string(), "Quit");
    let tray_menu = SystemTrayMenu::new()
        .add_item(show)
        .add_native_item(SystemTrayMenuItem::Separator)
        .add_item(quit);
    let tray = SystemTray::new().with_menu(tray_menu).with_tooltip("GridLock");

    tauri::Builder::default()
        .system_tray(tray)
        .on_system_tray_event(|app, event| match event {
            SystemTrayEvent::LeftClick { .. } => {
                if let Some(win) = app.get_window("main") {
                    if win.is_visible().unwrap_or(false) { let _ = win.hide(); }
                    else { let _ = win.show(); let _ = win.set_focus(); }
                }
            }
            SystemTrayEvent::MenuItemClick { id, .. } => match id.as_str() {
                "show" => { if let Some(w) = app.get_window("main") { let _ = w.show(); let _ = w.set_focus(); } }
                "quit" => std::process::exit(0),
                _ => {}
            },
            _ => {}
        })
        .on_window_event(|event| {
            if let WindowEvent::CloseRequested { api, .. } = event.event() {
                let _ = event.window().hide();
                api.prevent_close();
            }
        })
        .invoke_handler(tauri::generate_handler![
            run_powershell, get_cpu_usage, get_ram_usage, get_disk_usage,
            get_gpu_temp, get_gpu_usage, get_uptime, get_hardware_info, get_processes,
            apply_registry, scan_security, apply_hardening,
            vpn_connect, vpn_disconnect, vpn_killswitch, import_wg_config,
            apply_oc_profile, run_repair,
            scan_file, apply_srp_policy, install_watcher, remove_watcher, kill_process,
        ])
        .run(tauri::generate_context!())
        .expect("GridLock failed to start");
}
