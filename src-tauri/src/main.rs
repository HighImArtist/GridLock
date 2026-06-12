// GridLock v2.1.0 — Tauri Backend
// Native metrics (sysinfo) — NO PowerShell popups for monitoring
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod interceptor;
mod metrics;
mod nvidia;
mod policy_guard;
mod scanner;
mod util;
mod vault;
mod wfp;

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIconBuilder, TrayIconEvent, MouseButton, MouseButtonState},
    Manager, WindowEvent,
};
use util::{nvidia_smi, nvidia_smi_exe, ps, ps_result};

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
    if ok {
        // The new tunnel interface needs its WFP permit if the switch is armed.
        wfp::rearm_if_armed();
    }
    serde_json::json!({ "ok": ok, "error": stderr, "ip": "tunnel-active" })
}

#[tauri::command]
fn vpn_disconnect() -> serde_json::Value {
    let (_, _, _) = ps(
        "Get-Service -Name 'WireGuardTunnel*' | Stop-Service -Force -ErrorAction SilentlyContinue",
    );
    serde_json::json!({ "ok": true })
}

// Phase 5: real WFP filters (dynamic BFE session) replace the old
// New-NetFirewallRule block-all rule. Same command name — frontend unchanged.
#[tauri::command]
fn vpn_killswitch(app: tauri::AppHandle, enable: bool) -> serde_json::Value {
    let result = if enable { wfp::enable() } else { wfp::disable() };
    if result["ok"].as_bool() == Some(true) {
        if enable {
            let detail = if result["tunnel_found"].as_bool() == Some(true) {
                "WFP filters live — only loopback, the VPN tunnel and its endpoint may pass"
            } else {
                "WFP filters live — NO tunnel up: all non-loopback traffic is blocked"
            };
            interceptor::emit_security_event(&app, "KILL SWITCH ARMED", detail, "ok");
        } else {
            interceptor::emit_security_event(
                &app,
                "KILL SWITCH DISARMED",
                "dynamic WFP session closed — all filters removed by BFE",
                "info",
            );
        }
    }
    result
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

#[tauri::command]
fn get_oc_limits() -> serde_json::Value {
    // Detect GPU and derive safe overclocking limits from the actual model.
    let (gpu_name, gpu_vram) = util::detect_gpu();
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

fn main() {
    metrics::spawn_cpu_sampler();
    // Migrate pre-Phase-3 installs: retire the PowerShell scheduled-task watcher.
    interceptor::cleanup_legacy_watcher();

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
            metrics::spawn_metrics_emitter(app.handle().clone());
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
            metrics::get_cpu_usage,
            metrics::get_ram_usage,
            metrics::get_disk_usage,
            metrics::get_gpu_temp,
            metrics::get_gpu_usage,
            metrics::get_uptime,
            metrics::set_metrics_active,
            metrics::get_hardware_info,
            metrics::get_processes,
            metrics::kill_process,
            apply_registry,
            scan_security,
            get_security_status,
            apply_hardening,
            defender_scan,
            defender_eta,
            vpn_connect,
            vpn_disconnect,
            vpn_killswitch,
            wfp::killswitch_status,
            policy_guard::policy_guard_status,
            policy_guard::policy_guard_arm,
            policy_guard::policy_guard_disarm,
            nvidia::nvidia_info,
            import_wg_config,
            apply_oc_profile,
            run_repair,
            scanner::scan_file,
            scanner::scan_url,
            vault::vault_set_key,
            vault::vault_key_status,
            vault::vault_delete_key,
            vault::ai_chat,
            interceptor::start_interceptor,
            interceptor::stop_interceptor,
            interceptor::interceptor_status,
            get_oc_limits,
            apply_oc_limits,
        ])
        .run(tauri::generate_context!())
        .expect("GridLock failed to start");
}
