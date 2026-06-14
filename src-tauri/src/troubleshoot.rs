// Troubleshooter backend — system repair (SFC/DISM/CHKDSK), network & Windows
// Update resets, driver health, the built-in Windows troubleshooter packs, and
// an anti-cheat compatibility probe. Every long-running repair is async on a
// blocking worker (same pattern as `defender_scan`) so the UI never freezes.
//
// Anti-cheat note (FACEIT / Vanguard / Ricochet / EAC / BattlEye): everything
// here shells out to Microsoft's own signed tools (sfc.exe, dism.exe,
// chkdsk, netsh, pnputil, msdt) through documented interfaces. GridLock loads
// no kernel driver, injects into no process, and touches no game memory —
// exactly the surface kernel anti-cheats permit.
use crate::util::ps;
use serde_json::Value;

// ── Repairs ──────────────────────────────────────────────────
// Fixed allowlist: the frontend can only pick a target, never compose a
// command line.
fn repair_cmd(target: &str) -> Option<(&'static str, &'static str)> {
    Some(match target {
        "sfc" => ("sfc /scannow", "System File Checker"),
        "dism_check" => ("DISM /Online /Cleanup-Image /CheckHealth", "DISM CheckHealth"),
        "dism_scan" => ("DISM /Online /Cleanup-Image /ScanHealth", "DISM ScanHealth"),
        "dism_restore" => ("DISM /Online /Cleanup-Image /RestoreHealth", "DISM RestoreHealth"),
        "chkdsk" => ("chkdsk C: /scan", "CHKDSK online scan"),
        "net_reset" => (
            "ipconfig /flushdns; netsh winsock reset; netsh int ip reset",
            "Network stack reset",
        ),
        "wu_reset" => (
            "net stop wuauserv; net stop bits; net stop cryptsvc; \
             Rename-Item C:\\Windows\\SoftwareDistribution SoftwareDistribution.old -Force -ErrorAction SilentlyContinue; \
             net start cryptsvc; net start bits; net start wuauserv",
            "Windows Update reset",
        ),
        _ => return None,
    })
}

