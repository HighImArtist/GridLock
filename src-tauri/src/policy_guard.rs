// ════════════════════════════════════════════════════════════
// POWERSHELL POLICY GUARD — signed-code-only execution via WDAC (App Control)
// ════════════════════════════════════════════════════════════
// The user asked for "SRP"; Software Restriction Policies are DEPRECATED since
// Windows 11 22H2 (no longer enforced on new builds). The supported successor
// for publisher/signature enforcement on all editions incl. Pro is WDAC /
// "App Control for Business". This module deploys a *signed-and-reputable*
// base policy derived from Microsoft's shipped template
// (schemas\CodeIntegrity\ExamplePolicies\SignedReputable.xml — allows Windows,
// Microsoft-signed and reputably-signed apps, blocks the rest).
//
// SAFETY MODEL (never lock the user out):
//   * Default arm mode is AUDIT — violations are only logged to the
//     CodeIntegrity event log, nothing is blocked. Enforce is opt-in and the
//     frontend double-confirms with an explicit warning first.
//   * Rollback is one call: CiTool --remove-policy <guid> (22H2+, takes effect
//     immediately, no reboot) plus deletion of the .cip from CiPolicies\Active.
//   * The policy is UNSIGNED, so it can always be removed locally by an admin
//     even if GridLock is uninstalled (documented escape hatch — delete
//     C:\Windows\System32\CodeIntegrity\CiPolicies\Active\{guid}.cip).
//   * State (active policy GUID + mode) persists in ProgramData so disarm
//     works across app restarts. Re-arming (audit ⇄ enforce) deploys the new
//     policy FIRST and only then removes the previous one, so there is never an
//     untracked policy left behind and never a moment with neither.
//   * GridLock's own (unsigned) install folder gets a FilePath allow rule —
//     otherwise Enforce would block GridLock.exe and gridlock-svc at next launch,
//     leaving no in-app way to disarm. Enforce is refused when GridLock isn't
//     installed in an admin-only folder (WDAC ignores FilePath rules elsewhere).
//   * Requires an elevated GridLock: the state folder is SYSTEM/Administrators
//     only (S6), and CiTool needs admin anyway. No helper scripts are written to
//     disk and later run elevated (that was a swap-before-run window).
use crate::util::ps_env;
use std::os::windows::process::CommandExt;

fn state_dir() -> String {
    crate::watchdog::program_data()
        .join("GridLock")
        .join("policyguard")
        .to_string_lossy()
        .into_owned()
}

fn state_path() -> String {
    format!("{}\\state.json", state_dir())
}

fn read_state() -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(state_path()).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_state(v: &serde_json::Value) -> Result<(), String> {
    std::fs::create_dir_all(state_dir()).map_err(|e| e.to_string())?;
    std::fs::write(state_path(), v.to_string()).map_err(|e| e.to_string())
}

fn windir() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string())
}

// The .cip CiTool/BFE keeps under CodeIntegrity while the policy is live.
fn active_cip(guid: &str) -> String {
    format!(
        "{}\\System32\\CodeIntegrity\\CiPolicies\\Active\\{{{}}}.cip",
        windir(),
        guid
    )
}

// Run CiTool (absolute System32 path, arguments passed as argv — no shell) and
// return its JSON stdout.
fn citool(args: &[&str]) -> Result<String, String> {
    let exe = format!("{}\\System32\\CiTool.exe", windir());
    let out = std::process::Command::new(exe)
        .args(args)
        .arg("--json")
        .creation_flags(crate::util::NO_WINDOW)
        .output()
        .map_err(|e| format!("CiTool unavailable (Windows 11 22H2+ required): {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn citool_ok(json: &str) -> bool {
    json.contains("\"OperationResult\":0")
}

fn needs_admin() -> serde_json::Value {
    serde_json::json!({ "ok": false, "needs_admin": true, "deployed": false,
        "error": "Policy Guard changes system-wide code integrity — restart GridLock as administrator." })
}

/// GridLock's install folder, if it's one only administrators can write
/// (under Program Files) — the only kind of folder a WDAC FilePath rule honours.
fn admin_only_install_dir() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_string_lossy().into_owned();
    let pf = [std::env::var("ProgramW6432").ok(), std::env::var("ProgramFiles").ok()];
    let lower = dir.to_ascii_lowercase();
    pf.iter()
        .flatten()
        .any(|p| !p.is_empty() && lower.starts_with(&format!("{}\\", p.to_ascii_lowercase())))
        .then_some(dir)
}

#[tauri::command]
pub async fn policy_guard_status() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        let Some(state) = read_state() else {
            return serde_json::json!({ "ok": true, "deployed": false, "mode": "none" });
        };
        let guid = state["guid"].as_str().unwrap_or_default().to_string();
        let mode = state["mode"].as_str().unwrap_or("audit").to_string();
        let deployed = !guid.is_empty() && std::path::Path::new(&active_cip(&guid)).exists();
        if !deployed {
            // Stale state (policy removed out-of-band) — self-heal.
            let _ = std::fs::remove_file(state_path());
        }
        serde_json::json!({
            "ok": true,
            "deployed": deployed,
            "mode": if deployed { mode } else { "none".into() },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "deployed": false, "error": e.to_string() }))
}

