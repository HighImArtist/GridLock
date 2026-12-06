//! VirusTotal reputation, bring-your-own-key (ported from the legacy
//! `scanner.rs`). The key comes from the OS credential store on demand and is
//! only ever sent to www.virustotal.com in the `x-apikey` header. Lookups
//! share the free tier's budget of 4 requests a minute.

use super::keyring;
use crate::Platform;
use gridlock_core::protocol::Response;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use super::verdict::VtResult;

/// Cached after the first read; `Some(None)` = looked, nothing stored.
static KEY_CACHE: Mutex<Option<Option<String>>> = Mutex::new(None);
/// Simulation keeps its key in memory and never touches the real store.
static SIM_KEY: Mutex<Option<String>> = Mutex::new(None);
static CALLS: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

const API: &str = "https://www.virustotal.com/api/v3";

/// VT keys are 64 lowercase hex today; accept a tolerant alphanumeric range
/// so a format change doesn't lock users out, but reject obvious garbage.
pub fn valid_key(k: &str) -> bool {
    (32..=128).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn api_key(p: &Platform) -> Result<Option<String>, String> {
    if p.is_simulated() {
        return Ok(lock(&SIM_KEY).clone());
    }
    if let Some(k) = lock(&KEY_CACHE).as_ref() {
        return Ok(k.clone());
    }
    let k = keyring::read()?;
    *lock(&KEY_CACHE) = Some(k.clone());
    Ok(k)
}

/// Whether a key is stored (never the key itself).
pub fn key_status(p: &Platform) -> Value {
    match api_key(p) {
        Ok(k) => json!({ "ok": true, "has_key": k.is_some(), "store": keyring::STORE_NAME }),
        Err(e) => json!({ "ok": false, "has_key": false, "store": keyring::STORE_NAME, "error": e }),
    }
}

pub fn set_key(p: &Platform, key: &str) -> Response {
    let k = key.trim();
    if !valid_key(k) {
        return Response::err("That doesn't look like a VirusTotal API key (expected 64 hex characters)");
    }
    if p.is_simulated() {
        *lock(&SIM_KEY) = Some(k.to_string());
        return Response::ok("VirusTotal key saved", Value::Null);
    }
    match keyring::write(k) {
        Ok(()) => {
            *lock(&KEY_CACHE) = Some(Some(k.to_string()));
            Response::ok(format!("VirusTotal key saved in {}", keyring::STORE_NAME), Value::Null)
        }
        Err(e) => {
            *lock(&KEY_CACHE) = None;
            Response::err(format!("Could not save the key: {e}"))
        }
    }
}

pub fn clear_key(p: &Platform) -> Response {
    if p.is_simulated() {
        *lock(&SIM_KEY) = None;
        return Response::ok("VirusTotal key removed", Value::Null);
    }
    let r = keyring::delete();
    *lock(&KEY_CACHE) = None;
    match r {
        Ok(()) => Response::ok("VirusTotal key removed", Value::Null),
        Err(e) => Response::err(format!("Could not remove the key: {e}")),
    }
}

/// One token from the shared 4-per-60 s budget; false when spent.
fn take_token() -> bool {
    let mut calls = lock(&CALLS);
    let now = Instant::now();
    calls.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if calls.len() >= 4 {
        return false;
    }
    calls.push(now);
    true
}

fn agent() -> ureq::Agent {
    https_agent(Duration::from_secs(20))
}

/// GridLock's HTTPS client: https only, and `total` for a whole request.
pub(crate) fn https_agent(total: Duration) -> ureq::Agent {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(total))
        .timeout_connect(Some(Duration::from_secs(20)))
        .https_only(true)
        .http_status_as_error(false)
        .user_agent("GridLock");
    // Windows: the system's own TLS (SChannel) and root store; Linux: rustls
    // with Mozilla's roots.
    #[cfg(windows)]
    let cfg = cfg.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );
    ureq::Agent::new_with_config(cfg.build())
}

fn read_json(resp: &mut ureq::http::Response<ureq::Body>) -> Option<Value> {
    resp.body_mut().with_config().limit(4 * 1024 * 1024).read_json::<Value>().ok()
}

/// (malicious, suspicious, harmless, undetected) from a VT stats object.
fn stats(s: &Value) -> (u32, u32, u32, u32) {
    let g = |k: &str| s[k].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32;
    (g("malicious"), g("suspicious"), g("harmless"), g("undetected"))
}

pub fn found(body: &Value) -> VtResult {
    let (malicious, suspicious, harmless, undetected) = stats(&body["data"]["attributes"]["last_analysis_stats"]);
    VtResult::Found { malicious, suspicious, total: malicious + suspicious + harmless + undetected }
}

