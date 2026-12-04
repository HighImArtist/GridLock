//! VPN locations (legacy `VpnManager.tsx`): the user-visible part of each
//! imported tunnel — the endpoint host (for the ping ranking), a country and
//! a label — kept in the user's data folder. No keys and no config text: the
//! configs themselves stay readable by administrators only.

use crate::Platform;
use serde_json::{Map, Value, json};
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::path::PathBuf;

/// Countries offered at import (legacy `ui/countries.ts`).
pub const COUNTRIES: &[(&str, &str)] = &[
    ("AL", "Albania"),
    ("AU", "Australia"),
    ("AT", "Austria"),
    ("BE", "Belgium"),
    ("BR", "Brazil"),
    ("BG", "Bulgaria"),
    ("CA", "Canada"),
    ("CL", "Chile"),
    ("CO", "Colombia"),
    ("HR", "Croatia"),
    ("CY", "Cyprus"),
    ("CZ", "Czechia"),
    ("DK", "Denmark"),
    ("EE", "Estonia"),
    ("FI", "Finland"),
    ("FR", "France"),
    ("DE", "Germany"),
    ("GR", "Greece"),
    ("HK", "Hong Kong"),
    ("HU", "Hungary"),
    ("IS", "Iceland"),
    ("IN", "India"),
    ("ID", "Indonesia"),
    ("IE", "Ireland"),
    ("IL", "Israel"),
    ("IT", "Italy"),
    ("JP", "Japan"),
    ("LV", "Latvia"),
    ("LT", "Lithuania"),
    ("LU", "Luxembourg"),
    ("MY", "Malaysia"),
    ("MX", "Mexico"),
    ("MD", "Moldova"),
    ("NL", "Netherlands"),
    ("NZ", "New Zealand"),
    ("NO", "Norway"),
    ("PL", "Poland"),
    ("PT", "Portugal"),
    ("RO", "Romania"),
    ("RS", "Serbia"),
    ("SG", "Singapore"),
    ("SK", "Slovakia"),
    ("SI", "Slovenia"),
    ("ZA", "South Africa"),
    ("KR", "South Korea"),
    ("ES", "Spain"),
    ("SE", "Sweden"),
    ("CH", "Switzerland"),
    ("TW", "Taiwan"),
    ("TH", "Thailand"),
    ("TR", "Türkiye"),
    ("UA", "Ukraine"),
    ("AE", "United Arab Emirates"),
    ("GB", "United Kingdom"),
    ("US", "United States"),
];

pub fn country_name(code: &str) -> Option<&'static str> {
    COUNTRIES.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(_, n)| *n)
}

/// A country from a free label (legacy `deriveCountryCode`): a country name
/// inside it, or a standalone two-letter code.
pub fn derive_country(label: &str) -> Option<&'static str> {
    let lower = label.to_lowercase();
    if let Some((c, _)) = COUNTRIES.iter().find(|(_, n)| lower.contains(&n.to_lowercase())) {
        return Some(c);
    }
    label
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .find(|t| t.len() == 2)
        .and_then(|t| COUNTRIES.iter().find(|(c, _)| c.eq_ignore_ascii_case(t)).map(|(c, _)| *c))
}

fn path(p: &Platform) -> Option<PathBuf> {
    if p.is_simulated() { Some(p.root().join("vpn-locations.json")) } else { crate::user_data_dir().map(|d| d.join("vpn-locations.json")) }
}

fn read_all(p: &Platform) -> Map<String, Value> {
    path(p)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_all(p: &Platform, m: &Map<String, Value>) -> Result<(), String> {
    let f = path(p).ok_or("no user data folder")?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Value::Object(m.clone())).unwrap_or_default()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &f).map_err(|e| e.to_string())
}