#[tauri::command]
pub async fn ts_repair(target: String) -> Value {
    tauri::async_runtime::spawn_blocking(move || {
        let Some((cmd, label)) = repair_cmd(&target) else {
            return serde_json::json!({ "ok": false, "error": "Unknown repair target" });
        };
        let (stdout, stderr, ok) = ps(cmd);
        // sfc/dism write progress junk; keep the last ~40 meaningful lines.
        let tail = |s: &str| -> String {
            let lines: Vec<&str> = s
                .lines()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect();
            let start = lines.len().saturating_sub(40);
            lines[start..].join("\n")
        };
        let needs_admin = !ok
            && (stderr.contains("denied")
                || stderr.contains("740")
                || stdout.contains("administrator")
                || stderr.contains("administrator"));
        serde_json::json!({
            "ok": ok,
            "label": label,
            "output": tail(&stdout),
            "error": if needs_admin {
                "Access denied — run GridLock as Administrator for system repairs.".to_string()
            } else { tail(&stderr) },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── Driver health ────────────────────────────────────────────
#[tauri::command]
pub async fn ts_driver_scan() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        // Re-enumerate the device tree (detects missing/changed hardware),
        // then list every device the PnP manager flags as broken.
        let (_, _, _) = ps("pnputil /scan-devices");
        let (out, stderr, ok) = ps(
            "Get-PnpDevice -ErrorAction SilentlyContinue | \
             Where-Object { $_.Status -eq 'Error' -or $_.Status -eq 'Degraded' } | \
             ForEach-Object { \"$($_.Status)`t$($_.Class)`t$($_.FriendlyName)\" }",
        );
        if !ok {
            return serde_json::json!({ "ok": false, "error": stderr });
        }
        let devices: Vec<Value> = out
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let mut parts = l.splitn(3, '\t');
                serde_json::json!({
                    "status": parts.next().unwrap_or("").trim(),
                    "class": parts.next().unwrap_or("").trim(),
                    "name": parts.next().unwrap_or("").trim(),
                })
            })
            .collect();
        serde_json::json!({ "ok": true, "rescanned": true, "problem_devices": devices })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── Windows troubleshooter packs ─────────────────────────────
// msdt packs still ship on Win10/early Win11; newer Win11 builds retired msdt
// in favour of ms-settings "Get Help" troubleshooters, so each entry carries a
// settings-URI fallback. Allowlisted — the frontend only sends an id.
fn pack(id: &str) -> Option<(&'static str, &'static str)> {
    // (msdt pack id, ms-settings fallback URI)
    Some(match id {
        "internet" => ("NetworkDiagnosticsWeb", "ms-settings:troubleshoot"),
        "adapter" => ("NetworkDiagnosticsNetworkAdapter", "ms-settings:network-status"),
        "audio" => ("AudioPlaybackDiagnostic", "ms-settings:troubleshoot"),
        "recording" => ("AudioRecordingDiagnostic", "ms-settings:troubleshoot"),
        "bluetooth" => ("BluetoothDiagnostic", "ms-settings:bluetooth"),
        "update" => ("WindowsUpdateDiagnostic", "ms-settings:troubleshoot"),
        "printer" => ("PrinterDiagnostic", "ms-settings:printers"),
        "power" => ("PowerDiagnostic", "ms-settings:powersleep"),
        "search" => ("SearchDiagnostic", "ms-settings:cortana-windowssearch"),
        "device" => ("DeviceDiagnostic", "ms-settings:troubleshoot"),
        "keyboard" => ("KeyboardDiagnostic", "ms-settings:typing"),
        _ => return None,
    })
}

#[tauri::command]
pub async fn ts_launch_pack(id: String) -> Value {
    tauri::async_runtime::spawn_blocking(move || {
        let Some((msdt_id, fallback)) = pack(&id) else {
            return serde_json::json!({ "ok": false, "error": "Unknown troubleshooter" });
        };
        let msdt_exists = std::path::Path::new("C:\\Windows\\System32\\msdt.exe").exists();
        if msdt_exists {
            // Spawn detached — the wizard is its own window.
            let spawned = std::process::Command::new("C:\\Windows\\System32\\msdt.exe")
                .args(["/id", msdt_id])
                .spawn()
                .is_ok();
            if spawned {
                return serde_json::json!({ "ok": true, "via": "msdt",
                    "msg": format!("Launched the {} troubleshooter", msdt_id) });
            }
        }
        // Win11 24H2+: msdt retired → open the matching Settings page.
        let (_, stderr, ok) = ps(&format!("Start-Process '{}'", fallback));
        serde_json::json!({ "ok": ok, "via": "settings",
            "msg": "Opened Windows Settings troubleshooters (msdt retired on this build)",
            "error": stderr })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── Anti-cheat compatibility probe ───────────────────────────
#[tauri::command]
pub async fn ts_anticheat_check() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        // (display name, service names to probe)
        let probes: [(&str, &[&str]); 5] = [
            ("Riot Vanguard (Valorant/LoL)", &["vgc", "vgk"]),
            ("FACEIT Anti-Cheat", &["FACEIT"]),
            ("Easy Anti-Cheat", &["EasyAntiCheat", "EasyAntiCheat_EOS"]),
            ("BattlEye", &["BEService"]),
            ("ESEA", &["ESEADriver2"]),
        ];
        let mut found: Vec<Value> = Vec::new();
        for (name, services) in probes {
            for svc in services {
                let (out, _, ok) = ps(&format!(
                    "(Get-Service -Name '{}' -ErrorAction SilentlyContinue).Status",
                    svc
                ));
                let status = out.trim().to_string();
                if ok && !status.is_empty() {
                    found.push(serde_json::json!({
                        "name": name, "service": svc, "status": status,
                    }));
                    break;
                }
            }
        }
        serde_json::json!({ "ok": true, "anticheats": found })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}
