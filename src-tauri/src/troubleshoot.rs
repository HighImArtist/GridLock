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
        "chkdsk" => ("chkdsk $env:SystemDrive /scan", "CHKDSK online scan"),
        "net_reset" => (
            "ipconfig /flushdns; netsh winsock reset; netsh int ip reset",
            "Network stack reset",
        ),
        "wu_reset" => (
            // A previous run's .old copy is cleared first — the rename used to
            // fail silently on every second run while still reporting success.
            // Services restart whatever happens; a failed rename fails the repair.
            "net stop wuauserv; net stop bits; net stop cryptsvc; $ok = $true; \
             try { $sd = Join-Path $env:SystemRoot 'SoftwareDistribution'; \
                   if (Test-Path -LiteralPath \"$sd.old\") { Remove-Item -LiteralPath \"$sd.old\" -Recurse -Force -ErrorAction Stop }; \
                   Rename-Item -LiteralPath $sd 'SoftwareDistribution.old' -ErrorAction Stop } \
             catch { $ok = $false; Write-Error $_ } \
             finally { net start cryptsvc; net start bits; net start wuauserv }; \
             if (-not $ok) { exit 1 }",
            "Windows Update reset",
        ),
        "dism_cleanup" => (
            "DISM /Online /Cleanup-Image /StartComponentCleanup",
            "DISM component cleanup",
        ),
        // wsreset clears the Store cache, then opens the Store; it is waited
        // on for at most two minutes so a lingering window can't hang the job.
        "store_reset" => (
            "$p = Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\\WSReset.exe') -PassThru; \
             if (-not $p.WaitForExit(120000)) { 'WSReset is still running - the Store opens when it finishes.' } \
             else { 'Microsoft Store cache cleared.' }",
            "Microsoft Store cache reset",
        ),
        "temp_clean" => (TEMP_CLEAN_PS, "Clear temp files"),
        // Restarting AudioEndpointBuilder with -Force also stops its dependent
        // Audiosrv; both are started again explicitly.
        "audio_restart" => (
            "$ErrorActionPreference='Stop'; \
             Restart-Service -Name AudioEndpointBuilder -Force; Start-Service -Name Audiosrv; \
             Get-Service AudioEndpointBuilder, Audiosrv | ForEach-Object { \"$($_.Name): $($_.Status)\" }",
            "Restart audio services",
        ),
        "spooler_reset" => (
            "$ok = $true; Stop-Service -Name Spooler -Force -ErrorAction SilentlyContinue; \
             try { $q = Join-Path $env:SystemRoot 'System32\\spool\\PRINTERS'; $n = 0; \
                   Get-ChildItem -LiteralPath $q -File -Force -ErrorAction Stop | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction Stop; $n++ }; \
                   \"Removed $n stuck print job file(s).\" } \
             catch { $ok = $false; Write-Error $_ } \
             finally { Start-Service -Name Spooler }; \
             \"Spooler: $((Get-Service Spooler).Status)\"; if (-not $ok) { exit 1 }",
            "Reset print spooler",
        ),
        // Renew only (no /release) so the connection doesn't drop first.
        // A disconnected or static-IP adapter makes /renew exit non-zero even
        // when the active one renewed, so that is reported, not failed.
        "dns_renew" => (
            "ipconfig /flushdns; if ($LASTEXITCODE -ne 0) { exit 1 }; ipconfig /renew; \
             if ($LASTEXITCODE -ne 0) { 'Note: some adapters could not renew (disconnected or static IP) - see above.' }; exit 0",
            "Flush DNS and renew DHCP",
        ),
        // Current user only, the two shell packages only, from their own
        // installed manifests — never the "re-register every app for all users"
        // one-liner that can break other apps.
        "shell_reregister" => (
            "$ok = $true; foreach ($n in 'Microsoft.Windows.StartMenuExperienceHost','Microsoft.Windows.ShellExperienceHost') { \
               $pkg = Get-AppxPackage -Name $n; if (-not $pkg) { \"$n not installed - skipped\"; continue }; \
               try { Add-AppxPackage -DisableDevelopmentMode -Register (Join-Path $pkg.InstallLocation 'AppxManifest.xml') -ErrorAction Stop; \"$n re-registered\" } \
               catch { $ok = $false; \"$n failed: $($_.Exception.Message)\" } }; if (-not $ok) { exit 1 }",
            "Re-register Start menu",
        ),
        "icon_cache" => (ICON_CACHE_PS, "Rebuild icon and thumbnail cache"),
        _ => return None,
    })
}

/// Repairs that need an elevated token. Checked up front so the user gets the
/// Restart-as-Administrator prompt instead of a cryptic tool error.
pub fn repair_needs_admin(target: &str) -> bool {
    matches!(
        target,
        "sfc" | "dism_check" | "dism_scan" | "dism_restore" | "dism_cleanup" | "chkdsk" | "net_reset"
            | "wu_reset" | "audio_restart" | "spooler_reset" | "dns_renew"
    )
}