// Strict GUID check — this string is interpolated into scripts and paths, so
// nothing but a canonical 8-4-4-4-12 hex GUID may ever pass.
fn valid_guid(g: &str) -> bool {
    let parts: Vec<&str> = g.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, p)| p.len() == *len && p.chars().all(|c| c.is_ascii_hexdigit()))
}

// Build + deploy the policy. `enforce: false` (audit) is the safe default the
// UI starts with; `enforce: true` actually blocks unsigned/unreputable code.
#[tauri::command]
pub async fn policy_guard_arm(enforce: bool) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        if !crate::process_is_elevated() {
            return needs_admin();
        }
        let install_dir = admin_only_install_dir();
        if enforce && install_dir.is_none() {
            return serde_json::json!({ "ok": false, "deployed": false,
                "error": "Enforce needs GridLock installed under Program Files — from anywhere else WDAC would block GridLock itself and you couldn't turn Policy Guard off. Audit mode works from any location." });
        }
        let dir = state_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return serde_json::json!({ "ok": false, "deployed": false, "error": e.to_string() });
        }
        // Build the policy with the in-box ConfigCI module. SignedReputable.xml
        // was removed from current Win11 builds, so we recreate it:
        // DefaultWindows template + option 14 (Intelligent Security Graph) =
        // Windows, Microsoft-signed AND reputably-signed apps allowed — exactly
        // the behaviour the UI advertises — plus a FilePath allow rule for
        // GridLock's own folder. Option 3 = audit, 16 = update without reboot.
        // Paths arrive as $env:GL_* (never spliced into script text). The
        // script's ONLY stdout is the new policy GUID.
        let enforce_ps = if enforce { "$true" } else { "$false" };
        let build = format!(
            r#"$ErrorActionPreference='Stop'
$enforce = {enforce_ps}
$tpl = Join-Path $env:SystemRoot 'schemas\CodeIntegrity\ExamplePolicies\SignedReputable.xml'
if (-not (Test-Path -LiteralPath $tpl)) {{ $tpl = Join-Path $env:SystemRoot 'schemas\CodeIntegrity\ExamplePolicies\DefaultWindows_Audit.xml' }}
if (-not (Test-Path -LiteralPath $tpl)) {{ throw 'No WDAC template policy found on this Windows build' }}
$dir = $env:GL_STATE
$base = Join-Path $dir 'base.xml'
$xml = Join-Path $dir 'policy.xml'
Copy-Item -LiteralPath $tpl -Destination $base -Force
if ($env:GL_INSTALL) {{
  $rules = New-CIPolicyRule -FilePathRule (Join-Path $env:GL_INSTALL '*')
  Merge-CIPolicy -PolicyPaths $base -OutputFilePath $xml -Rules $rules | Out-Null
}} else {{
  Copy-Item -LiteralPath $base -Destination $xml -Force
}}
$id = Set-CIPolicyIdInfo -FilePath $xml -PolicyName 'GridLock Policy Guard' -ResetPolicyID
$guid = [regex]::Match([string]$id, '[0-9a-fA-F]{{8}}-[0-9a-fA-F]{{4}}-[0-9a-fA-F]{{4}}-[0-9a-fA-F]{{4}}-[0-9a-fA-F]{{12}}').Value
if (-not $guid) {{ throw "Could not parse policy GUID from: $id" }}
Set-CIPolicyVersion -FilePath $xml -Version '1.0.0.0'
Set-RuleOption -FilePath $xml -Option 14
if ($enforce) {{ Set-RuleOption -FilePath $xml -Option 3 -Delete }} else {{ Set-RuleOption -FilePath $xml -Option 3 }}
Set-RuleOption -FilePath $xml -Option 16
$cip = Join-Path $dir "$guid.cip"
ConvertFrom-CIPolicy -XmlFilePath $xml -BinaryFilePath $cip | Out-Null
$guid"#,
        );
        let (out, err, ok) = ps_env(
            &build,
            &[("GL_STATE", dir.as_str()), ("GL_INSTALL", install_dir.as_deref().unwrap_or(""))],
        );
        let guid = out.lines().last().unwrap_or("").trim().to_lowercase();
        if !ok || !valid_guid(&guid) {
            return serde_json::json!({ "ok": false, "deployed": false,
                "error": if err.is_empty() { format!("Policy build failed (unexpected output: {out})") } else { err } });
        }

        // Deploy the new policy before touching the old one.
        let cip = format!("{dir}\\{guid}.cip");
        match citool(&["--update-policy", &cip]) {
            Ok(res) if citool_ok(&res) => {}
            Ok(res) => {
                return serde_json::json!({ "ok": false, "deployed": false,
                    "error": format!("CiTool rejected the policy: {}", res.trim()) })
            }
            Err(e) => return serde_json::json!({ "ok": false, "deployed": false, "error": e }),
        }
        let _ = std::fs::remove_file(&cip);
        // The ISG option needs the AppID telemetry service running.
        let _ = std::process::Command::new(format!("{}\\System32\\appidtel.exe", windir()))
            .arg("start")
            .creation_flags(crate::util::NO_WINDOW)
            .status();

        // Retire the previously deployed GridLock policy (audit ⇄ enforce
        // switch). Best-effort: if it fails, keep tracking it so disarm still
        // reaches it.
        let mut leftover = Vec::new();
        if let Some(prev) = read_state() {
            for old in tracked_guids(&prev) {
                if old != guid && !remove_policy(&old) {
                    leftover.push(old);
                }
            }
        }

        let mode = if enforce { "enforce" } else { "audit" };
        if let Err(e) = write_state(&serde_json::json!({ "guid": guid, "mode": mode, "stale": leftover })) {
            return serde_json::json!({ "ok": false, "deployed": true,
                "error": format!("Policy deployed but state save failed: {e}") });
        }
        serde_json::json!({
            "ok": true, "deployed": true, "mode": mode, "reboot_pending": false,
            "msg": if enforce {
                "Policy Guard ENFORCING — unsigned/unreputable code is blocked system-wide (GridLock's own folder is allowed). Unsigned PowerShell scripts run in Constrained Language Mode."
            } else {
                "Policy Guard in AUDIT mode — violations are logged (CodeIntegrity event log), nothing is blocked."
            }
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "deployed": false, "error": e.to_string() }))
}

