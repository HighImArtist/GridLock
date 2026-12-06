//! The Windows action catalog's command lines (`crate::actions` names the
//! actions; `windows::actions` runs them). Platform-neutral data so the rules
//! below are tested on every OS:
//!
//! * a one-tool action is a System32 program run by absolute path with the
//!   clean environment (`crate::winenv`), no PowerShell involved;
//! * a script calls external programs only as `& "$sys32\tool.exe"` and
//!   builds Windows paths from `$win` / `$sys32` (literals from the API, set
//!   by the prologue), never from `$env:SystemRoot` or a bare tool name;
//! * user folders arrive as `$env:GL_USER_TEMP` / `$env:GL_USER_LOCALAPPDATA`
//!   (shell known folders), never from `GetTempPath()`, which in the
//!   elevated helper is the admin-only temp folder.

use gridlock_core::protocol::Response;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinAction {
    /// A PowerShell script (after `winenv::ps_prologue`).
    Ps(&'static str),
    /// System32 tools run one after another. `{sysdrive}` in an argument is
    /// the system drive (`C:`). The result is the last tool's (the legacy
    /// script's rule); every tool's output is shown.
    Tools(&'static [(&'static str, &'static [&'static str])]),
}

pub fn action(id: &str) -> Option<WinAction> {
    use WinAction::{Ps, Tools};
    Some(match id {
        "win.act.diagtrack-off" => {
            Ps("Stop-Service DiagTrack -Force -ErrorAction SilentlyContinue; Set-Service DiagTrack -StartupType Disabled")
        }
        "win.act.diagtrack-on" => Ps("Set-Service DiagTrack -StartupType Automatic; Start-Service DiagTrack"),
        // Exactly the two jobs the description names. Windows 11 24H2 and
        // Server 2025 protect the Compatibility Appraiser task: even an
        // administrator gets "Access is denied", so each task is tried on its
        // own and the answer says which ones Windows kept.
        "win.act.telemetry-tasks-off" => Ps(
            "$done = @(); $kept = @(); \
             foreach ($n in @('\\Microsoft\\Windows\\Application Experience\\Microsoft Compatibility Appraiser','\\Microsoft\\Windows\\Customer Experience Improvement Program\\Consolidator')) { \
               $t = Get-ScheduledTask -TaskPath ((Split-Path $n) + '\\') -TaskName (Split-Path $n -Leaf) -ErrorAction SilentlyContinue; \
               if (-not $t) { continue }; \
               try { $t | Disable-ScheduledTask -ErrorAction Stop | Out-Null; $done += $t.TaskName } catch { $kept += $t.TaskName } }; \
             if ($done.Count) { 'Switched off: ' + ($done -join ', ') + '.' }; \
             if ($kept.Count) { 'Windows protects this task on this version, so it stays on: ' + ($kept -join ', ') + '.' }; \
             if (-not $done.Count -and -not $kept.Count) { 'Neither task exists on this Windows.' }; \
             if (-not $done.Count -and $kept.Count) { exit 1 }",
        ),
        "win.act.telemetry-tasks-on" => Ps(
            "$done = @(); $kept = @(); \
             foreach ($n in @('\\Microsoft\\Windows\\Application Experience\\Microsoft Compatibility Appraiser','\\Microsoft\\Windows\\Customer Experience Improvement Program\\Consolidator')) { \
               $t = Get-ScheduledTask -TaskPath ((Split-Path $n) + '\\') -TaskName (Split-Path $n -Leaf) -ErrorAction SilentlyContinue; \
               if (-not $t) { continue }; \
               if ($t.State -ne 'Disabled') { $done += $t.TaskName; continue }; \
               try { $t | Enable-ScheduledTask -ErrorAction Stop | Out-Null; $done += $t.TaskName } catch { $kept += $t.TaskName } }; \
             if ($done.Count) { 'On: ' + ($done -join ', ') + '.' }; \
             if ($kept.Count) { 'Windows refused to change: ' + ($kept -join ', ') + '.'; exit 1 }",
        ),
        "win.act.sysmain-off" => Ps("Stop-Service SysMain -Force -ErrorAction SilentlyContinue; Set-Service SysMain -StartupType Disabled"),
        "win.act.sysmain-on" => Ps("Set-Service SysMain -StartupType Automatic; Start-Service SysMain"),
        "win.act.hibernate-off" => Tools(&[("powercfg.exe", &["/hibernate", "off"])]),
        "win.act.hibernate-on" => Tools(&[("powercfg.exe", &["/hibernate", "on"])]),
        // One walker for both temp-clean entries (the legacy System Tweaks one
        // used Remove-Item -Recurse, which follows junctions; this one doesn't).
        "win.act.temp-clean" | "win.repair.temp-clean" => Ps(TEMP_CLEAN_PS),
        "win.repair.sfc" => Tools(&[("sfc.exe", &["/scannow"])]),
        "win.repair.dism-check" => Tools(&[("dism.exe", &["/Online", "/Cleanup-Image", "/CheckHealth"])]),
        "win.repair.dism-scan" => Tools(&[("dism.exe", &["/Online", "/Cleanup-Image", "/ScanHealth"])]),
        "win.repair.dism-restore" => Tools(&[("dism.exe", &["/Online", "/Cleanup-Image", "/RestoreHealth"])]),
        "win.repair.dism-cleanup" => Tools(&[("dism.exe", &["/Online", "/Cleanup-Image", "/StartComponentCleanup"])]),
        "win.repair.chkdsk" => Tools(&[("chkdsk.exe", &["{sysdrive}", "/scan"])]),
        "win.repair.wu-reset" => Ps("$net = Join-Path $sys32 'net.exe'; \
             & $net stop wuauserv; & $net stop bits; & $net stop cryptsvc; $ok = $true; \
             try { $sd = Join-Path $win 'SoftwareDistribution'; \
                   if (Test-Path -LiteralPath \"$sd.old\") { Remove-Item -LiteralPath \"$sd.old\" -Recurse -Force -ErrorAction Stop }; \
                   Rename-Item -LiteralPath $sd 'SoftwareDistribution.old' -ErrorAction Stop } \
             catch { $ok = $false; Write-Error $_ } \
             finally { & $net start cryptsvc; & $net start bits; & $net start wuauserv }; \
             if (-not $ok) { exit 1 }"),
        "win.repair.store-reset" => Ps("$p = Start-Process -FilePath (Join-Path $sys32 'WSReset.exe') -PassThru; \
             if (-not $p.WaitForExit(120000)) { 'WSReset is still running - the Store opens when it finishes.' } \
             else { 'Microsoft Store cache cleared.' }"),
        "win.repair.audio-restart" => Ps("$ErrorActionPreference='Stop'; \
             Restart-Service -Name AudioEndpointBuilder -Force; Start-Service -Name Audiosrv; \
             Get-Service AudioEndpointBuilder, Audiosrv | ForEach-Object { \"$($_.Name): $($_.Status)\" }"),
        "win.repair.spooler-reset" => Ps("$ok = $true; Stop-Service -Name Spooler -Force -ErrorAction SilentlyContinue; \
             try { $q = Join-Path $sys32 'spool\\PRINTERS'; $n = 0; \
                   Get-ChildItem -LiteralPath $q -File -Force -ErrorAction Stop | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction Stop; $n++ }; \
                   \"Removed $n stuck print job file(s).\" } \
             catch { $ok = $false; Write-Error $_ } \
             finally { Start-Service -Name Spooler }; \
             \"Spooler: $((Get-Service Spooler).Status)\"; if (-not $ok) { exit 1 }"),
        "win.repair.dns-renew" => {
            Ps("$ip = Join-Path $sys32 'ipconfig.exe'; & $ip /flushdns; if ($LASTEXITCODE -ne 0) { exit 1 }; & $ip /renew; \
             if ($LASTEXITCODE -ne 0) { 'Note: some adapters could not renew (disconnected or static IP) - see above.' }; exit 0")
        }
        "win.repair.shell-reregister" => {
            Ps("$ok = $true; foreach ($n in 'Microsoft.Windows.StartMenuExperienceHost','Microsoft.Windows.ShellExperienceHost') { \
               $pkg = Get-AppxPackage -Name $n; if (-not $pkg) { \"$n not installed - skipped\"; continue }; \
               try { Add-AppxPackage -DisableDevelopmentMode -Register (Join-Path $pkg.InstallLocation 'AppxManifest.xml') -ErrorAction Stop; \"$n re-registered\" } \
               catch { $ok = $false; \"$n failed: $($_.Exception.Message)\" } }; if (-not $ok) { exit 1 }")
        }
        "win.repair.icon-cache" => Ps(ICON_CACHE_PS),
        _ => return None,
    })
}

