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

// Run a helper script elevated (one UAC prompt) and return the result-file
// contents. GridLock itself runs unelevated; CiTool policy changes require
// admin, so the deploy/remove step — and ONLY that step — elevates. The helper
// is written by Rust with paths baked in: no frontend input ever reaches it.
fn run_elevated_helper(name: &str, body: &str) -> Result<String, String> {
    let helper = format!("{STATE_DIR}\\{name}.ps1");
    let result = format!("{STATE_DIR}\\{name}.result");
    let _ = std::fs::remove_file(&result);
    std::fs::create_dir_all(STATE_DIR).map_err(|e| e.to_string())?;
    std::fs::write(&helper, body).map_err(|e| e.to_string())?;
    let (_, err, ok) = ps(&format!(
        "Start-Process powershell -Verb RunAs -Wait -ArgumentList \
         '-NoProfile','-ExecutionPolicy','Bypass','-WindowStyle','Hidden','-File','{helper}'"
    ));
    let _ = std::fs::remove_file(&helper);
    if !ok {
        return Err(if err.to_lowercase().contains("cancel") {
            "Elevation declined — Policy Guard changes need the UAC prompt approved.".into()
        } else {
            err
        });
    }
    std::fs::read_to_string(&result)
        .map_err(|_| "Elevated step produced no result (UAC declined or CiTool missing)".into())
}

// Build + deploy the policy. `enforce: false` (audit) is the safe default the
// UI starts with; `enforce: true` actually blocks unsigned/unreputable code.
#[tauri::command]
pub async fn policy_guard_arm(enforce: bool) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        // Phase 1 (unelevated): build the policy with the in-box ConfigCI module.
        // SignedReputable.xml was removed from current Win11 builds, so we
        // recreate it: DefaultWindows template + option 14 (Intelligent Security
        // Graph) = Windows, Microsoft-signed AND reputably-signed apps allowed —
        // exactly the behaviour the UI advertises. Option 3 = audit, 16 = update
        // without reboot. The script's ONLY stdout is the new policy GUID.
        let enforce_ps = if enforce { "$true" } else { "$false" };
        let build = format!(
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
        let (out, err, ok) = ps(&build);
        let guid = out.lines().last().unwrap_or("").trim().to_lowercase();
        if !ok || !valid_guid(&guid) {
            return serde_json::json!({ "ok": false, "deployed": false,
                "error": if err.is_empty() { format!("Policy build failed (unexpected output: {out})") } else { err } });
        }

        // Phase 2 (elevated, one UAC prompt): deploy via CiTool and start the
        // AppID telemetry service the ISG option needs. Helper paths are
        // Rust-built from the validated GUID only.
        let cip = format!("{STATE_DIR}\\{guid}.cip");
        let result_path = format!("{STATE_DIR}\\deploy.result");
        let helper = format!(
            "$r = & \"$env:windir\\System32\\CiTool.exe\" --update-policy '{cip}' --json\r\n\
             & \"$env:windir\\System32\\appidtel.exe\" start 2>$null\r\n\
             Set-Content -LiteralPath '{result_path}' -Value \"$r\" -Encoding utf8\r\n"
        );
        match run_elevated_helper("deploy", &helper) {
            Ok(res) if res.contains("\"OperationResult\":0") => {}
            Ok(res) => {
                return serde_json::json!({ "ok": false, "deployed": false,
                    "error": format!("CiTool rejected the policy: {}", res.trim()) })
            }
            Err(e) => return serde_json::json!({ "ok": false, "deployed": false, "error": e }),
        }

        let mode = if enforce { "enforce" } else { "audit" };
        if let Err(e) = write_state(&serde_json::json!({ "guid": guid, "mode": mode })) {
            return serde_json::json!({ "ok": false, "deployed": true,
                "error": format!("Policy deployed but state save failed: {e}") });
        }
        serde_json::json!({
            "ok": true, "deployed": true, "mode": mode, "reboot_pending": false,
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
        let guid = state["guid"].as_str().unwrap_or_default().to_lowercase();
        if !valid_guid(&guid) {
            let _ = std::fs::remove_file(state_path());
            return serde_json::json!({ "ok": true, "deployed": false, "mode": "none" });
        }
        // Elevated removal (one UAC prompt): CiTool removes the live policy
        // immediately on 22H2+; deleting the Active .cip is belt-and-braces.
        let result_path = format!("{STATE_DIR}\\remove.result");
        let helper = format!(
            "$r = & \"$env:windir\\System32\\CiTool.exe\" --remove-policy '{{{guid}}}' --json\r\n\
             Remove-Item -LiteralPath '{cip}' -Force -ErrorAction SilentlyContinue\r\n\
             Set-Content -LiteralPath '{result_path}' -Value \"$r\" -Encoding utf8\r\n",
            cip = active_cip(&guid),
        );
        if let Err(e) = run_elevated_helper("remove", &helper) {
            return serde_json::json!({ "ok": false, "deployed": true, "error": e });
        }
        if std::path::Path::new(&active_cip(&guid)).exists() {
            return serde_json::json!({ "ok": false, "deployed": true,
                "error": "Could not remove the policy. Manual escape hatch: delete the .cip from C:\\Windows\\System32\\CodeIntegrity\\CiPolicies\\Active and reboot." });
        }
        let _ = std::fs::remove_file(state_path());
        serde_json::json!({ "ok": true, "deployed": false, "mode": "none",
            "msg": "Policy Guard removed — no code-integrity policy from GridLock remains." })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "deployed": true, "error": e.to_string() }))
}
