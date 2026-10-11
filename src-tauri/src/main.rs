// GridLock v2.1.0 — Tauri Backend
// Native metrics (sysinfo) — NO PowerShell popups for monitoring
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod amd;
mod anticheat;
mod capability;
mod comsec;
mod debloat;
mod defense;
mod diagnose;
mod direct;
mod display;
mod drivers;
mod eula;
mod gpu;
mod interceptor;
mod latency;
mod gamepath;
mod gamedetect;
mod malwarebytes;
mod metrics;
mod msimode;
mod nvapi;
mod nvidia;
mod policy_guard;
mod power;
mod powercore;
mod precision;
mod quarantine;
mod presentmon;
mod regcore;
mod restore;
mod scanner;
mod troubleshoot;
mod tweaks;
mod util;
mod verdict;
mod watchdog;
mod wfp;

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIconBuilder, TrayIconEvent, MouseButton, MouseButtonState},
    Manager, WindowEvent,
};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use util::{nvidia_smi, nvidia_smi_exe, ps, ps_env};

// ── Elevation ────────────────────────────────────────────────
// True when the current process token is elevated (running as admin). HKCU
// tweaks never need this; HKLM tweaks / WFP / WDAC do. One implementation,
// shared with the registry gate in `regcore`.
fn process_is_elevated() -> bool {
    regcore::is_elevated()
}

#[tauri::command]
fn elevation_status() -> serde_json::Value {
    serde_json::json!({ "elevated": process_is_elevated() })
}

// Relaunch GridLock elevated and exit this (non-elevated) instance. Because the
// single-instance plugin would otherwise treat the new elevated process as a
// duplicate and bounce it, we launch an elevated PowerShell that first WAITS for
// this PID to exit, then starts GridLock — so the elevated copy comes up as the
// sole instance. One UAC prompt; if the user declines, nothing changes.
#[tauri::command]
async fn relaunch_as_admin() -> serde_json::Value {
    crate::util::blocking(move || relaunch_as_admin_sync()).await
}

fn relaunch_as_admin_sync() -> serde_json::Value {
    if process_is_elevated() {
        return serde_json::json!({ "ok": true, "already": true });
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p.display().to_string(),
        Err(e) => return serde_json::json!({ "ok": false, "error": e.to_string() }),
    };
    let pid = std::process::id();
    // Two quoting levels: the exe path is a literal inside the inner -Command
    // script, which is itself a literal in the outer -ArgumentList. ps_quote
    // escapes every PowerShell quote variant at each level.
    let inner = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Process -FilePath {}",
        util::ps_quote(&exe)
    );
    let cmd = format!(
        "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-WindowStyle','Hidden','-Command',{}",
        util::ps_quote(&inner)
    );
    let (_, err, ok) = ps(&cmd);
    if ok {
        // The elevated launcher is waiting on our exit — leave now so it can start.
        std::process::exit(0);
    }
    serde_json::json!({ "ok": false,
        "error": if err.is_empty() { "Elevation was cancelled".to_string() } else { err } })
}

// ── Boot watchdog (P1c) ──────────────────────────────────────
// Make sure the LocalSystem boot-watchdog service (gridlock-svc) is registered so
// a reboot-to-revert lever can be auto-rolled-back if the next boots never reach
// the desktop. The service exe ships beside the app exe; `install` is idempotent
// (already-registered ⇒ success). Best-effort and only meaningful when elevated —
// callers reflect the result so the UI can warn when the safety net is absent.
#[cfg(target_os = "windows")]
fn ensure_watchdog_service_installed() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return false,
    };
    // SECURITY: only register the LocalSystem service when GridLock runs from a
    // protected, admin-only location (the MSI installs under Program Files).
    // Registering it from a user-writable dir — e.g. a dev/from-source run out of
    // target\ — would let a standard user overwrite gridlock-svc.exe and gain
    // SYSTEM at the next boot (classic writable-service-binary EoP). Dev builds
    // don't need the boot watchdog, so skip silently elsewhere.
    let in_program_files = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .any(|root| !root.is_empty() && exe.starts_with(&root));
    if !in_program_files {
        return false;
    }
    let svc = match exe.parent().map(|d| d.join("gridlock-svc.exe")) {
        Some(p) if p.exists() => p,
        _ => return false,
    };
    std::process::Command::new(&svc)
        .arg("install")
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
fn ensure_watchdog_service_installed() -> bool {
    false
}

/// Pending-revert status for the Restore Points / MSI panels.
#[tauri::command]
fn watchdog_status() -> serde_json::Value {
    watchdog::status_json()
}

/// User explicitly accepts the pending change — cancel the auto-rollback guard
/// without reverting (the restore-manifest entry still allows a manual undo).
#[tauri::command]
fn watchdog_disarm() -> serde_json::Value {
    watchdog::disarm();
    serde_json::json!({ "ok": true })
}