// Every GridLock policy GUID recorded in `state` (current + any earlier one a
// previous switch failed to remove), validated.
fn tracked_guids(state: &serde_json::Value) -> Vec<String> {
    let mut v: Vec<String> = state["stale"]
        .as_array()
        .map(|a| a.iter().filter_map(|g| g.as_str().map(str::to_lowercase)).collect())
        .unwrap_or_default();
    if let Some(g) = state["guid"].as_str() {
        v.push(g.to_lowercase());
    }
    v.retain(|g| valid_guid(g));
    v.sort();
    v.dedup();
    v
}

// Remove one live policy: CiTool (immediate on 22H2+) plus deleting the Active
// .cip as belt-and-braces. True once the .cip is gone.
fn remove_policy(guid: &str) -> bool {
    let _ = citool(&["--remove-policy", &format!("{{{guid}}}")]);
    let cip = active_cip(guid);
    let _ = std::fs::remove_file(&cip);
    !std::path::Path::new(&cip).exists()
}

// Full rollback: remove every tracked GridLock policy via CiTool (immediate on
// 22H2+), delete the active .cips as belt-and-braces, clear persisted state.
#[tauri::command]
pub async fn policy_guard_disarm() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        let Some(state) = read_state() else {
            return serde_json::json!({ "ok": true, "deployed": false, "mode": "none",
                "msg": "Policy Guard was not deployed." });
        };
        if !crate::process_is_elevated() {
            return needs_admin();
        }
        let failed: Vec<String> =
            tracked_guids(&state).into_iter().filter(|g| !remove_policy(g)).collect();
        if !failed.is_empty() {
            let _ = write_state(&serde_json::json!({ "guid": failed[0], "mode": state["mode"], "stale": failed[1..] }));
            return serde_json::json!({ "ok": false, "deployed": true,
                "error": "Could not remove the policy. Manual escape hatch: delete the GridLock .cip from C:\\Windows\\System32\\CodeIntegrity\\CiPolicies\\Active and reboot." });
        }
        let _ = std::fs::remove_file(state_path());
        serde_json::json!({ "ok": true, "deployed": false, "mode": "none",
            "msg": "Policy Guard removed — no code-integrity policy from GridLock remains." })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "deployed": true, "error": e.to_string() }))
}