// Deletes files older than a day from the user temp folder and Windows\Temp.
// Walks the tree itself and never descends into reparse points (junctions /
// symlinks), so a link planted in %TEMP% can't redirect deletion elsewhere.
// Files in use or protected are skipped and counted.
const TEMP_CLEAN_PS: &str = r#"
$cut = (Get-Date).AddDays(-1); $st = @{ freed = [int64]0; n = 0; skip = 0 }
function Clean([string]$dir) {
  foreach ($it in @(Get-ChildItem -LiteralPath $dir -Force -ErrorAction SilentlyContinue)) {
    if ($it.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
    if ($it.PSIsContainer) {
      Clean $it.FullName
      if (-not (Get-ChildItem -LiteralPath $it.FullName -Force -ErrorAction SilentlyContinue | Select-Object -First 1) -and $it.LastWriteTime -lt $cut) {
        Remove-Item -LiteralPath $it.FullName -Force -ErrorAction SilentlyContinue
      }
    } elseif ($it.LastWriteTime -lt $cut) {
      $len = $it.Length
      try { Remove-Item -LiteralPath $it.FullName -Force -ErrorAction Stop; $st.freed += $len; $st.n++ } catch { $st.skip++ }
    }
  }
}
$roots = @([IO.Path]::GetTempPath(), (Join-Path $env:SystemRoot 'Temp')) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -Unique
foreach ($r in $roots) { Clean $r }
"Folders: $($roots -join ', ')"
"Removed $($st.n) file(s), freed {0:N1} MB. Skipped $($st.skip) in use or protected (normal)." -f ($st.freed / 1MB)
"#;

// Kills Explorer, deletes the per-user icon/thumbnail cache databases, then
// lets Windows restart the shell (AutoRestartShell) — only starting it
// ourselves if it hasn't come back, so it never ends up running elevated
// unless there was no other way.
const ICON_CACHE_PS: &str = r#"
$dir = Join-Path $env:LOCALAPPDATA 'Microsoft\Windows\Explorer'
Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 800
$n = 0; $skip = 0
$files = @(Get-ChildItem -LiteralPath $dir -Force -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -like 'iconcache_*.db' -or $_.Name -like 'thumbcache_*.db' })
$legacy = Join-Path $env:LOCALAPPDATA 'IconCache.db'
if (Test-Path -LiteralPath $legacy) { $files += Get-Item -LiteralPath $legacy -Force }
foreach ($f in $files) { try { Remove-Item -LiteralPath $f.FullName -Force -ErrorAction Stop; $n++ } catch { $skip++ } }
$back = $false
for ($i = 0; $i -lt 20; $i++) { if (Get-Process -Name explorer -ErrorAction SilentlyContinue) { $back = $true; break }; Start-Sleep -Milliseconds 500 }
if (-not $back) { Start-Process explorer.exe }
"Deleted $n cache file(s); $skip locked (rebuilt on next sign-in)."
"Explorer restarted."
"#;

#[tauri::command]
pub async fn ts_repair(target: String) -> Value {
    tauri::async_runtime::spawn_blocking(move || {
        let Some((cmd, label)) = repair_cmd(&target) else {
            return serde_json::json!({ "ok": false, "error": "Unknown repair target" });
        };
        if repair_needs_admin(&target) && !crate::regcore::is_elevated() {
            return serde_json::json!({ "ok": false, "needs_admin": true, "label": label,
                "error": "This repair needs administrator rights. Restart GridLock as administrator." });
        }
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
// Delegates to the native `anticheat` detector (no PowerShell Get-Service
// spawn): one comprehensive catalog, three native signals (service Start key,
// running process, driver .sys on disk). The Troubleshooter panel renders the
// returned `anticheats` list; `blocked` mirrors the OPTIMIZE lever gate.
#[tauri::command]
pub async fn ts_anticheat_check() -> Value {
    tauri::async_runtime::spawn_blocking(crate::anticheat::anticheat_detect)
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGETS: &[&str] = &[
        "sfc", "dism_check", "dism_scan", "dism_restore", "dism_cleanup", "chkdsk", "net_reset", "wu_reset",
        "store_reset", "temp_clean", "audio_restart", "spooler_reset", "dns_renew", "shell_reregister", "icon_cache",
    ];

    #[test]
    fn every_repair_target_resolves() {
        for t in TARGETS {
            let (cmd, label) = repair_cmd(t).unwrap_or_else(|| panic!("{t}"));
            assert!(!cmd.trim().is_empty() && !label.is_empty(), "{t}");
        }
        assert!(repair_cmd("rm -rf").is_none());
        // Per-user repairs must not demand admin.
        for t in ["store_reset", "temp_clean", "shell_reregister", "icon_cache"] {
            assert!(!repair_needs_admin(t), "{t}");
        }
        assert!(repair_needs_admin("dism_cleanup") && repair_needs_admin("spooler_reset"));
    }

    #[test]
    fn temp_clean_skips_reparse_points() {
        assert!(TEMP_CLEAN_PS.contains("ReparsePoint"));
        assert!(!TEMP_CLEAN_PS.contains("-Recurse"));
    }
}