#[tauri::command(async)]
fn apply_registry(
    key: String,
    name: String,
    value: String,
    kind: String,
    id: Option<String>,
    label: Option<String>,
) -> serde_json::Value {
    // Allowlist + HARD-CONSTRAINT DENY-LIST (S3) + elevation, via `regcore` —
    // the same gate the native app uses. The deny-list is shared verbatim with the
    // LocalSystem watchdog's marker replay (`watchdog::apply_regop`), so every
    // privileged write path enforces one normalized boundary: no VBS/HVCI, Secure
    // Boot, Code Integrity, LSA/Credential Guard, Defender, UAC, anti-cheat service,
    // or execution-hijack key — at any spelling. When not elevated, an HKLM write
    // fails fast with `needs_admin`, which the UI turns into the
    // Restart-as-Administrator flow.
    if let Err(denied) = regcore::check(&key, &name) {
        return serde_json::json!({ "ok": false, "error": denied.message(),
            "needs_admin": denied == regcore::Denied::NeedsAdmin });
    }
    // Native typed write — no PowerShell spawn, no string interpolation into a
    // shell. The value is type-checked into REG_SZ/REG_DWORD bytes before it ever
    // reaches the Win32 registry API, so a frontend value can never alter which
    // key/op runs.
    let write = || regcore::write_value(&key, &name, &value, &kind);
    // Capture the ORIGINAL value BEFORE we change it, so this tweak is
    // individually reversible (and part of a full rollback). First-write-wins,
    // so re-applying never clobbers the true original; a value that did not
    // exist is recorded as None ⇒ its restore deletes the value. An original that
    // can't be read or saved means NOTHING is written — the UI treats an ok
    // apply as undoable. Only when the caller supplies a tweak `id` — free-form
    // registry-editor writes opt out.
    let result = match id.as_deref() {
        Some(tweak_id) => restore::change_with_backup(
            || restore::reg_read_original(&key, &name),
            |original| {
                let entry_label = label.clone().unwrap_or_else(|| name.clone());
                let target = restore::RestoreTarget::Registry { key: key.clone(), name: name.clone(), original };
                restore::capture(tweak_id, &entry_label, target, false)
            },
            write,
        ),
        None => write(),
    };
    match result {
        Ok(()) => serde_json::json!({ "ok": true, "error": "" }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

// Read-only sibling of `apply_registry` (same allowlist) so the UI can show
// the real current ON/OFF state of a tweak instead of guessing. Native
// RegGetValueW — the old PowerShell version cost a ~300ms process spawn PER
// SETTING ROW, which is why the tweak tabs loaded slowly. DWORDs come back as
// decimal strings to keep the existing frontend contract.
#[tauri::command(async)]
fn read_registry(key: String, name: String) -> serde_json::Value {
    match regcore::read_value(&key, &name) {
        Ok(Some(value)) => serde_json::json!({ "ok": true, "exists": true, "value": value }),
        // Missing key/value is a normal "tweak not set" answer, not an error.
        Ok(None) => serde_json::json!({ "ok": true, "exists": false, "value": "" }),
        Err(e) => serde_json::json!({ "ok": false, "exists": false, "value": "", "error": e }),
    }
}

#[tauri::command]
async fn scan_security() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
    // Defender real-time protection: native WMI (MSFT_MpComputerStatus) first,
    // PowerShell fallback only when COM is unavailable.
    let defender = match comsec::defender_status()
        .and_then(|m| m.get("RealTimeProtectionEnabled").and_then(|v| v.as_bool()))
    {
        Some(b) => b,
        None => {
            let (def, _, _) = ps("(Get-MpComputerStatus).RealTimeProtectionEnabled");
            def.to_lowercase().contains("true")
        }
    };
    // All firewall profiles must be enabled to count as protected. Native
    // INetFwPolicy2 first, PowerShell fallback.
    let firewall = match comsec::firewall_profiles() {
        Some((d, p, u)) => d && p && u,
        None => {
            let (fw, _, _) = ps(
                "(Get-NetFirewallProfile | Where-Object { $_.Enabled -eq $false } | Measure-Object).Count",
            );
            fw.trim() == "0" // zero disabled profiles == all on
        }
    };
    // SMB1 + UAC are plain registry DWORDs. Read them natively via the same
    // allowlisted path as the tweak engine instead of spawning two PowerShells on
    // every Security-panel load (the phase goal: no PowerShell where a Win32 API
    // exists). The Defender/firewall reads above already prefer native COM.
    let dword = |key: &str, name: &str| -> Option<String> {
        let r = read_registry(key.into(), name.into());
        r.get("value").and_then(|v| v.as_str()).map(str::to_string)
    };
    // SMB1: LanmanServer\Parameters\SMB1. Modern Windows (1709+) ships SMB1 off or
    // uninstalled, so an absent value means disabled — matching the effective
    // Get-SmbServerConfiguration state on every supported build.
    let smb1_on = dword(
        "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\LanmanServer\\Parameters",
        "SMB1",
    )
    .as_deref()
    .is_some_and(|v| !v.is_empty() && v != "0");
    // UAC: EnableLUA (1 == enabled) — the exact test the previous PowerShell used.
    let uac_on = dword(
        "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System",
        "EnableLUA",
    )
    .as_deref()
    .is_some_and(|v| v == "1");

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
        // Native COM (WMI + INetFwPolicy2) first; the PowerShell round-trip is the
        // fallback only when COM is unavailable, so the panel never goes blank.
        security_status_native().unwrap_or_else(security_status_powershell)
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// Assemble the Windows-Security posture natively: MSFT_MpComputerStatus (WMI),
// the three firewall profiles (INetFwPolicy2), recent threat names (MSFT_MpThreat),
// and two registry DWORDs (HVCI memory integrity + UAC). None if Defender WMI is
// unavailable — the caller then falls back to PowerShell so nothing is lost.
fn security_status_native() -> Option<serde_json::Value> {
    let mp = comsec::defender_status()?;
    let (fw_d, fw_p, fw_u) = comsec::firewall_profiles()?;
    let b = |k: &str| mp.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    let i = |k: &str| mp.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let s = |k: &str| {
        mp.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let threats = comsec::defender_threats().unwrap_or_default();
    // HVCI (core isolation) + UAC are plain HKLM DWORDs — native allowlisted reads.
    let read_dw = |key: &str, name: &str| -> Option<u32> {
        let v = read_registry(key.to_string(), name.to_string());
        if v.get("exists").and_then(|x| x.as_bool()) == Some(true) {
            v.get("value")
                .and_then(|x| x.as_str())
                .and_then(|x| x.parse::<u32>().ok())
        } else {
            None
        }
    };
    let ci = read_dw(
        "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\DeviceGuard\\Scenarios\\HypervisorEnforcedCodeIntegrity",
        "Enabled",
    );
    let uac = read_dw(
        "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System",
        "EnableLUA",
    );
    Some(serde_json::json!({
        "ok": true,
        "realtime": b("RealTimeProtectionEnabled"),
        "antivirus": b("AntivirusEnabled"),
        "antispyware": b("AntispywareEnabled"),
        "nis": b("NISEnabled"),
        "tamper": b("IsTamperProtected"),
        "sig_age": i("AntivirusSignatureAge"),
        "sig_version": s("AntivirusSignatureVersion"),
        "quick_scan_age": i("QuickScanAge"),
        "full_scan_age": i("FullScanAge"),
        "fw_domain": fw_d,
        "fw_private": fw_p,
        "fw_public": fw_u,
        "memory_integrity": ci == Some(1),
        "uac": uac == Some(1),
        "threats": threats.join("; "),
        "threat_count": threats.len(),
    }))
}

fn security_status_powershell() -> serde_json::Value {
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
        // Only detections made during THIS scan count as its result — the
        // detection history persists, so without the time filter every clean
        // scan after an old detection reported "N threats". A small margin
        // covers clock granularity at the start.
        let cmd = format!(
            "$start = (Get-Date).AddSeconds(-5); \
             Start-MpScan -ScanType {} -ErrorAction Stop; \
             $t = Get-MpThreatDetection -ErrorAction SilentlyContinue | \
                  Where-Object {{ $_.InitialDetectionTime -ge $start }} | \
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
async fn vpn_connect(server: String) -> serde_json::Value {
    crate::util::blocking(move || vpn_connect_sync(server)).await
}

// One rule for every VPN command: WireGuard tunnel names are [A-Za-z0-9_=+.-],
// at most 32 chars, and become the service + adapter name. GridLock keeps the
// stricter ASCII alnum/-/_ subset so a name is also a safe file name. None when
// nothing usable is left (the caller says so instead of inventing a name).
fn vpn_tunnel_name(raw: &str) -> Option<String> {
    let safe: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    (!safe.is_empty()).then_some(safe)
}

fn vpn_dir() -> std::path::PathBuf {
    watchdog::program_data().join("GridLock").join("vpn")
}

const WIREGUARD_EXE: &str = "C:\\Program Files\\WireGuard\\wireguard.exe";

fn vpn_connect_sync(server: String) -> serde_json::Value {
    let Some(name) = vpn_tunnel_name(&server) else {
        return serde_json::json!({ "ok": false, "error": "Invalid server name" });
    };
    let mut conf = vpn_dir().join(format!("{name}.conf"));
    if !conf.exists() {
        return serde_json::json!({ "ok": false, "error": "No config imported for this server" });
    }
    // Kill switch armed + hostname endpoint: DNS is blocked until a tunnel is up,
    // so WireGuard couldn't resolve it. Connect via the address the filters
    // already permit instead (a copy in vpn\pinned, same tunnel name, inside
    // the hardened key directory). Not armed / IP endpoints: the original file.
    let text = match std::fs::read_to_string(&conf) {
        Ok(t) => t,
        Err(e) => return serde_json::json!({ "ok": false, "error": format!("Couldn't read the config: {e}") }),
    };
    let mut pinned_note = None;
    match wfp::pin_endpoints_if_armed(&text) {
        Ok(None) => {}
        Ok(Some(pinned)) => {
            let dir = vpn_dir().join("pinned");
            let path = dir.join(format!("{name}.conf"));
            if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, pinned)) {
                return serde_json::json!({ "ok": false, "error": format!("Couldn't prepare the config for the armed kill switch: {e}") });
            }
            conf = path;
            pinned_note = Some("Connected by IP address: the kill switch blocks DNS until the tunnel is up.");
        }
        Err(e) => return serde_json::json!({ "ok": false, "error": e }),
    }
    // Argument vector, no shell: the path never passes through a parser.
    let out = std::process::Command::new(WIREGUARD_EXE)
        .arg("/installtunnelservice")
        .arg(&conf)
        .creation_flags(util::NO_WINDOW)
        .output();
    let (ok, stderr) = match out {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => (false, format!("WireGuard for Windows not found ({e})")),
    };
    // The new tunnel interface needs its WFP permit if the switch is armed. A
    // failed re-arm leaves the previous filters in force — say so.
    let killswitch_error = if ok { wfp::rearm_if_armed() } else { None };
    serde_json::json!({ "ok": ok, "error": stderr, "tunnel": name,
        "killswitch_error": killswitch_error, "note": if ok { pinned_note } else { None } })
}

#[tauri::command]
async fn vpn_disconnect() -> serde_json::Value {
    crate::util::blocking(move || vpn_disconnect_sync()).await
}

// Uninstall every WireGuard tunnel service (not just stop it — a stopped
// service with automatic start comes back on the next boot) and report what
// actually happened.
fn vpn_disconnect_sync() -> serde_json::Value {
    let (out, _, _) = ps("Get-Service -Name 'WireGuardTunnel$*' -ErrorAction SilentlyContinue | ForEach-Object { $_.Name }");
    let mut errors = Vec::new();
    let mut stopped = 0;
    for svc in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(name) = svc.strip_prefix("WireGuardTunnel$").and_then(vpn_tunnel_name) else { continue };
        match std::process::Command::new(WIREGUARD_EXE)
            .arg("/uninstalltunnelservice")
            .arg(&name)
            .creation_flags(util::NO_WINDOW)
            .status()
        {
            Ok(st) if st.success() => stopped += 1,
            Ok(st) => errors.push(format!("{name}: exit {}", st.code().unwrap_or(-1))),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    serde_json::json!({ "ok": errors.is_empty(), "stopped": stopped, "error": errors.join("; ") })
}

/// Forget a tunnel: delete its imported config (and the kill switch's pinned
/// copy) so a broken or unwanted config can't keep blocking the kill switch.
/// Refuses while that tunnel's service exists — disconnect first. If the kill
/// switch is armed it is rebuilt without the forgotten endpoint.
#[tauri::command]
async fn vpn_forget(name: String) -> serde_json::Value {
    crate::util::blocking(move || vpn_forget_sync(name)).await
}

fn vpn_forget_sync(name: String) -> serde_json::Value {
    let Some(name) = vpn_tunnel_name(&name) else {
        return serde_json::json!({ "ok": false, "error": "Invalid server name" });
    };
    let (out, _, _) = ps_env(
        "@(Get-Service -Name ('WireGuardTunnel$' + $env:GL_NAME) -ErrorAction SilentlyContinue).Count",
        &[("GL_NAME", name.as_str())],
    );
    if out.trim() != "0" {
        return serde_json::json!({ "ok": false, "error": format!("\"{name}\" is connected (or its tunnel service still exists). Disconnect it first.") });
    }
    let mut removed = 0;
    for path in [vpn_dir().join(format!("{name}.conf")), vpn_dir().join("pinned").join(format!("{name}.conf"))] {
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return serde_json::json!({ "ok": false, "error": format!("Couldn't delete {}: {e}", path.display()) }),
        }
    }
    let killswitch_error = wfp::rearm_if_armed();
    serde_json::json!({ "ok": true, "removed": removed, "killswitch_error": killswitch_error })
}

// Phase 5: real WFP filters (dynamic BFE session) replace the old
// New-NetFirewallRule block-all rule. Same command name — frontend unchanged.
#[tauri::command]
async fn vpn_killswitch(app: tauri::AppHandle, enable: bool) -> serde_json::Value {
    crate::util::blocking(move || vpn_killswitch_sync(app, enable)).await
}

fn vpn_killswitch_sync(app: tauri::AppHandle, enable: bool) -> serde_json::Value {
    let result = if enable { wfp::enable() } else { wfp::disable() };
    if enable && result["ok"].as_bool() != Some(true) {
        let err = result["error"].as_str().unwrap_or("arm failed");
        interceptor::emit_security_event(&app, "KILL SWITCH NOT ARMED", err, "warn");
    }
    if result["ok"].as_bool() == Some(true) {
        if enable {
            let n = result["endpoints"].as_array().map_or(0, Vec::len);
            let detail = if result["tunnel_found"].as_bool() == Some(true) {
                format!("WFP filters live — only loopback, the VPN tunnel and {n} endpoint address(es) may pass")
            } else {
                format!("WFP filters live — NO tunnel up: only loopback and {n} VPN endpoint address(es) may pass")
            };
            match result["warning"].as_str() {
                Some(w) => interceptor::emit_security_event(&app, "KILL SWITCH ARMED", &format!("{detail}. {w}"), "warn"),
                None => interceptor::emit_security_event(&app, "KILL SWITCH ARMED", &detail, "ok"),
            }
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
async fn import_wg_config(raw: String, name: String, replace: Option<bool>) -> serde_json::Value {
    crate::util::blocking(move || import_wg_config_sync(raw, name, replace.unwrap_or(false))).await
}

/// Imports under the CANONICAL tunnel name (`vpn_tunnel_name`) and returns it:
/// "New York" and "NewYork" are the same tunnel/adapter, so the UI must key its
/// records by the returned name. An existing config is never overwritten unless
/// the caller explicitly confirms with `replace`.
fn import_wg_config_sync(raw: String, name: String, replace: bool) -> serde_json::Value {
    let clean: String = raw
        .chars()
        .filter(|c| (*c >= ' ' && *c <= '~') || *c == '\n' || *c == '\r')
        .collect();
    if !clean.contains("[Interface]") || !clean.contains("[Peer]") {
        return serde_json::json!({ "ok": false, "error": "Invalid WireGuard config structure" });
    }
    // Field-level validation: the mandatory keys must be present and well-formed
    // before we persist the file, so a malformed paste fails here with a clear
    // message instead of silently producing a tunnel that won't come up. Error
    // text never echoes key material.
    if let Err(e) = validate_wg_config(&clean) {
        return serde_json::json!({ "ok": false, "error": e });
    }
    let Some(safe) = vpn_tunnel_name(&name) else {
        return serde_json::json!({ "ok": false,
            "error": "Give the server a name using letters, digits, - or _ (max 32)." });
    };
    let dir = vpn_dir();
    let _ = std::fs::create_dir_all(&dir);
    // Lock the directory down BEFORE writing the key file, so the new .conf
    // inherits the restricted ACL and no other standard user can read it.
    harden_vpn_dir_acls(&dir);
    let path = dir.join(format!("{safe}.conf"));
    let written = if replace {
        std::fs::write(&path, &clean)
    } else {
        // create_new: refuse to silently replace another tunnel's keys.
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, clean.as_bytes()))
    };
    match written {
        Ok(_) => serde_json::json!({ "ok": true, "path": path, "name": safe }),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => serde_json::json!({
            "ok": false, "exists": true, "name": safe,
            "error": format!("A tunnel saved as \"{safe}\" already exists."),
        }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    }
}

// A WireGuard key is 32 bytes, base64-encoded → exactly 44 chars with one
// trailing '=' pad. Shape-check only (no decode); never logs the value.
fn is_wg_key(s: &str) -> bool {
    s.len() == 44
        && s.as_bytes()[43] == b'='
        && s.bytes()
            .take(43)
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

// host:port (IPv4 / hostname / [IPv6]:port), no whitespace, port in 1..=65535.
fn is_valid_endpoint(ep: &str) -> bool {
    if ep.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((host, port)) = ep.rsplit_once(':') else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    !host.is_empty() && port.parse::<u16>().map(|p| p > 0).unwrap_or(false)
}

// Validate the mandatory WireGuard fields: [Interface] PrivateKey and [Peer]
// PublicKey must be present and key-shaped; an Endpoint, if given, must be
// host:port. Comments (`#…`) are ignored. Returns a user-facing error string.
fn validate_wg_config(text: &str) -> Result<(), String> {
    let mut section = "";
    let (mut iface_priv, mut peer_pub, mut peer_endpoint) = (None, None, None);
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = if line.eq_ignore_ascii_case("[Interface]") {
                "interface"
            } else if line.eq_ignore_ascii_case("[Peer]") {
                "peer"
            } else {
                "other"
            };
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
        // Reject script-execution directives outright — a config GridLock persists
        // and hands to wireguard.exe must never carry PostUp/PreUp/PostDown/PreDown.
        if matches!(k.as_str(), "postup" | "preup" | "postdown" | "predown") {
            return Err("Script directives (PostUp/PreUp/PostDown/PreDown) are not allowed".into());
        }
        match (section, k.as_str()) {
            ("interface", "privatekey") => iface_priv = Some(v),
            ("peer", "publickey") => peer_pub = Some(v),
            ("peer", "endpoint") => peer_endpoint = Some(v),
            _ => {}
        }
    }
    match iface_priv {
        Some(ref k) if is_wg_key(k) => {}
        Some(_) => return Err("[Interface] PrivateKey is not a valid WireGuard key".into()),
        None => return Err("Missing PrivateKey in [Interface]".into()),
    }
    match peer_pub {
        Some(ref k) if is_wg_key(k) => {}
        Some(_) => return Err("[Peer] PublicKey is not a valid WireGuard key".into()),
        None => return Err("Missing PublicKey in [Peer]".into()),
    }
    if let Some(ep) = peer_endpoint {
        if !is_valid_endpoint(&ep) {
            return Err("[Peer] Endpoint must be in host:port form".into());
        }
    }
    // Every [Peer] Endpoint, with the kill switch's rules (e.g. IPv6 needs
    // brackets), so a config that can't connect while armed is caught here.
    wfp::validate_endpoints(text)?;
    Ok(())
}

// Restrict C:\ProgramData\GridLock\vpn (WireGuard private keys) to SYSTEM,
// Administrators and the current user only. Without this the directory inherits
// ProgramData's default ACL, under which any authenticated standard user could
// read another user's private keys. Strips inheritance and re-grants an explicit
// minimal DACL (well-known SIDs avoid localized group-name issues); existing
// configs are reset to inherit it. Runs once per process.
fn harden_vpn_dir_acls(dir: &std::path::Path) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    // Grant the token's own user SID — not %USERDOMAIN%\%USERNAME%, which any
    // process can set to name a different account.
    let mut grants = vec!["*S-1-5-18:(OI)(CI)F".to_string(), "*S-1-5-32-544:(OI)(CI)F".to_string()];
    if let Some(sid) = util::current_user_sid() {
        grants.push(format!("*{sid}:(OI)(CI)F"));
    }
    let icacls = format!("{}\\System32\\icacls.exe", crate::watchdog::windows_dir());
    // The grant on the directory only, then existing configs reset to inherit it:
    // (OI)(CI) grants applied with /T after /inheritance:r could leave a FILE
    // with no ACEs at all, unreadable even by an elevated GridLock.
    let _ = std::process::Command::new(&icacls)
        .arg(dir)
        .args(["/inheritance:r", "/C", "/Q", "/grant:r"])
        .args(&grants)
        .creation_flags(util::NO_WINDOW)
        .status();
    let _ = std::process::Command::new(&icacls)
        .arg(dir.join("*"))
        .args(["/reset", "/T", "/C", "/Q"])
        .creation_flags(util::NO_WINDOW)
        .status();
}

// ICMP latency to a server endpoint (host or host:port). Native IcmpSendEcho —
// no PowerShell (which also stops working under Policy Guard's Constrained
// Language Mode). IPv4 targets; the host is resolved off the UI thread.
#[tauri::command]
async fn vpn_ping(host: String) -> serde_json::Value {
    crate::util::blocking(move || {
        let ms = ping_ms(&host).map_or(-1, i64::from);
        serde_json::json!({ "ok": ms >= 0, "ms": ms })
    })
    .await
}

fn ping_ms(host: &str) -> Option<u32> {
    use std::net::{IpAddr, ToSocketAddrs};
    use windows::Win32::NetworkManagement::IpHelper::{
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY,
    };
    let cleaned: String = host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        .collect();
    let target = cleaned.split(':').next().filter(|t| !t.is_empty())?;
    let v4 = (target, 0u16).to_socket_addrs().ok()?.find_map(|a| match a.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    })?;
    unsafe {
        let h = IcmpCreateFile().ok()?;
        let payload = [0u8; 32];
        // Reply buffer: one ICMP_ECHO_REPLY + payload + 8 bytes for an ICMP error.
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 8];
        let n = IcmpSendEcho(
            h,
            u32::from_ne_bytes(v4.octets()),
            payload.as_ptr() as *const _,
            payload.len() as u16,
            None,
            reply.as_mut_ptr() as *mut _,
            reply.len() as u32,
            1200,
        );
        let _ = IcmpCloseHandle(h);
        if n == 0 {
            return None;
        }
        let r = std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        (r.Status == 0).then_some(r.RoundTripTime)
    }
}

// Received/sent bytes for the active WireGuard tunnel interface (named after the
// imported config, alphanumeric-filtered to match how the .conf is stored).
#[tauri::command]
async fn vpn_traffic(name: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(safe) = vpn_tunnel_name(&name) else {
            return serde_json::json!({ "ok": false });
        };
        // Native counters via GetIfEntry2 — no PowerShell. In this app the
        // WireGuard tunnel's adapter alias equals the (alphanumeric) config name.
        match iface_octets(&safe) {
            Some((rx, tx)) => serde_json::json!({ "ok": true, "rx": rx, "tx": tx }),
            None => serde_json::json!({ "ok": false }),
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// Total bytes (received, sent) for the network interface whose alias matches
// `alias`, read natively from the IP Helper stack: resolve the alias to a LUID,
// then GetIfEntry2 for the live octet counters. None if the interface is absent.
#[cfg(target_os = "windows")]
fn iface_octets(alias: &str) -> Option<(u64, u64)> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceAliasToLuid, GetIfEntry2, MIB_IF_ROW2,
    };
    use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
    let alias_w: Vec<u16> = alias.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut luid = NET_LUID_LH::default();
        if ConvertInterfaceAliasToLuid(PCWSTR(alias_w.as_ptr()), &mut luid) != ERROR_SUCCESS {
            return None;
        }
        let mut row = MIB_IF_ROW2 {
            InterfaceLuid: luid,
            ..Default::default()
        };
        if GetIfEntry2(&mut row) != ERROR_SUCCESS {
            return None;
        }
        Some((row.InOctets, row.OutOctets))
    }
}

#[cfg(not(target_os = "windows"))]
fn iface_octets(_alias: &str) -> Option<(u64, u64)> {
    None
}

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
async fn apply_oc_limits(core_offset: i32, mem_offset: i32, power_limit: u32) -> serde_json::Value {
    crate::util::blocking(move || apply_oc_limits_sync(core_offset, mem_offset, power_limit)).await
}

fn apply_oc_limits_sync(core_offset: i32, mem_offset: i32, power_limit: u32) -> serde_json::Value {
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
    let (core_cap, mem_cap) = (core_cap.max(0), mem_cap.max(0));
    let core = core_offset.clamp(-(core_cap / 2), core_cap);
    let mem = mem_offset.clamp(-(mem_cap / 2), mem_cap);
    let pwr = precision::clamp_power(power_limit, pwr_floor, pwr_hw_max);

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

// Live GPU telemetry for the OC Suite dashboard — temp, fan %, live core/mem
// clocks, power draw and utilisation in one nvidia-smi round-trip. Read-only;
// nothing here changes hardware state.
#[tauri::command(async)]
fn gpu_telemetry() -> serde_json::Value {
    let q = nvidia_smi(
        "--query-gpu=temperature.gpu,fan.speed,clocks.current.graphics,\
         clocks.current.memory,power.draw,utilization.gpu \
         --format=csv,noheader,nounits",
    );
    let line = q.as_deref().and_then(|s| s.lines().next()).unwrap_or("");
    let f: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
    let num = |i: usize| f.get(i).and_then(|s| s.parse::<f64>().ok());
    serde_json::json!({
        "ok": !line.is_empty(),
        "temp": num(0), "fan": num(1), "core_clock": num(2),
        "mem_clock": num(3), "power": num(4), "util": num(5),
    })
}

// Generate three SAFE, hardware-derived OC profiles. Every number comes from
// `get_oc_limits`, which already clamps to a per-GPU safe envelope, so the
// Performance profile can never request a damaging value. Power in watts;
// core/mem are clock OFFSETS in MHz (never absolute). No voltage — by design.
#[tauri::command]
async fn oc_profiles() -> serde_json::Value {
    crate::util::blocking(move || oc_profiles_sync()).await
}

fn oc_profiles_sync() -> serde_json::Value {
    let limits = get_oc_limits();
    if !limits["is_nvidia"].as_bool().unwrap_or(false) {
        return serde_json::json!({
            "ok": false,
            "error": "Safe OC profiles are only generated for NVIDIA GPUs right now.",
            "gpu_name": limits["gpu_name"].clone(),
        });
    }
    let core_max = limits["core_clock_max"].as_i64().unwrap_or(0);
    let mem_max = limits["mem_clock_max"].as_i64().unwrap_or(0);
    let pwr_max = limits["power_limit_max"].as_u64().unwrap_or(300) as i64;
    let pwr_min = limits["power_limit_min"].as_u64().unwrap_or(0) as i64;
    let pwr_cur = limits["power_limit_current"].as_u64().unwrap_or(pwr_max as u64) as i64;
    // Silent power floor: 65% of max but never below the hardware minimum.
    let silent_pwr = ((pwr_max as f64 * 0.65).round() as i64).max(pwr_min.max(1));

    let profiles = serde_json::json!([
        {
            "id": "silent",
            "name": "Silent",
            "desc": "Caps power for a cooler, quieter card. Stock clocks, lower limit — best for light loads and heat-sensitive rigs.",
            "core_offset": 0, "mem_offset": 0, "power_limit": silent_pwr,
        },
        {
            "id": "balanced",
            "name": "Balanced",
            "desc": "Stock clocks at the current power limit. The safe default — exactly what the GPU ships with.",
            "core_offset": 0, "mem_offset": 0, "power_limit": pwr_cur,
        },
        {
            "id": "performance",
            "name": "Performance",
            "desc": "Max power limit with conservative core/memory clock offsets — extra FPS while staying inside the safe envelope (no voltage changes).",
            "core_offset": (core_max / 2), "mem_offset": (mem_max / 2), "power_limit": pwr_max,
        }
    ]);

    serde_json::json!({
        "ok": true,
        "gpu_name": limits["gpu_name"].clone(),
        "gpu_vram": limits["gpu_vram"].clone(),
        "power_limit_min": pwr_min,
        "power_limit_max": pwr_max,
        "core_clock_max": core_max,
        "mem_clock_max": mem_max,
        "profiles": profiles,
    })
}

// Drop the current working directory and PATH from the DLL search order for every
// subsequent LoadLibrary in this process — a process-wide defence against
// DLL-planting. LOAD_LIBRARY_SEARCH_DEFAULT_DIRS keeps the application directory,
// System32 and any AddDllDirectory entries, so legitimate loads (WebView2,
// plugins) still resolve while an attacker-planted DLL in the cwd cannot.
#[cfg(target_os = "windows")]
fn harden_dll_search() {
    use windows::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    };
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    }
}

#[cfg(not(target_os = "windows"))]
fn harden_dll_search() {}

fn main() {
    // First thing: harden the DLL search path before any runtime LoadLibrary runs.
    harden_dll_search();
    // WebView2 honours WEBVIEW2_* environment variables — extra browser args
    // (e.g. --remote-debugging-port), an alternate browser executable folder, a
    // user-data folder. Any same-user process can set them (HKCU\Environment), and
    // once GridLock relaunches elevated that would hand its privileged IPC to
    // whoever drives the webview. Drop them all before any webview is created.
    let webview_vars: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(k, _)| k)
        .filter(|k| k.to_string_lossy().to_ascii_uppercase().starts_with("WEBVIEW2_"))
        .collect();
    for k in webview_vars {
        // SAFETY: single-threaded at this point — no other thread reads the env yet.
        unsafe { std::env::remove_var(k) };
    }
    // SECURITY (S6): lock C:\ProgramData\GridLock to SYSTEM+Admins before any state
    // file lands there. The LocalSystem watchdog replays a marker from this dir as
    // registry writes at boot, so it must never be standard-user-writable.
    watchdog::harden_data_dir();
    metrics::spawn_cpu_sampler();
    // Pre-warm NVAPI + snapshot the 3D settings off the UI path so the NVIDIA
    // tab's Control Panel list renders instantly on first open.
    nvapi::warm();
    // Migrate pre-Phase-3 installs: retire the PowerShell scheduled-task watcher.
    interceptor::cleanup_legacy_watcher();

    tauri::Builder::default()
        // Single-instance guard: if GridLock is already running, a second launch
        // hands its argv to the live process (which surfaces + focuses its window)
        // and then exits. Must be the FIRST plugin registered so it fires before
        // any window/tray setup of the duplicate process. One instance, always.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // The app launching means this boot reached the desktop and GridLock
            // runs — commit any pending reboot-revert change. No-op unless we've
            // actually rebooted since it was armed (boot-id guarded), so it never
            // disarms the guard before the risky reboot. Belt-and-suspenders to the
            // gridlock-svc boot watchdog, which is the primary committer at boot.
            let _ = watchdog::confirm_healthy();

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
            metrics::get_uptime,
            metrics::set_metrics_active,
            metrics::get_hardware_info,
            metrics::get_processes,
            metrics::kill_process,
            apply_registry,
            read_registry,
            restore::restore_one,
            restore::restore_all,
            restore::list_manifest,
            eula::eula_status,
            eula::eula_accept,
            eula::eula_decline,
            watchdog_status,
            watchdog_disarm,
            capability::host_capabilities,
            presentmon::pm_available,
            presentmon::pm_capture,
            presentmon::pm_report_finalize,
            presentmon::pm_list_reports,
            presentmon::pm_report_delete,
            elevation_status,
            relaunch_as_admin,
            scan_security,
            get_security_status,
            defender_scan,
            defender_eta,
            vpn_connect,
            vpn_disconnect,
            vpn_forget,
            vpn_killswitch,
            vpn_ping,
            vpn_traffic,
            wfp::killswitch_status,
            policy_guard::policy_guard_status,
            policy_guard::policy_guard_arm,
            policy_guard::policy_guard_disarm,
            nvidia::nvidia_info,
            nvapi::nvcpl_get_settings,
            nvapi::nvcpl_apply_setting,
            nvapi::nvcpl_reset_setting,
            nvapi::nvcpl_apply_perf_levers,
            nvapi::nvcpl_reset_perf_levers,
            nvapi::fan_info,
            nvapi::fan_set,
            nvapi::fan_restore_auto,
            display::display_list,
            display::display_set_mode,
            display::display_confirm_mode,
            display::display_revert_mode,
            display::display_set_primary,
            display::display_topology,
            display::display_set_hdr,
            display::display_set_gamma,
            display::display_gamma_reset,
            import_wg_config,
            power::apply_oc_profile,
            power::power_throttle_status,
            power::core_parking_status,
            power::set_core_parking,
            amd::amd_cpu_status,
            amd::amd_power_repair,
            amd::amd_x3d_apply_recommended,
            amd::amd_vcache_start_service,
            amd::amd_vcache_set_default,
            amd::amd_vcache_app_add,
            amd::amd_vcache_app_remove,
            amd::amd_checks,
            amd::amd_gpu_status,
            amd::amd_open,
            amd::amd_bcd_remove,
            msimode::msimode_list,
            msimode::msimode_apply,
            troubleshoot::ts_repair,
            troubleshoot::ts_driver_scan,
            troubleshoot::ts_launch_pack,
            troubleshoot::ts_anticheat_check,
            drivers::drv_inventory,
            drivers::drv_wu_search,
            drivers::drv_wu_install,
            diagnose::diag_report,
            diagnose::diag_memory_test,
            scanner::scan_file,
            scanner::scan_url,
            scanner::vt_key_status,
            scanner::set_vt_key,
            scanner::clear_vt_key,
            interceptor::start_interceptor,
            interceptor::stop_interceptor,
            interceptor::interceptor_status,
            interceptor::interceptor_config,
            interceptor::set_interceptor_config,
            quarantine::quarantine_list,
            defense::defender_boosters,
            defense::open_windows_page,
            defense::defender_booster_set,
            defense::defender_boosters_recommended,
            quarantine::quarantine_file,
            quarantine::quarantine_restore,
            quarantine::quarantine_delete,
            malwarebytes::mb_status,
            malwarebytes::mb_detections,
            malwarebytes::mb_launch_scan,
            apply_oc_limits,
            gpu_telemetry,
            oc_profiles,
            precision::precision_apply,
            precision::precision_reset,
            precision::cpu_tune_get,
            precision::cpu_tune_apply,
            precision::create_restore_point,
            precision::open_system_restore,
            tweaks::tweak_action,
            tweaks::winget_install,
            tweaks::remove_registry,
            tweaks::classic_menu_status,
            tweaks::classic_menu_set,
            tweaks::ultimate_status,
            tweaks::ultimate_set,
            tweaks::tweak_restore_point,
            debloat::debloat_removable,
            debloat::debloat_uninstall,
            debloat::debloat_auto,
            debloat::debloat_catalog,
            debloat::debloat_install,
            latency::latency_run,
            latency::latency_cancel,
            latency::latency_running,
            latency::latency_detect,
            latency::latency_apply,
            gamepath::gamepath_round,
            gamedetect::gamepath_detect,
        ])
        .build(tauri::generate_context!())
        .expect("GridLock failed to start")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                nvapi::release_fans_on_exit();
            }
        });
}