/// A console tool's output as text. `sfc` and some others write UTF-16LE
/// when redirected; everything else is taken as UTF-8 (lossy).
pub fn decode_tool_output(b: &[u8]) -> String {
    let nuls = b.iter().skip(1).step_by(2).filter(|c| **c == 0).count();
    if b.len() >= 2 && nuls * 2 >= b.len() / 2 {
        let start = if b.starts_with(&[0xFF, 0xFE]) { 2 } else { 0 };
        let units: Vec<u16> = b[start..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(b).into_owned()
}

/// Fill `{sysdrive}` in a tool argument.
pub fn tool_arg(a: &str, system_drive: &str) -> String {
    a.replace("{sysdrive}", system_drive)
}

// Deletes files older than a day from the user temp folder and Windows\Temp.
// Walks the tree itself and never descends into reparse points.
pub const TEMP_CLEAN_PS: &str = r#"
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
$roots = @($env:GL_USER_TEMP, (Join-Path $win 'Temp')) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -Unique
foreach ($r in $roots) { Clean $r }
"Folders: $($roots -join ', ')"
"Removed $($st.n) file(s), freed {0:N1} MB. Skipped $($st.skip) in use or protected (normal)." -f ($st.freed / 1MB)
"#;

pub const ICON_CACHE_PS: &str = r#"
if (-not $env:GL_USER_LOCALAPPDATA) { throw 'Your AppData folder could not be found' }
$dir = Join-Path $env:GL_USER_LOCALAPPDATA 'Microsoft\Windows\Explorer'
Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 800
$n = 0; $skip = 0
$files = @(Get-ChildItem -LiteralPath $dir -Force -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -like 'iconcache_*.db' -or $_.Name -like 'thumbcache_*.db' })
$legacy = Join-Path $env:GL_USER_LOCALAPPDATA 'IconCache.db'
if (Test-Path -LiteralPath $legacy) { $files += Get-Item -LiteralPath $legacy -Force }
foreach ($f in $files) { try { Remove-Item -LiteralPath $f.FullName -Force -ErrorAction Stop; $n++ } catch { $skip++ } }
$back = $false
for ($i = 0; $i -lt 20; $i++) { if (Get-Process -Name explorer -ErrorAction SilentlyContinue) { $back = $true; break }; Start-Sleep -Milliseconds 500 }
if (-not $back) { Start-Process -FilePath (Join-Path $win 'explorer.exe') }
"Deleted $n cache file(s); $skip locked (rebuilt on next sign-in)."
"Explorer restarted."
"#;

pub const RESTORE_POINT_PS: &str = r#"
$ErrorActionPreference = 'Stop'
function Get-Last { Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Sort-Object SequenceNumber | Select-Object -Last 1 }
$b = Get-Last
$err = ''
try { Checkpoint-Computer -Description 'GridLock - before system tweaks' -RestorePointType MODIFY_SETTINGS -WarningAction SilentlyContinue }
catch { $err = $_.Exception.Message }
$a = Get-Last
$when = ''
if ($a) { $when = ([Management.ManagementDateTimeConverter]::ToDateTime($a.CreationTime)).ToString('yyyy-MM-dd HH:mm') }
$created = [bool]($a -and (-not $b -or $a.SequenceNumber -ne $b.SequenceNumber))
[pscustomobject]@{ created = $created; last = $when; error = $err } | ConvertTo-Json -Compress
"#;

/// The restore-point script's JSON → result (pure; ported with its tests).
pub fn interpret_restore_point(stdout: &str, stderr: &str) -> Response {
    let v: Value = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
    if v.is_null() {
        let e = if stderr.trim().is_empty() { "Couldn't run System Restore" } else { stderr.trim() };
        return Response::err(e);
    }
    let created = v["created"].as_bool().unwrap_or(false);
    let last = v["last"].as_str().unwrap_or("").to_string();
    let err = v["error"].as_str().unwrap_or("").trim().to_string();
    if created {
        return Response::ok(format!("Restore point created ({last})"), json!({ "created": true, "last": last }));
    }
    if !err.is_empty() {
        return Response::err(format!(
            "No restore point was made: {err} System Restore may be turned off — check System Properties → System Protection."
        ));
    }
    if !last.is_empty() {
        return Response::ok(
            format!(
                "Windows allows one new restore point per 24 hours — the newest is from {last}, so no new one was made. You can still roll back to that point."
            ),
            json!({ "created": false, "throttled": true, "last": last }),
        );
    }
    Response::err(
        "No restore point was made and none exist — System Restore looks turned off for this drive. Turn it on in System Properties → System Protection.",
    )
}

/// Script text that must never appear in a GridLock script: environment
/// values a user can set, and the temp path API (admin-only in the helper).
pub const FORBIDDEN_IN_SCRIPTS: &[&str] = &[
    "$env:systemroot",
    "$env:windir",
    "$env:systemdrive",
    "$env:localappdata",
    "$env:path",
    "$env:temp",
    "gettemppath",
    "$env:programfiles",
];

/// The rules above, for one script.
pub fn script_problems(script: &str) -> Vec<String> {
    let lower = script.to_ascii_lowercase();
    let mut v: Vec<String> = crate::winenv::bare_tool_calls(script).into_iter().map(|t| format!("bare tool call {t}")).collect();
    v.extend(FORBIDDEN_IN_SCRIPTS.iter().filter(|f| lower.contains(*f)).map(|f| format!("uses {f}")));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_windows_action_uses_absolute_tools_and_api_paths() {
        let mut n = 0;
        for a in crate::actions::ACTIONS.iter().filter(|a| a.os == crate::actions::Os::Windows) {
            match action(a.id) {
                Some(WinAction::Ps(s)) => {
                    assert!(script_problems(s).is_empty(), "{}: {:?}", a.id, script_problems(s));
                    n += 1;
                }
                Some(WinAction::Tools(tools)) => {
                    for (exe, _) in tools {
                        assert!(crate::winenv::bare_tool_name(exe), "{}: {exe}", a.id);
                    }
                    n += 1;
                }
                None => {}
            }
        }
        assert!(n >= 20, "{n}");
        for s in [TEMP_CLEAN_PS, ICON_CACHE_PS, RESTORE_POINT_PS] {
            assert!(script_problems(s).is_empty(), "{:?}", script_problems(s));
        }
        assert_eq!(tool_arg("{sysdrive}", "D:"), "D:");
        let utf16: Vec<u8> = "Verification 100% complete.".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode_tool_output(&utf16), "Verification 100% complete.");
        assert_eq!(decode_tool_output("Windows IP-configuratie".as_bytes()), "Windows IP-configuratie");
        assert_eq!(decode_tool_output(b""), "");
    }

    #[test]
    fn the_old_scripts_would_have_failed_these_rules() {
        assert!(!script_problems("net stop wuauserv; $sd = Join-Path $env:SystemRoot 'x'").is_empty());
        assert!(!script_problems("$roots = @([IO.Path]::GetTempPath())").is_empty());
        assert!(!script_problems("chkdsk $env:SystemDrive /scan").is_empty());
    }

    #[test]
    fn restore_point_results_tell_the_truth() {
        assert!(interpret_restore_point(r#"{"created":true,"last":"2026-01-01 10:00","error":""}"#, "").ok);
        let t = interpret_restore_point(r#"{"created":false,"last":"2026-01-01 10:00","error":""}"#, "");
        assert!(t.ok && t.message.contains("24 hours"));
        assert!(!interpret_restore_point(r#"{"created":false,"last":"","error":"disabled"}"#, "").ok);
        assert!(!interpret_restore_point("", "boom").ok);
    }
}
