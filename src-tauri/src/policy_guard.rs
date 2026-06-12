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
//     works across app restarts.
use crate::util::ps;

const STATE_DIR: &str = "C:\\ProgramData\\GridLock\\policyguard";

fn state_path() -> String {
    format!("{}\\state.json", STATE_DIR)
}

fn read_state() -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(state_path()).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_state(v: &serde_json::Value) -> Result<(), String> {
    std::fs::create_dir_all(STATE_DIR).map_err(|e| e.to_string())?;
    std::fs::write(state_path(), v.to_string()).map_err(|e| e.to_string())
}

// The .cip CiTool/BFE keeps under CodeIntegrity while the policy is live.
fn active_cip(guid: &str) -> String {
    format!(
        "C:\\Windows\\System32\\CodeIntegrity\\CiPolicies\\Active\\{{{}}}.cip",
        guid
    )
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

// Build + deploy the policy. `enforce: false` (audit) is the safe default the
// UI starts with; `enforce: true` actually blocks unsigned execution.
#[tauri::command]
pub async fn policy_guard_arm(enforce: bool) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        // One PowerShell round-trip using the in-box ConfigCI module. Template →
        // fresh policy ID → rule options (3 = audit mode, 16 = update w/o
        // reboot) → compile to .cip → deploy via CiTool.
        let enforce_ps = if enforce { "$true" } else { "$false" };
        let script = format!(
            r#"$ErrorActionPreference='Stop'
$enforce = {enforce_ps}
$tpl = 'C:\Windows\schemas\CodeIntegrity\ExamplePolicies\SignedReputable.xml'
if (-not (Test-Path $tpl)) {{ $tpl = 'C:\Windows\schemas\CodeIntegrity\ExamplePolicies\DefaultWindows_Audit.xml' }}
if (-not (Test-Path $tpl)) {{ throw 'No WDAC template policy found on this Windows build' }}
$dir = '{STATE_DIR}'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$xml = Join-Path $dir 'policy.xml'
Copy-Item $tpl $xml -Force
$id = Set-CIPolicyIdInfo -FilePath $xml -PolicyName 'GridLock Policy Guard' -ResetPolicyID
$guid = ([string]$id).Trim('{{}}')
Set-CIPolicyVersion -FilePath $xml -Version '1.0.0.0'
if ($enforce) {{ Set-RuleOption -FilePath $xml -Option 3 -Delete }} else {{ Set-RuleOption -FilePath $xml -Option 3 }}
Set-RuleOption -FilePath $xml -Option 16
$cip = Join-Path $dir "$guid.cip"
ConvertFrom-CIPolicy -XmlFilePath $xml -BinaryFilePath $cip | Out-Null
$citool = "$env:windir\System32\CiTool.exe"
$reboot = $false
if (Test-Path $citool) {{
  & $citool --update-policy $cip --json | Out-Null
  if ($LASTEXITCODE -ne 0) {{ throw "CiTool deploy failed (exit $LASTEXITCODE)" }}
}} else {{
  Copy-Item $cip "$env:windir\System32\CodeIntegrity\CiPolicies\Active\{{$guid}}.cip" -Force
  $reboot = $true
}}
@{{ guid = $guid; reboot = $reboot }} | ConvertTo-Json -Compress"#,
        );
        let (out, err, ok) = ps(&script);
        if !ok || out.is_empty() {
            return serde_json::json!({ "ok": false, "deployed": false,
                "error": if err.is_empty() { "Policy build failed (admin rights required)".into() } else { err } });
        }
        let parsed: serde_json::Value = match serde_json::from_str(out.lines().last().unwrap_or("")) {
            Ok(v) => v,
            Err(e) => return serde_json::json!({ "ok": false, "deployed": false,
                "error": format!("Unexpected deploy output: {e}") }),
        };
        let guid = parsed["guid"].as_str().unwrap_or_default().to_string();
        let reboot = parsed["reboot"].as_bool().unwrap_or(false);
        let mode = if enforce { "enforce" } else { "audit" };
        if let Err(e) = write_state(&serde_json::json!({ "guid": guid, "mode": mode })) {
            return serde_json::json!({ "ok": false, "deployed": true,
                "error": format!("Policy deployed but state save failed: {e}") });
        }
        serde_json::json!({
            "ok": true, "deployed": true, "mode": mode, "reboot_pending": reboot,
            "msg": if enforce {
                "Policy Guard ENFORCING — unsigned/unreputable code is blocked system-wide."
            } else {
                "Policy Guard in AUDIT mode — violations are logged (CodeIntegrity event log), nothing is blocked."
            }
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "deployed": false, "error": e.to_string() }))
}

// Full rollback: remove the live policy via CiTool (immediate on 22H2+),
// delete the active .cip as belt-and-braces, clear persisted state.
#[tauri::command]
pub async fn policy_guard_disarm() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        let Some(state) = read_state() else {
            return serde_json::json!({ "ok": true, "deployed": false, "mode": "none",
                "msg": "Policy Guard was not deployed." });
        };
        let guid = state["guid"].as_str().unwrap_or_default().to_string();
        if guid.is_empty() || !guid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            let _ = std::fs::remove_file(state_path());
            return serde_json::json!({ "ok": true, "deployed": false, "mode": "none" });
        }
        let script = format!(
            r#"$citool = "$env:windir\System32\CiTool.exe"
if (Test-Path $citool) {{ & $citool --remove-policy '{{{guid}}}' --json | Out-Null }}
Remove-Item -Path '{cip}' -Force -ErrorAction SilentlyContinue
'removed'"#,
            cip = active_cip(&guid),
        );
        let (_, err, ok) = ps(&script);
        let still_active = std::path::Path::new(&active_cip(&guid)).exists();
        if still_active {
            return serde_json::json!({ "ok": false, "deployed": true,
                "error": if err.is_empty() {
                    "Could not remove the policy (admin rights required). Manual escape hatch: delete the .cip from C:\\Windows\\System32\\CodeIntegrity\\CiPolicies\\Active and reboot.".to_string()
                } else { err } });
        }
        let _ = std::fs::remove_file(state_path());
        let _ = ok;
        serde_json::json!({ "ok": true, "deployed": false, "mode": "none",
            "msg": "Policy Guard removed — no code-integrity policy from GridLock remains." })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "deployed": true, "error": e.to_string() }))
}