/// Hash reputation. Unavailable without a key, in simulation, or for anything
/// that isn't a SHA-256.
pub fn lookup(p: &Platform, sha256: &str) -> VtResult {
    if p.is_simulated() || super::verdict::parse_sha256(sha256).is_none() {
        return VtResult::Unavailable;
    }
    let Ok(Some(key)) = api_key(p) else { return VtResult::Unavailable };
    if !take_token() {
        return VtResult::RateLimited;
    }
    match agent().get(format!("{API}/files/{}", sha256.to_ascii_lowercase())).header("x-apikey", &key).call() {
        Ok(mut r) => match r.status().as_u16() {
            200 => read_json(&mut r).map(|j| found(&j)).unwrap_or(VtResult::Unavailable),
            404 => VtResult::NotFound,
            429 => VtResult::RateLimited,
            _ => VtResult::Unavailable,
        },
        Err(_) => VtResult::Unavailable,
    }
}

/// A clean http(s) URL with no whitespace or control characters.
pub fn valid_url(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() > 8
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Submit a URL for analysis and poll briefly for the verdict.
pub fn scan_url(p: &Platform, url: &str) -> Value {
    let url = url.trim();
    if !valid_url(url) {
        return json!({ "ok": false, "status": "error", "error": "Invalid URL — must start with http:// or https://" });
    }
    let key = match api_key(p) {
        Ok(Some(k)) => k,
        Ok(None) => {
            return json!({ "ok": false, "status": "unavailable",
                "error": "URL scanner is offline — add your VirusTotal API key in Security Center." });
        }
        Err(e) => return json!({ "ok": false, "status": "unavailable", "error": format!("Can't read the key: {e}") }),
    };
    if p.is_simulated() {
        return json!({ "ok": false, "status": "unavailable", "error": "No network calls in simulation" });
    }
    if !take_token() {
        return json!({ "ok": false, "status": "rate_limited", "error": "VirusTotal free-tier limit (4/min) reached — try again shortly" });
    }
    let a = agent();
    let id = match a.post(format!("{API}/urls")).header("x-apikey", &key).send_form([("url", url)]) {
        Ok(mut r) => match r.status().as_u16() {
            200 => read_json(&mut r).and_then(|j| j["data"]["id"].as_str().map(str::to_string)),
            401 => return json!({ "ok": false, "status": "error", "error": "VirusTotal rejected the key" }),
            429 => return json!({ "ok": false, "status": "rate_limited", "error": "VirusTotal returned HTTP 429 (quota exceeded)" }),
            s => return json!({ "ok": false, "status": "error", "error": format!("VirusTotal returned HTTP {s}") }),
        },
        Err(e) => return json!({ "ok": false, "status": "error", "error": format!("Network error: {e}") }),
    };
    let Some(id) = id.filter(|i| i.len() <= 256 && i.chars().all(|c| c.is_ascii_alphanumeric() || "-_=".contains(c))) else {
        return json!({ "ok": false, "status": "error", "error": "Unexpected VirusTotal response" });
    };
    for _ in 0..3 {
        std::thread::sleep(Duration::from_secs(3));
        if !take_token() {
            break;
        }
        let Ok(mut r) = a.get(format!("{API}/analyses/{id}")).header("x-apikey", &key).call() else { continue };
        let Some(j) = read_json(&mut r) else { continue };
        let attr = &j["data"]["attributes"];
        if attr["status"].as_str() == Some("completed") {
            let (malicious, suspicious, harmless, undetected) = stats(&attr["stats"]);
            let verdict = if malicious > 0 {
                "MALICIOUS"
            } else if suspicious > 0 {
                "SUSPICIOUS"
            } else {
                "CLEAN"
            };
            return json!({ "ok": true, "status": "completed", "url": url, "verdict": verdict,
                "malicious": malicious, "suspicious": suspicious, "harmless": harmless, "undetected": undetected });
        }
    }
    json!({ "ok": true, "status": "queued", "url": url, "error": "Analysis queued at VirusTotal — re-scan in a moment for the verdict" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_urls_are_validated() {
        assert!(valid_key(&"a1".repeat(32)));
        assert!(!valid_key("short"));
        assert!(!valid_key(&format!("{} ", "a".repeat(64))));
        assert!(!valid_key(&"a;".repeat(32)));
        assert!(valid_url("https://example.com/x?y=1"));
        assert!(!valid_url("ftp://example.com"));
        assert!(!valid_url("https://exa mple.com"));
        assert!(!valid_url("https://"));
    }

    #[test]
    fn stats_parse_and_simulation_stays_offline() {
        let body = json!({ "data": { "attributes": { "last_analysis_stats": { "malicious": 3, "suspicious": 1, "harmless": 50, "undetected": 10 } } } });
        assert!(matches!(found(&body), VtResult::Found { malicious: 3, suspicious: 1, total: 64 }));
        let dir = tempfile::tempdir().unwrap();
        let p = Platform::simulated(dir.path().to_path_buf());
        assert!(!key_status(&p)["has_key"].as_bool().unwrap());
        assert!(set_key(&p, &"b".repeat(64)).ok);
        assert!(key_status(&p)["has_key"].as_bool().unwrap());
        assert!(matches!(lookup(&p, &"c".repeat(64)), VtResult::Unavailable));
        assert_eq!(scan_url(&p, "https://example.com")["status"], "unavailable");
        assert!(clear_key(&p).ok);
        assert!(!set_key(&p, "nope").ok);
    }
}