/// Every imported tunnel with what's known about it: `{name, host, country,
/// label}`. Tunnels imported before this existed (or by hand) have no host.
pub fn list(p: &Platform, names: &[String]) -> Vec<Value> {
    let m = read_all(p);
    names
        .iter()
        .map(|n| {
            let e = m.get(n).cloned().unwrap_or(Value::Null);
            let label = e["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(n).to_string();
            let country = e["country"]
                .as_str()
                .and_then(country_name)
                .map(|_| e["country"].clone())
                .or_else(|| derive_country(&label).map(|c| json!(c)))
                .unwrap_or(Value::Null);
            json!({ "name": n, "host": e["host"], "label": label, "country": country, "blocks": e["blocks"] })
        })
        .collect()
}

/// Remember the endpoint host, country and label of a config just imported.
/// `text` is only parsed here, never stored.
pub fn remember(p: &Platform, name: &str, text: &str, country: &str, label: &str) -> Result<(), String> {
    let parsed = gridlock_core::vpn::validate_config(text)?;
    let host = parsed.endpoints.first().map(|e| match e {
        gridlock_core::vpn::Endpoint::Addr(a) => a.ip().to_string(),
        gridlock_core::vpn::Endpoint::Host { host, .. } => host.clone(),
    });
    let label: String = label.chars().filter(|c| !c.is_control()).take(60).collect();
    let mut m = read_all(p);
    m.insert(
        name.into(),
        json!({ "host": host, "country": country_name(country).map(|_| country.to_ascii_uppercase()), "label": label.trim(),
            "blocks": gridlock_core::vpn::blocks_untunneled(text) }),
    );
    write_all(p, &m)
}

/// Windows: whether WireGuard blocks untunneled traffic for this tunnel, as
/// recorded at import or when GridLock last changed it (None = not known).
pub fn blocks(p: &Platform, name: &str) -> Option<bool> {
    read_all(p).get(name).and_then(|e| e["blocks"].as_bool())
}

pub fn set_blocks(p: &Platform, name: &str, on: bool) {
    let mut m = read_all(p);
    if let Some(e) = m.get_mut(name).and_then(Value::as_object_mut) {
        e.insert("blocks".into(), json!(on));
    } else {
        m.insert(name.into(), json!({ "blocks": on }));
    }
    let _ = write_all(p, &m);
}

pub fn forget(p: &Platform, name: &str) {
    let mut m = read_all(p);
    if m.remove(name).is_some() {
        let _ = write_all(p, &m);
    }
}

/// One ICMP echo to each location's endpoint (legacy `vpn_ping`), in
/// parallel: `{name: ms}`, -1 when it didn't answer or has no host.
pub fn ping_all(p: &Platform, names: &[String]) -> Value {
    let locs = list(p, names);
    if p.is_simulated() {
        let m: Map<String, Value> =
            locs.iter().enumerate().map(|(i, l)| (l["name"].as_str().unwrap_or("").to_string(), json!(12 + 9 * i as i64))).collect();
        return json!({ "ok": true, "pings": m });
    }
    let handles: Vec<_> = locs
        .iter()
        .map(|l| {
            let name = l["name"].as_str().unwrap_or("").to_string();
            let host = l["host"].as_str().map(str::to_string);
            std::thread::spawn(move || {
                let ms = host.and_then(|h| resolve_v4(&h)).and_then(crate::latency::ping_once);
                (name, ms.map_or(json!(-1), |m| json!(m.round() as i64)))
            })
        })
        .collect();
    let m: Map<String, Value> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    json!({ "ok": true, "pings": m })
}

fn resolve_v4(host: &str) -> Option<Ipv4Addr> {
    if let Ok(IpAddr::V4(ip)) = host.parse::<IpAddr>() {
        return Some(ip);
    }
    if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return None;
    }
    (host, 0u16).to_socket_addrs().ok()?.find_map(|a| match a.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    })
}

/// Windows: what a disconnected tunnel means for WireGuard's kill switch.
pub const WIN_UNPROTECTED: &str =
    "Traffic now goes out without the VPN: WireGuard's block of untunneled traffic only works while its tunnel runs.";

/// Windows: the answer to a completed location change, honest about the
/// moment between the two tunnels (WireGuard's block exists only while a
/// tunnel service runs, and the old one stops before the new one starts).
pub fn win_switch_message(from: &str, to: &str, from_blocks: bool, to_blocks: bool) -> String {
    let mut m = format!("Moved the tunnel from {from} to {to}.");
    if from_blocks {
        m.push_str(" Traffic was not blocked for the moment between the two tunnels.");
    }
    if !to_blocks {
        m.push_str(&format!(" {to} does not block untunneled traffic: if it drops, traffic goes out unprotected."));
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";

    #[test]
    fn remembers_host_country_and_label_without_keys() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let conf = format!(
            "[Interface]\nPrivateKey = {KEY}\nAddress = 10.0.0.2/32\n\n[Peer]\nPublicKey = {KEY}\nEndpoint = nl-ams.example.net:51820\nAllowedIPs = 0.0.0.0/0\n"
        );
        remember(&p, "ams", &conf, "nl", "Amsterdam").unwrap();
        let raw = std::fs::read_to_string(t.path().join("vpn-locations.json")).unwrap();
        assert!(!raw.contains(KEY));
        let l = list(&p, &["ams".into(), "old".into()]);
        assert_eq!(l[0]["host"], "nl-ams.example.net");
        assert_eq!(l[0]["country"], "NL");
        assert_eq!(l[0]["label"], "Amsterdam");
        assert_eq!(l[1]["host"], Value::Null);
        assert_eq!(derive_country("mullvad Germany 3"), Some("DE"));
        assert_eq!(derive_country("se-sto wg"), Some("SE"));
        assert_eq!(ping_all(&p, &["ams".into()])["pings"]["ams"], 12);
        forget(&p, "ams");
        assert_eq!(list(&p, &["ams".into()])[0]["host"], Value::Null);
    }

    /// Finding 4: a Windows location change never claims the switch stayed closed.
    #[test]
    fn windows_switch_message_admits_the_gap() {
        let m = win_switch_message("nl", "de", true, true);
        assert!(m.contains("not blocked for the moment"), "{m}");
        let m = win_switch_message("nl", "de", true, false);
        assert!(m.contains("de does not block"), "{m}");
        assert_eq!(win_switch_message("nl", "de", false, true), "Moved the tunnel from nl to de.");
        assert!(WIN_UNPROTECTED.contains("only works while its tunnel runs"));
    }
}
