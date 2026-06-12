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
pub fn vault_set_key(key: String) -> serde_json::Value {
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
pub fn vault_key_status() -> serde_json::Value {
    match vault_read_key() {
        Some(k) => serde_json::json!({ "ok": true, "present": true, "hint": key_hint(&k) }),
        None => serde_json::json!({ "ok": true, "present": false }),
    }
}

#[tauri::command]
pub fn vault_delete_key() -> serde_json::Value {
    match vault_entry().and_then(|e| e.delete_credential().map_err(|e| e.to_string())) {
        Ok(_) => serde_json::json!({ "ok": true, "present": false }),
        Err(e) => serde_json::json!({ "ok": false, "error": format!("Credential Manager: {e}") }),
    }
}

// Blind proxy to the Anthropic Messages API: the frontend sends the chat
// history, Rust attaches the vaulted key server-side. Key never crosses IPC.
#[tauri::command]
pub async fn ai_chat(messages: Vec<serde_json::Value>) -> serde_json::Value {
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
