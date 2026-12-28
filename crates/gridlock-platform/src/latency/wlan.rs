//! Reading the Wi-Fi state `netsh wlan show interfaces` prints.
use super::*;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct WlanIface {
    pub name: String,
    pub description: String,
    pub state: String,
    pub connected: bool,
    pub radio_type: Option<String>,
    /// "2.4 GHz" / "5 GHz" / "6 GHz" — from the Band line (Windows 11) or, on
    /// builds without it (no 6 GHz support), derived from the channel.
    pub band: Option<String>,
    pub channel: Option<u32>,
    pub signal_pct: Option<u32>,
    pub rx_mbps: Option<f64>,
    pub tx_mbps: Option<f64>,
}

pub(super) fn clip(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(128).collect()
}

/// Normalised band label. A Band line wins; without one (Windows 10 — no 6 GHz)
/// channels 1–14 are 2.4 GHz and 32–177 are 5 GHz.
pub fn band_label(band: Option<&str>, channel: Option<u32>) -> Option<String> {
    if let Some(b) = band {
        let b = b.trim();
        if b.contains("2.4") {
            return Some("2.4 GHz".into());
        }
        if b.starts_with('5') {
            return Some("5 GHz".into());
        }
        if b.starts_with('6') {
            return Some("6 GHz".into());
        }
        if !b.is_empty() {
            return Some(clip(b));
        }
    }
    match channel? {
        1..=14 => Some("2.4 GHz".into()),
        32..=177 => Some("5 GHz".into()),
        _ => None,
    }
}

/// Parse `netsh wlan show interfaces` (English labels). Each interface block
/// starts at its `Name` line; the key is everything before the FIRST colon (keys
/// never contain one, values like the MAC address do). Unknown or localised
/// labels are ignored, so a non-English Windows yields "unknown", never garbage.
pub fn parse_netsh_wlan(text: &str) -> Vec<WlanIface> {
    let mut out: Vec<WlanIface> = Vec::new();
    let mut band_raw: Vec<Option<String>> = Vec::new();
    for line in text.lines() {
        let Some(idx) = line.find(':') else { continue };
        let key = line[..idx].trim().to_ascii_lowercase();
        let val = line[idx + 1..].trim();
        if key == "name" {
            if out.len() >= 16 {
                break;
            }
            out.push(WlanIface { name: clip(val), ..Default::default() });
            band_raw.push(None);
            continue;
        }
        let (Some(cur), Some(br)) = (out.last_mut(), band_raw.last_mut()) else { continue };
        let num = |v: &str| v.split_whitespace().next().and_then(|n| n.replace(',', ".").parse::<f64>().ok());
        match key.as_str() {
            "description" => cur.description = clip(val),
            "state" => {
                cur.state = clip(val);
                cur.connected = val.eq_ignore_ascii_case("connected");
            }
            "radio type" => cur.radio_type = Some(clip(val)).filter(|s| !s.is_empty()),
            "band" => *br = Some(clip(val)),
            "channel" => cur.channel = val.parse::<u32>().ok(),
            "signal" => cur.signal_pct = val.trim_end_matches('%').trim().parse::<u32>().ok().filter(|s| *s <= 100),
            "receive rate (mbps)" => cur.rx_mbps = num(val),
            "transmit rate (mbps)" => cur.tx_mbps = num(val),
            _ => {}
        }
    }
    for (i, w) in out.iter_mut().enumerate() {
        w.band = band_label(band_raw[i].as_deref(), w.channel);
    }
    out
}
