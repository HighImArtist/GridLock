// ════════════════════════════════════════════════════════════
// Network & Latency — a bufferbloat test plus evidence-based suggestions
// ════════════════════════════════════════════════════════════
// The test works the way Waveform's bufferbloat test does: latency is measured at
// idle, then while the line is loaded in each direction, and the grade is the
// latency ADDED under load (A+ <5 ms … F ≥400 ms), on the worse direction. The
// Waveform-comparable grade uses the median; a 90th-percentile grade, per-phase
// max and a spike count sit beside it, because a good median can hide spikes.
//
//   • Load: Cloudflare's public speed-test endpoints (speed.cloudflare.com
//     `__down` / `__up`), 6 parallel download streams / 4 parallel upload
//     streams. Nothing is posted to Cloudflare's results endpoint.
//   • Internet probe: TCP connect time to the pinned Cloudflare edge IP, launched
//     on a fixed 100 ms schedule (up to MAX_IN_FLIGHT at once, so a slow probe
//     never lowers the sampling rate; a slot that can't launch is counted as
//     skipped). This is the time to the Cloudflare edge, NOT to a game server,
//     and it's measured in user space, so a busy PC under load can add delay of
//     its own (hence the CPU warning). No answer within 1 s = lost; an immediate
//     failure (refused / unreachable) = error, reported separately and kept out
//     of the latency figures and the loss rate.
//   • Gateway probe: ICMP echo to the next hop of the route to the TEST address
//     (IcmpSendEcho, no admin), same schedule. Routers answer ping at low
//     priority, so its timing is an indication of where the queue is, not proof.
//   • Throughput: the OS interface counters (GetIfEntry2) of the adapter that
//     routes to the test address, so it includes other traffic on that adapter;
//     GridLock's own byte count is only a fallback.
//   • A direction is graded only when its load was really established (enough
//     data, a long enough window, enough answered probes). The overall grade
//     needs BOTH directions; otherwise the result is "incomplete" with reasons.
//
// Safety: one test at a time (RUNNING), cancellable (CANCEL), hard 40 s cap,
// per-direction byte caps, honest User-Agent. Detection and the few Apply
// switches (Delivery Optimization caps, Wi-Fi adapter power saving, a QoS
// outbound throttle on running bulk uploaders) are all reversible and captured in
// the restore manifest before anything is changed.

use serde::Serialize;
use serde_json::{json, Value};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const HOST: &str = "speed.cloudflare.com";
const UA: &str = concat!("GridLock/", env!("CARGO_PKG_VERSION"), " (bufferbloat test)");

const PROBE_EVERY: Duration = Duration::from_millis(100);
const PROBE_TIMEOUT: Duration = Duration::from_millis(1000);
/// Probes allowed in flight at once per target (slots beyond this are skipped).
const MAX_IN_FLIGHT: usize = 12;

const IDLE: Duration = Duration::from_millis(5000);
const LOAD: Duration = Duration::from_millis(12000);
/// Leading part of each load phase excluded from the stats (TCP ramp-up).
const RAMP: Duration = Duration::from_millis(2000);
const COOLDOWN: Duration = Duration::from_millis(2000);
const HARD_CAP: Duration = Duration::from_secs(40);

const DOWN_STREAMS: usize = 6;
const UP_STREAMS: usize = 4;
const DOWN_REQ_BYTES: u64 = 25_000_000;
const UP_BODY_BYTES: usize = 10_000_000;
const DOWN_BYTES_CAP: u64 = 1_500_000_000;
const UP_BYTES_CAP: u64 = 750_000_000;

// A direction counts only when its load was really established.
/// Minimum measured (post-ramp) window.
pub const MIN_MEASURE_MS: u64 = 6_000;
/// Minimum data moved in the measured window.
pub const MIN_LOAD_BYTES: u64 = 2_000_000;
/// Minimum throughput in the measured window.
pub const MIN_LOAD_MBPS: f64 = 1.0;
/// Minimum answered latency probes in the measured window.
pub const MIN_ANSWERED: usize = 30;
/// Minimum answered probes at idle (the baseline everything is compared with).
pub const MIN_IDLE_ANSWERED: usize = 20;
/// A sample this far above the idle median counts as a spike.
pub const SPIKE_MS: f64 = 50.0;
/// p99 is only meaningful with this many samples.
const P99_MIN_SAMPLES: usize = 200;

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

// ── Pure statistics ──────────────────────────────────────────

/// Linear-interpolated percentile of an ascending-sorted slice (p in 0..=1).
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let p = p.clamp(0.0, 1.0);
    let pos = p * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * frac)
}

/// One latency probe's outcome, in launch order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Probe {
    /// Answered; round-trip in ms.
    Ok(f64),
    /// No answer within the timeout ("lost"); the real time waited, in ms.
    Timeout(f64),
    /// Failed straight away (refused, unreachable, no route…). Not latency, not loss.
    Error,
    /// The slot wasn't launched: too many probes already in flight.
    Skipped,
}

impl Probe {
    fn answered(&self) -> Option<f64> {
        match self {
            Probe::Ok(v) => Some(*v),
            _ => None,
        }
    }
}

/// Classify a failed probe: a timeout (or a failure that took about as long as
/// the timeout) is "lost" at its real elapsed time, never less than the
/// timeout; anything quicker is an immediate error.
pub fn classify_failure(timed_out: bool, elapsed: Duration, timeout: Duration) -> Probe {
    if timed_out || elapsed >= timeout.mul_f64(0.9) {
        Probe::Timeout(elapsed.max(timeout).as_secs_f64() * 1000.0)
    } else {
        Probe::Error
    }
}

/// Cloudflare's jitter: mean absolute difference between consecutive samples —
/// only over pairs where BOTH probes answered (a lost, failed or skipped probe
/// is a gap, never bridged).
pub fn jitter(seq: &[Option<f64>]) -> Option<f64> {
    let diffs: Vec<f64> = seq
        .windows(2)
        .filter_map(|w| match (w[0], w[1]) {
            (Some(a), Some(b)) => Some((b - a).abs()),
            _ => None,
        })
        .collect();
    (!diffs.is_empty()).then(|| diffs.iter().sum::<f64>() / diffs.len() as f64)
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct PhaseStats {
    /// Probes that count for latency: answered + lost (timeouts).
    pub samples: usize,
    pub answered: usize,
    /// Timed out (no answer within 1 s).
    pub lost: usize,
    /// Failed immediately (refused / unreachable). Excluded from latency and loss.
    pub errors: usize,
    /// Schedule slots not launched because too many probes were in flight.
    pub skipped: usize,
    /// lost / (answered + lost).
    pub loss_pct: f64,
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    /// Only with ≥200 samples (fewer can't say anything about the 99th).
    pub p99: Option<f64>,
    pub max: Option<f64>,
    pub min: Option<f64>,
    pub mean: Option<f64>,
    pub jitter: Option<f64>,
    /// Samples above the spike threshold (idle median + 50 ms); lost probes count.
    pub spikes: usize,
}

/// Stats over one phase's probes, in launch order. Percentiles and max include
/// lost probes at the time they really waited (≥ the timeout); min/mean/jitter
/// describe the probes that answered. Errors and skipped slots are only counted.
pub fn phase_stats(seq: &[Probe]) -> PhaseStats {
    let ok: Vec<f64> = seq.iter().filter_map(|p| p.answered()).collect();
    let mut lat: Vec<f64> = seq
        .iter()
        .filter_map(|p| match p {
            Probe::Ok(v) | Probe::Timeout(v) => Some(*v),
            _ => None,
        })
        .collect();
    lat.sort_by(|a, b| a.total_cmp(b));
    let lost = seq.iter().filter(|p| matches!(p, Probe::Timeout(_))).count();
    let errors = seq.iter().filter(|p| matches!(p, Probe::Error)).count();
    let skipped = seq.iter().filter(|p| matches!(p, Probe::Skipped)).count();
    let has_ok = !ok.is_empty();
    let samples = lat.len();
    let seq_opt: Vec<Option<f64>> = seq.iter().map(|p| p.answered()).collect();
    PhaseStats {
        samples,
        answered: ok.len(),
        lost,
        errors,
        skipped,
        loss_pct: if samples == 0 { 0.0 } else { lost as f64 * 100.0 / samples as f64 },
        p50: if has_ok { percentile(&lat, 0.5) } else { None },
        p90: if has_ok { percentile(&lat, 0.9) } else { None },
        p99: if has_ok && samples >= P99_MIN_SAMPLES { percentile(&lat, 0.99) } else { None },
        max: if has_ok { lat.last().copied() } else { None },
        min: ok.iter().copied().reduce(f64::min),
        mean: if has_ok { Some(ok.iter().sum::<f64>() / ok.len() as f64) } else { None },
        jitter: jitter(&seq_opt),
        spikes: 0,
    }
}

/// Probes above `threshold` ms; a lost probe always counts.
pub fn count_spikes(seq: &[Probe], threshold: f64) -> usize {
    seq.iter()
        .filter(|p| match p {
            Probe::Ok(v) => *v > threshold,
            Probe::Timeout(_) => true,
            _ => false,
        })
        .count()
}

/// Isolated spikes: runs of 1–3 consecutive elevated probes (above `threshold`,
/// or lost) with a normal answered probe on BOTH sides. That on/off pattern —
/// not a sustained rise — is what a Wi-Fi background scan looks like.
pub fn isolated_spike_runs(seq: &[Probe], threshold: f64) -> usize {
    #[derive(PartialEq, Clone, Copy)]
    enum C {
        Normal,
        High,
        Other,
    }
    let cls: Vec<C> = seq
        .iter()
        .map(|p| match p {
            Probe::Ok(v) if *v > threshold => C::High,
            Probe::Ok(_) => C::Normal,
            Probe::Timeout(_) => C::High,
            _ => C::Other,
        })
        .collect();
    let mut runs = 0;
    let mut i = 0;
    while i < cls.len() {
        if cls[i] != C::High {
            i += 1;
            continue;
        }
        let start = i;
        while i < cls.len() && cls[i] == C::High {
            i += 1;
        }
        let len = i - start;
        let before = start.checked_sub(1).map(|j| cls[j]);
        let after = cls.get(i).copied();
        if len <= 3 && before == Some(C::Normal) && after == Some(C::Normal) {
            runs += 1;
        }
    }
    runs
}

/// Waveform's bufferbloat grade for an added-latency figure (ms).
pub fn grade_for(added_ms: f64) -> &'static str {
    match added_ms {
        a if a < 5.0 => "A+",
        a if a < 30.0 => "A",
        a if a < 60.0 => "B",
        a if a < 200.0 => "C",
        a if a < 400.0 => "D",
        _ => "F",
    }
}

const GRADE_ORDER: [&str; 6] = ["A+", "A", "B", "C", "D", "F"];

/// Overall grade on the WORSE direction, capped at C when more than 2% of probes
/// were lost under load (a line that drops probes isn't an A, whatever the
/// median says). Returns (grade, capped_by_loss). BOTH directions are required:
/// with one missing (not measured, or its load wasn't established) there is no
/// grade — the result is incomplete, not "A+ on half a test".
pub fn overall_grade(down_added: Option<f64>, up_added: Option<f64>, loaded_loss_pct: f64) -> Option<(&'static str, bool)> {
    let (Some(d), Some(u)) = (down_added, up_added) else { return None };
    let g = grade_for(d.max(u));
    if loaded_loss_pct > 2.0 {
        let gi = GRADE_ORDER.iter().position(|x| *x == g).unwrap_or(0);
        let ci = GRADE_ORDER.iter().position(|x| *x == "C").unwrap_or(3);
        if gi < ci {
            return Some(("C", true));
        }
    }
    Some((g, false))
}

/// Why a load direction can't be graded (empty = valid). `ran` = the phase
/// started; `stop` = how it ended ("done", "capped", "deadline"); `bytes`/`mbps`
/// cover the measured window; `answered` = internet probes answered in it.
pub fn direction_reasons(dir: &str, ran: bool, stop: &str, measured_ms: u64, bytes: u64, mbps: Option<f64>, answered: usize) -> Vec<String> {
    if !ran {
        return vec![format!("The {dir} phase didn't run: the test reached its 40-second limit first.")];
    }
    let mut v = Vec::new();
    if measured_ms < MIN_MEASURE_MS {
        let why = match stop {
            "capped" => ": it was cut short by GridLock's data cap",
            "deadline" => ": it was cut short by the 40-second test limit",
            _ => "",
        };
        v.push(format!(
            "Only {:.1} s of {dir} load was measured (needs at least {} s){why}.",
            measured_ms as f64 / 1000.0,
            MIN_MEASURE_MS / 1000
        ));
    }
    if bytes < MIN_LOAD_BYTES {
        v.push(format!(
            "Only {:.1} MB moved during the {dir} measurement (needs at least {} MB), so the line wasn't loaded.",
            bytes as f64 / 1e6,
            MIN_LOAD_BYTES / 1_000_000
        ));
    }
    match mbps {
        Some(m) if m >= MIN_LOAD_MBPS => {}
        Some(m) => v.push(format!("{dir} throughput was only {m:.2} Mbps (needs at least {MIN_LOAD_MBPS:.0} Mbps).")),
        None => v.push(format!("No {dir} throughput could be measured.")),
    }
    if answered < MIN_ANSWERED {
        v.push(format!("Only {answered} latency probes answered during the {dir} load (needs at least {MIN_ANSWERED})."));
    }
    // Sentence-case the first letter of messages that start with the direction.
    v.into_iter()
        .map(|s| {
            let mut c = s.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => s,
            }
        })
        .collect()
}

/// Second half of the measured window more than 15% faster than the first: the
/// connection was still ramping, so the line may not have been fully loaded.
pub fn still_climbing(first_mbps: f64, second_mbps: f64) -> bool {
    first_mbps > 0.0 && second_mbps > first_mbps * 1.15
}

/// Where the added delay builds up, for ONE direction, from that direction's
/// internet-probe and gateway-probe added latency. Deliberately conservative —
/// router ping is answered at low priority, so it's an indication:
///   • "none": internet added < 30 ms (grade A or better);
///   • "both": gateway added ≥30 ms AND the internet adds ≥30 ms more on top;
///   • "lan": gateway added ≥30 ms and is most (≥60%) of the internet figure;
///   • "router": the gateway barely moved (< 30% of the internet figure and
///     < 30 ms) — the queue is past it (router/modem/ISP);
///   • "unknown": no figure, no gateway data, or no clear share.
pub fn locate_bottleneck(inet_added: Option<f64>, gw_added: Option<f64>) -> &'static str {
    let Some(a) = inet_added else { return "unknown" };
    if a < 30.0 {
        return "none";
    }
    let Some(g) = gw_added else { return "unknown" };
    if g >= 30.0 && a - g >= 30.0 {
        "both"
    } else if g >= 30.0 && g >= a * 0.6 {
        "lan"
    } else if g < 30.0 && g < a * 0.3 {
        "router"
    } else {
        "unknown"
    }
}

/// Bottleneck per direction (each with ITS OWN gateway figure), reporting the
/// verdict of the direction with more added latency. Returns (verdict,
/// direction it came from).
pub fn worse_direction_bottleneck(
    down: (Option<f64>, Option<f64>),
    up: (Option<f64>, Option<f64>),
) -> (&'static str, Option<&'static str>) {
    let pick_up = match (down.0, up.0) {
        (Some(d), Some(u)) => u > d,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => return ("unknown", None),
    };
    if pick_up {
        (locate_bottleneck(up.0, up.1), Some("upload"))
    } else {
        (locate_bottleneck(down.0, down.1), Some("download"))
    }
}

/// `colo=` from Cloudflare's /cdn-cgi/trace (the edge PoP the test ran against).
pub fn parse_trace_colo(body: &str) -> Option<String> {
    body.lines()
        .find_map(|l| l.trim().strip_prefix("colo="))
        .map(|v| v.trim().chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>())
        .filter(|v| !v.is_empty())
}

// IF_TYPE_* values (ipifcons.h).
const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_PPP: u32 = 23;
const IF_TYPE_PROP_VIRTUAL: u32 = 53;
const IF_TYPE_WIFI: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;

/// The adapter carrying the route looks like a VPN / overlay tunnel: a tunnel,
/// PPP or virtual interface type, or a description/alias naming a VPN client.
pub fn is_vpn_like(if_type: u32, desc: &str, alias: &str) -> bool {
    if matches!(if_type, IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL) {
        return true;
    }
    let text = format!("{desc} {alias}").to_ascii_lowercase();
    const PHRASES: &[&str] = &[
        "wireguard", "tailscale", "zerotier", "openvpn", "wintun", "nordlynx", "mullvad", "protonvpn",
        "expressvpn", "anyconnect", "globalprotect", "pangp", "fortinet", "forticlient", "juniper", "hamachi",
        "radmin", "softether", "cloudflare warp", "surfshark", "pulse secure", "sonicwall", "netextender",
    ];
    if PHRASES.iter().any(|p| text.contains(p)) {
        return true;
    }
    // Short names only as whole words ("TAP-Windows Adapter V9", "tun0", "VPN").
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| matches!(w, "vpn" | "tap" | "tun" | "tun0" | "tun1" | "warp" | "ipsec" | "l2tp" | "pptp" | "sstp"))
}

/// "wifi" / "ethernet" / "tunnel" / "other" from an IF_TYPE.
pub fn medium_for(if_type: u32) -> &'static str {
    match if_type {
        IF_TYPE_WIFI => "wifi",
        IF_TYPE_ETHERNET => "ethernet",
        IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL => "tunnel",
        _ => "other",
    }
}

// ── netsh wlan parser ────────────────────────────────────────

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

fn clip(s: &str) -> String {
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

// ── Route, gateway and interface counters ────────────────────

/// Best IPv4 route to `dest`: (interface index, next hop). The next hop is None
/// when the destination is on-link (no gateway in between).
fn route_v4(dest: Ipv4Addr) -> Option<(u32, Option<Ipv4Addr>)> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    let d = u32::from_ne_bytes(dest.octets());
    let mut row = MIB_IPFORWARDROW::default();
    let rc = unsafe { GetBestRoute(d, None, &mut row) };
    if rc != 0 {
        return None;
    }
    let hop = Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes());
    let hop = (row.dwForwardNextHop != 0 && hop != dest).then_some(hop);
    Some((row.dwForwardIfIndex, hop))
}

/// IPv4 default gateway (next hop of the best route to 1.1.1.1), for the
/// Connection card. The test itself uses the route to ITS address.
fn default_gateway() -> Option<Ipv4Addr> {
    route_v4(Ipv4Addr::new(1, 1, 1, 1)).and_then(|(_, hop)| hop)
}

fn if_row(index: u32) -> Option<windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2> {
    use windows::Win32::NetworkManagement::IpHelper::{GetIfEntry2, MIB_IF_ROW2};
    let mut row = MIB_IF_ROW2 { InterfaceIndex: index, ..Default::default() };
    (unsafe { GetIfEntry2(&mut row) }.0 == 0).then_some(row)
}

/// (InOctets, OutOctets) of interface `index` — all traffic on that adapter.
fn if_octets(index: u32) -> Option<(u64, u64)> {
    if_row(index).map(|r| (r.InOctets, r.OutOctets))
}

fn wstr(buf: &[u16]) -> String {
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    clip(&String::from_utf16_lossy(&buf[..n]))
}

/// The network path the test ran over — stored with history so runs over a
/// different adapter, band, VPN or Cloudflare edge aren't compared blindly.
#[derive(Serialize, Clone, Debug, Default)]
pub struct PathInfo {
    pub if_index: Option<u32>,
    pub adapter: Option<String>,
    pub adapter_desc: Option<String>,
    /// "wifi" / "ethernet" / "tunnel" / "other"; None = unknown.
    pub medium: Option<&'static str>,
    pub band: Option<String>,
    /// A VPN / tunnel adapter carried the route to the test server.
    pub vpn: bool,
}

fn path_info(if_index: u32) -> PathInfo {
    let Some(row) = if_row(if_index) else {
        return PathInfo { if_index: Some(if_index), ..Default::default() };
    };
    let alias = wstr(&row.Alias);
    let desc = wstr(&row.Description);
    let medium = medium_for(row.Type);
    let band = if medium == "wifi" {
        netsh_wlan().map(|t| parse_netsh_wlan(&t)).and_then(|v| {
            let connected: Vec<WlanIface> = v.into_iter().filter(|w| w.connected).collect();
            connected
                .iter()
                .find(|w| w.description == desc || w.name == alias)
                .or(connected.first())
                .and_then(|w| w.band.clone())
        })
    } else {
        None
    };
    PathInfo {
        if_index: Some(if_index),
        vpn: is_vpn_like(row.Type, &desc, &alias),
        adapter: Some(alias).filter(|s| !s.is_empty()),
        adapter_desc: Some(desc).filter(|s| !s.is_empty()),
        medium: Some(medium),
        band,
    }
}

// ── Probes ───────────────────────────────────────────────────

/// (start t_ms since the test's t0, outcome). Pushed on completion, so the Vec
/// is not in order — `window` sorts by start time.
type Samples = Arc<Mutex<Vec<(u64, Probe)>>>;

fn push(s: &Samples, t_ms: u64, p: Probe) {
    if let Ok(mut v) = s.lock() {
        v.push((t_ms, p));
    }
}

type ProbeFn = Arc<dyn Fn() -> Probe + Send + Sync>;

/// Launch `probe` on a fixed 100 ms schedule, each in its own thread, with at
/// most MAX_IN_FLIGHT outstanding. A probe's timestamp is its START, so it
/// belongs to the phase it was sent in. Slots that can't launch (too many in
/// flight, or the scheduler itself fell behind) are recorded as skipped.
fn spawn_scheduler(t0: Instant, stop: Arc<AtomicBool>, out: Samples, probe: ProbeFn) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let mut workers: Vec<JoinHandle<()>> = Vec::new();
        let start = Instant::now();
        let mut k: u32 = 0;
        while !stop.load(Ordering::Relaxed) {
            let slot = start + PROBE_EVERY * k;
            let now = Instant::now();
            if slot > now {
                std::thread::sleep(slot - now);
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let t_ms = t0.elapsed().as_millis() as u64;
            if in_flight.load(Ordering::SeqCst) >= MAX_IN_FLIGHT {
                push(&out, t_ms, Probe::Skipped);
            } else {
                in_flight.fetch_add(1, Ordering::SeqCst);
                let (p, o, f) = (probe.clone(), out.clone(), in_flight.clone());
                workers.push(std::thread::spawn(move || {
                    let r = p();
                    push(&o, t_ms, r);
                    f.fetch_sub(1, Ordering::SeqCst);
                }));
            }
            workers.retain(|h| !h.is_finished());
            k += 1;
            // Fell more than a slot behind (starved scheduler): record the missed
            // slots as skipped and re-anchor instead of bursting to catch up.
            let due = start + PROBE_EVERY * k;
            let behind = Instant::now().saturating_duration_since(due);
            if behind >= PROBE_EVERY {
                let missed = (behind.as_millis() / PROBE_EVERY.as_millis()) as u32;
                let t_ms = t0.elapsed().as_millis() as u64;
                for _ in 0..missed {
                    push(&out, t_ms, Probe::Skipped);
                }
                k += missed;
            }
        }
        for h in workers {
            let _ = h.join();
        }
    })
}

fn tcp_probe(addr: SocketAddr) -> ProbeFn {
    Arc::new(move || {
        let start = Instant::now();
        match TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) {
            Ok(s) => {
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                drop(s);
                Probe::Ok(ms)
            }
            Err(e) => classify_failure(e.kind() == std::io::ErrorKind::TimedOut, start.elapsed(), PROBE_TIMEOUT),
        }
    })
}

fn icmp_probe(gw: Ipv4Addr) -> ProbeFn {
    use windows::Win32::NetworkManagement::IpHelper::{IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY};
    /// IP_REQ_TIMED_OUT (ipexport.h).
    const IP_REQ_TIMED_OUT: u32 = 11010;
    Arc::new(move || {
        let Ok(handle) = (unsafe { IcmpCreateFile() }) else { return Probe::Error };
        let dest = u32::from_ne_bytes(gw.octets());
        let payload = [0x47u8; 32];
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 64];
        let start = Instant::now();
        let n = unsafe {
            IcmpSendEcho(
                handle,
                dest,
                payload.as_ptr() as *const _,
                payload.len() as u16,
                None,
                reply.as_mut_ptr() as *mut _,
                reply.len() as u32,
                PROBE_TIMEOUT.as_millis() as u32,
            )
        };
        let elapsed = start.elapsed();
        let _ = unsafe { IcmpCloseHandle(handle) };
        if n == 0 {
            return classify_failure(false, elapsed, PROBE_TIMEOUT);
        }
        let r = unsafe { std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
        match r.Status {
            // Timed here rather than from RoundTripTime, which is whole ms only.
            0 => Probe::Ok(elapsed.as_secs_f64() * 1000.0),
            IP_REQ_TIMED_OUT => classify_failure(true, elapsed, PROBE_TIMEOUT),
            _ => Probe::Error,
        }
    })
}

// ── Load generators ──────────────────────────────────────────

fn agent(ip: IpAddr) -> ureq::Agent {
    // Pinned to the same edge IP the probe uses; SNI/Host stay the real name.
    ureq::AgentBuilder::new()
        .user_agent(UA)
        .timeout_connect(Duration::from_secs(4))
        .timeout_read(Duration::from_secs(3))
        .timeout_write(Duration::from_secs(3))
        .resolver(move |_: &str| Ok(vec![SocketAddr::new(ip, 443)]))
        .build()
}

/// State shared by one direction's load streams.
#[derive(Default)]
struct LoadShared {
    stop: AtomicBool,
    /// App-level bytes (download: received; upload: handed to the HTTP body —
    /// not proof of delivery, so only a fallback/diagnostic).
    bytes: AtomicU64,
    /// Every failed request or read: transport, TLS, reset, timeout, HTTP status.
    errors: AtomicU32,
    http_status: AtomicU16,
    last_error: Mutex<Option<String>>,
}

impl LoadShared {
    fn note(&self, what: String) {
        if self.stop.load(Ordering::Relaxed) {
            return; // our own abort at phase end, not a failure
        }
        self.errors.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut l) = self.last_error.lock() {
            *l = Some(clip(&what));
        }
    }
    fn note_ureq(&self, e: &ureq::Error) {
        match e {
            ureq::Error::Status(code, _) => {
                if !self.stop.load(Ordering::Relaxed) {
                    self.http_status.store(*code, Ordering::Relaxed);
                }
                self.note(format!("HTTP {code}"));
            }
            ureq::Error::Transport(t) => self.note(t.kind().to_string()),
        }
    }
}

struct Load {
    sh: Arc<LoadShared>,
    handles: Vec<JoinHandle<()>>,
}

impl Load {
    fn finish(self) -> Arc<LoadShared> {
        self.sh.stop.store(true, Ordering::Relaxed);
        for h in self.handles {
            let _ = h.join();
        }
        self.sh
    }
}

fn start_download(ip: IpAddr) -> Load {
    let sh = Arc::new(LoadShared::default());
    let url = format!("https://{HOST}/__down?bytes={DOWN_REQ_BYTES}");
    let handles = (0..DOWN_STREAMS)
        .map(|_| {
            let (sh, url) = (sh.clone(), url.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                let mut buf = vec![0u8; 256 * 1024];
                while !sh.stop.load(Ordering::Relaxed) && sh.bytes.load(Ordering::Relaxed) < DOWN_BYTES_CAP {
                    match a.get(&url).call() {
                        Ok(resp) => {
                            let mut r = resp.into_reader();
                            while !sh.stop.load(Ordering::Relaxed) {
                                match r.read(&mut buf) {
                                    Ok(0) => break,
                                    Ok(n) => {
                                        sh.bytes.fetch_add(n as u64, Ordering::Relaxed);
                                    }
                                    Err(e) => {
                                        sh.note(format!("read: {}", e.kind()));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            sh.note_ureq(&e);
                            std::thread::sleep(Duration::from_millis(300));
                        }
                    }
                }
            })
        })
        .collect();
    Load { sh, handles }
}

/// Request body for an upload stream: slices of one shared pre-filled buffer (no
/// per-request generation), aborting the request as soon as the phase stops.
struct UpBody {
    data: Arc<Vec<u8>>,
    pos: usize,
    sh: Arc<LoadShared>,
}

impl Read for UpBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.sh.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("phase stopped"));
        }
        let n = buf.len().min(self.data.len() - self.pos).min(64 * 1024);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        self.sh.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn start_upload(ip: IpAddr) -> Load {
    let sh = Arc::new(LoadShared::default());
    // Incompressible-looking filler, generated once (xorshift).
    let mut x: u32 = 0x9E37_79B9;
    let data: Arc<Vec<u8>> = Arc::new(
        (0..UP_BODY_BYTES)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect(),
    );
    let url = format!("https://{HOST}/__up");
    let handles = (0..UP_STREAMS)
        .map(|_| {
            let (sh, url, data) = (sh.clone(), url.clone(), data.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                while !sh.stop.load(Ordering::Relaxed) && sh.bytes.load(Ordering::Relaxed) < UP_BYTES_CAP {
                    let body = UpBody { data: data.clone(), pos: 0, sh: sh.clone() };
                    let res = a
                        .post(&url)
                        .set("Content-Type", "application/octet-stream")
                        .set("Content-Length", &UP_BODY_BYTES.to_string())
                        .send(body);
                    if let Err(e) = res {
                        sh.note_ureq(&e);
                        if !sh.stop.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(300));
                        }
                    }
                }
            })
        })
        .collect();
    Load { sh, handles }
}

// ── Coordinator ──────────────────────────────────────────────

#[derive(Serialize, Clone)]
struct Progress {
    phase: &'static str,
    elapsed_ms: u64,
    phase_ms: u64,
    phase_total_ms: u64,
    rtt_ms: Option<f64>,
    gw_ms: Option<f64>,
    mbps: Option<f64>,
}

#[derive(Serialize, Clone, Debug)]
pub struct PhaseMark {
    pub name: &'static str,
    pub start_ms: u64,
    /// Start of the window the stats use (after ramp-up).
    pub measure_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stop {
    Done,
    Cancelled,
    Deadline,
    Capped,
}

impl Stop {
    fn label(self) -> &'static str {
        match self {
            Stop::Done => "done",
            Stop::Cancelled => "cancelled",
            Stop::Deadline => "deadline",
            Stop::Capped => "capped",
        }
    }
}

struct Ctx<'a> {
    app: &'a AppHandle,
    t0: Instant,
    deadline: Instant,
    inet: Samples,
    gw: Samples,
}

/// Most recent answered probe (by start time) for the live readout.
fn last_rtt(s: &Samples) -> Option<f64> {
    s.lock().ok().and_then(|v| v.iter().filter_map(|(t, p)| p.answered().map(|r| (*t, r))).max_by_key(|(t, _)| *t).map(|(_, r)| r))
}

fn now_ms(ctx: &Ctx) -> u64 {
    ctx.t0.elapsed().as_millis() as u64
}

/// Wait out one phase, emitting `latency_progress` ~4×/s. `mark` is called every
/// tick with the time spent in the phase (load phases record ramp/mid marks).
fn run_phase(
    ctx: &Ctx,
    phase: &'static str,
    total: Duration,
    bytes: Option<(&AtomicU64, u64)>,
    cpu: &mut CpuMeter,
    mut mark: impl FnMut(Duration),
) -> Stop {
    let start = Instant::now();
    let mut last_emit: Option<Instant> = None;
    let mut last_bytes = bytes.map(|(b, _)| b.load(Ordering::Relaxed)).unwrap_or(0);
    let mut last_t = start;
    loop {
        let el = start.elapsed();
        mark(el);
        if CANCEL.load(Ordering::Relaxed) {
            return Stop::Cancelled;
        }
        if Instant::now() >= ctx.deadline {
            return Stop::Deadline;
        }
        if el >= total {
            return Stop::Done;
        }
        if let Some((b, cap)) = bytes {
            if b.load(Ordering::Relaxed) >= cap {
                return Stop::Capped;
            }
            cpu.tick();
        }
        if last_emit.map_or(true, |t| t.elapsed() >= Duration::from_millis(250)) {
            let mbps = bytes.map(|(b, _)| {
                let now_b = b.load(Ordering::Relaxed);
                let dt = last_t.elapsed().as_secs_f64().max(0.001);
                let v = (now_b.saturating_sub(last_bytes)) as f64 * 8.0 / dt / 1e6;
                last_bytes = now_b;
                last_t = Instant::now();
                v
            });
            let _ = ctx.app.emit(
                "latency_progress",
                Progress {
                    phase,
                    elapsed_ms: now_ms(ctx),
                    phase_ms: el.as_millis() as u64,
                    phase_total_ms: total.as_millis() as u64,
                    rtt_ms: last_rtt(&ctx.inet),
                    gw_ms: last_rtt(&ctx.gw),
                    mbps,
                },
            );
            last_emit = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Coarse CPU check during load: a saturated CPU (TLS, slow machine) can be the
/// bottleneck instead of the line, and user-space probe timing suffers too.
struct CpuMeter {
    sys: sysinfo::System,
    last: Instant,
    readings: Vec<f32>,
}

impl CpuMeter {
    fn new() -> Self {
        let mut sys = sysinfo::System::new();
        sys.refresh_cpu_usage();
        CpuMeter { sys, last: Instant::now(), readings: Vec::new() }
    }
    fn tick(&mut self) {
        if self.last.elapsed() >= Duration::from_secs(1) {
            self.sys.refresh_cpu_usage();
            self.readings.push(self.sys.global_cpu_usage());
            self.last = Instant::now();
        }
    }
    fn mean(&self) -> Option<f32> {
        (!self.readings.is_empty()).then(|| self.readings.iter().sum::<f32>() / self.readings.len() as f32)
    }
}

/// One load direction: what was moved, whether the load was established, why not.
#[derive(Serialize, Clone, Debug, Default)]
pub struct DirLoad {
    pub ran: bool,
    pub valid: bool,
    /// Why this direction can't be graded (empty when valid).
    pub reasons: Vec<String>,
    /// Caveats that don't invalidate it (cap, deadline, still climbing, errors…).
    pub notes: Vec<String>,
    /// "done" / "capped" / "deadline" / "" (didn't run).
    pub stop: &'static str,
    /// Length of the measured (post-ramp) window.
    pub measured_ms: u64,
    /// The throughput figure shown: interface counters when available.
    pub mbps: Option<f64>,
    /// "interface" (OS counters on the adapter routing to the test server —
    /// includes other traffic on it) or "app" (GridLock's own byte count).
    pub mbps_source: Option<&'static str>,
    pub iface_mbps: Option<f64>,
    pub app_mbps: Option<f64>,
    /// Bytes moved in the measured window (same source as `mbps`).
    pub window_bytes: u64,
    /// GridLock's own byte count for the whole phase.
    pub app_bytes: u64,
    /// Failed requests/reads: transport, TLS, reset, timeout, HTTP status.
    pub errors: u32,
    pub last_error: Option<String>,
    pub http_status: Option<u16>,
    pub still_climbing: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct LatencyResult {
    pub ok: bool,
    pub finished_at: u64,
    pub duration_ms: u64,
    pub server: String,
    pub server_ip: String,
    pub colo: Option<String>,
    /// Next hop of the route to the TEST address (None: on-link, IPv6, or none).
    pub gateway: Option<String>,
    pub path: PathInfo,
    pub idle: PhaseStats,
    pub download: PhaseStats,
    pub upload: PhaseStats,
    pub gw_idle: Option<PhaseStats>,
    pub gw_download: Option<PhaseStats>,
    pub gw_upload: Option<PhaseStats>,
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    pub down_load: DirLoad,
    pub up_load: DirLoad,
    /// Added latency (median) — None when that direction isn't valid.
    pub down_added_ms: Option<f64>,
    pub up_added_ms: Option<f64>,
    pub down_added_p90_ms: Option<f64>,
    pub up_added_p90_ms: Option<f64>,
    /// Gateway added latency for each direction (median), and the one matching
    /// the direction the bottleneck verdict came from.
    pub gw_down_added_ms: Option<f64>,
    pub gw_up_added_ms: Option<f64>,
    pub gw_added_ms: Option<f64>,
    /// Waveform-comparable grade on the median added latency (None = incomplete).
    pub grade: Option<String>,
    /// The same scale on the 90th-percentile added latency.
    pub grade_p90: Option<String>,
    pub grade_capped_by_loss: bool,
    /// The test ran, but at least one direction (or the idle baseline) wasn't
    /// valid, so there is no overall grade.
    pub incomplete: bool,
    pub incomplete_reasons: Vec<String>,
    pub bottleneck: String,
    pub bottleneck_dir: Option<&'static str>,
    pub bottleneck_note: Option<String>,
    /// Idle median + 50 ms.
    pub spike_threshold_ms: Option<f64>,
    /// Isolated 1–3-probe spikes outside a sustained rise (Wi-Fi scan pattern).
    pub isolated_spikes: usize,
    pub bytes_down: u64,
    pub bytes_up: u64,
    /// Internet probe timeline for the chart: [t_ms (start), rtt_ms | null (lost)].
    /// Immediate errors and skipped slots are left out.
    pub timeline: Vec<(u64, Option<f64>)>,
    pub phases: Vec<PhaseMark>,
    pub warnings: Vec<String>,
}

/// Probes that STARTED in [from, to), in start order.
fn window(s: &Samples, from: u64, to: u64) -> Vec<Probe> {
    let mut v: Vec<(u64, Probe)> =
        s.lock().map(|v| v.iter().filter(|(t, _)| *t >= from && *t < to).copied().collect()).unwrap_or_default();
    v.sort_by_key(|(t, _)| *t);
    v.into_iter().map(|(_, p)| p).collect()
}

fn mbps_between(b0: u64, t0: u64, b1: u64, t1: u64) -> Option<f64> {
    (t1 > t0 + 200).then(|| b1.saturating_sub(b0) as f64 * 8.0 / ((t1 - t0) as f64 / 1000.0) / 1e6)
}

/// IPv4 first: the gateway probe is IPv4, and the route used for it and for the
/// interface counters must be the test address's own.
fn resolve_host() -> Result<SocketAddr, String> {
    let addrs: Vec<SocketAddr> = (HOST, 443)
        .to_socket_addrs()
        .map_err(|e| format!("Couldn't resolve {HOST}: {e}"))?
        .collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .ok_or_else(|| format!("{HOST} has no address"))
}

/// (t_ms, app bytes, interface (in, out) octets) at one instant.
#[derive(Clone, Copy)]
struct Mark {
    t: u64,
    app: u64,
    iface: Option<(u64, u64)>,
}

struct LoadMarks {
    measure: Option<Mark>,
    mid: Option<Mark>,
    end: Mark,
}

/// Run a load phase; returns the window, stop reason, byte marks and the load's
/// shared counters (after its streams have stopped).
fn load_phase(ctx: &Ctx, name: &'static str, load: Load, cpu: &mut CpuMeter, cap: u64, if_index: Option<u32>) -> (PhaseMark, Stop, LoadMarks, Arc<LoadShared>) {
    let start_ms = now_ms(ctx);
    let mut measure: Option<Mark> = None;
    let mut mid: Option<Mark> = None;
    let mid_at = RAMP + (LOAD - RAMP) / 2;
    let sh = load.sh.clone();
    let snap = |ctx: &Ctx| Mark { t: now_ms(ctx), app: sh.bytes.load(Ordering::Relaxed), iface: if_index.and_then(if_octets) };
    let stop = run_phase(ctx, name, LOAD, Some((&sh.bytes, cap)), cpu, |el| {
        if el >= RAMP && measure.is_none() {
            measure = Some(snap(ctx));
        }
        if el >= mid_at && mid.is_none() {
            mid = Some(snap(ctx));
        }
    });
    let end = snap(ctx);
    let sh = load.finish();
    let measure_ms = measure.map(|m| m.t).unwrap_or(end.t);
    (PhaseMark { name, start_ms, measure_ms, end_ms: end.t }, stop, LoadMarks { measure, mid, end }, sh)
}

fn summarise_load(dir: &str, download: bool, stop: Stop, m: &LoadMarks, sh: &LoadShared, answered: usize) -> DirLoad {
    let pick = |x: (u64, u64)| if download { x.0 } else { x.1 };
    let mut d = DirLoad {
        ran: true,
        stop: stop.label(),
        app_bytes: sh.bytes.load(Ordering::Relaxed),
        errors: sh.errors.load(Ordering::Relaxed),
        last_error: sh.last_error.lock().ok().and_then(|l| l.clone()),
        http_status: Some(sh.http_status.load(Ordering::Relaxed)).filter(|c| *c != 0),
        ..Default::default()
    };
    if let Some(ms) = m.measure {
        d.measured_ms = m.end.t.saturating_sub(ms.t);
        d.app_mbps = mbps_between(ms.app, ms.t, m.end.app, m.end.t);
        let iface = ms.iface.zip(m.end.iface).map(|(a, b)| (pick(a), pick(b)));
        d.iface_mbps = iface.and_then(|(a, b)| mbps_between(a, ms.t, b, m.end.t));
        let (series, source): (Option<(u64, Option<u64>, u64)>, &'static str) = match iface {
            Some((a, b)) if d.iface_mbps.is_some() => (Some((a, m.mid.and_then(|x| x.iface).map(pick), b)), "interface"),
            _ => (Some((ms.app, m.mid.map(|x| x.app), m.end.app)), "app"),
        };
        if let Some((b0, bmid, b1)) = series {
            d.window_bytes = b1.saturating_sub(b0);
            d.mbps = if source == "interface" { d.iface_mbps } else { d.app_mbps };
            d.mbps_source = d.mbps.map(|_| source);
            if let (Some(bm), Some(tm), Some(_)) = (bmid, m.mid.map(|x| x.t), d.mbps) {
                let first = mbps_between(b0, ms.t, bm, tm);
                let second = mbps_between(bm, tm, b1, m.end.t);
                if let (Some(f), Some(s)) = (first, second) {
                    d.still_climbing = still_climbing(f, s);
                }
            }
        }
    }
    d.reasons = direction_reasons(dir, true, stop.label(), d.measured_ms, d.window_bytes, d.mbps, answered);
    d.valid = d.reasons.is_empty();
    match stop {
        Stop::Capped => d.notes.push(format!("The {dir} phase hit GridLock's data cap and stopped early.")),
        Stop::Deadline => d.notes.push(format!("The {dir} phase was stopped by the 40-second test limit.")),
        _ => {}
    }
    if d.still_climbing {
        d.notes.push(format!(
            "{} speed was still climbing at the end, so the line may not have been fully loaded: bloat may be understated.",
            if download { "Download" } else { "Upload" }
        ));
    }
    if d.errors > 0 {
        d.notes.push(format!(
            "{} {dir} request{} failed{}.",
            d.errors,
            if d.errors == 1 { "" } else { "s" },
            d.last_error.as_deref().map(|e| format!(" (last: {e})")).unwrap_or_default()
        ));
    }
    if d.http_status == Some(429) {
        d.notes.push("Cloudflare is rate-limiting this connection (HTTP 429): wait a few minutes before testing again.".into());
    }
    if d.mbps_source == Some("app") {
        d.notes.push(if download {
            "Speed is GridLock's own byte count: the adapter's counters weren't available.".into()
        } else {
            "Speed is GridLock's own byte count (data handed to Windows, not confirmed delivered): the adapter's counters weren't available.".into()
        });
    }
    d
}

fn run_test(app: &AppHandle) -> Result<LatencyResult, (bool, String)> {
    let addr = resolve_host().map_err(|e| (false, e))?;
    let mut r = LatencyResult { server: HOST.into(), server_ip: addr.ip().to_string(), ..Default::default() };
    // Route to the TEST address: its interface carries the load (counters, VPN
    // check) and its next hop is the router we ping.
    let mut gw: Option<Ipv4Addr> = None;
    let mut if_index: Option<u32> = None;
    match addr.ip() {
        IpAddr::V4(v4) => match route_v4(v4) {
            Some((idx, hop)) => {
                if_index = Some(idx);
                r.path = path_info(idx);
                if r.path.vpn {
                    r.bottleneck_note = Some("The route to the test server goes through a VPN/tunnel adapter, so the router ping can't show where the delay is.".into());
                } else if hop.is_none() {
                    r.bottleneck_note = Some("The test server is reached without a gateway on this route, so there's no router to ping.".into());
                } else {
                    gw = hop;
                }
            }
            None => r.bottleneck_note = Some("Windows reported no IPv4 route to the test server, so the router couldn't be pinged.".into()),
        },
        IpAddr::V6(_) => {
            r.bottleneck_note = Some("The test server was only reachable over IPv6; the router ping is IPv4, so it can't be compared with the same path.".into());
        }
    }
    r.gateway = gw.map(|g| g.to_string());
    let t_start = Instant::now();
    // PoP for the UI ("idle latency is to this Cloudflare edge, not your game server").
    if let Ok(resp) = agent(addr.ip()).get(&format!("https://{HOST}/cdn-cgi/trace")).timeout(Duration::from_secs(4)).call() {
        r.colo = resp.into_string().ok().and_then(|b| parse_trace_colo(&b));
    }

    let t0 = Instant::now();
    let ctx = Ctx {
        app,
        t0,
        deadline: t_start + HARD_CAP,
        inet: Arc::new(Mutex::new(Vec::with_capacity(400))),
        gw: Arc::new(Mutex::new(Vec::with_capacity(400))),
    };
    let probes_stop = Arc::new(AtomicBool::new(false));
    let mut probes = vec![spawn_scheduler(t0, probes_stop.clone(), ctx.inet.clone(), tcp_probe(addr))];
    if let Some(g) = gw {
        probes.push(spawn_scheduler(t0, probes_stop.clone(), ctx.gw.clone(), icmp_probe(g)));
    }
    let stop_probes = |probes: Vec<JoinHandle<()>>| {
        probes_stop.store(true, Ordering::Relaxed);
        for h in probes {
            let _ = h.join();
        }
    };
    let cancelled = |probes: Vec<JoinHandle<()>>| {
        stop_probes(probes);
        Err((true, "Cancelled".to_string()))
    };
    let mut cpu = CpuMeter::new();

    // Idle.
    let s = run_phase(&ctx, "idle", IDLE, None, &mut cpu, |_| {});
    let idle_mark = PhaseMark { name: "idle", start_ms: 0, measure_ms: 0, end_ms: now_ms(&ctx) };
    if s == Stop::Cancelled {
        return cancelled(probes);
    }

    // Download under load.
    let (down_mark, down_stop, dm, down_sh) =
        load_phase(&ctx, "download", start_download(addr.ip()), &mut cpu, DOWN_BYTES_CAP, if_index);
    if down_stop == Stop::Cancelled {
        return cancelled(probes);
    }
    let mut cooldown_mark = None;
    let mut up: Option<(PhaseMark, Stop, LoadMarks, Arc<LoadShared>)> = None;
    if down_stop != Stop::Deadline {
        // Cooldown: let the queues drain before loading the other direction.
        let c_start = now_ms(&ctx);
        let s = run_phase(&ctx, "cooldown", COOLDOWN, None, &mut cpu, |_| {});
        cooldown_mark = Some(PhaseMark { name: "cooldown", start_ms: c_start, measure_ms: c_start, end_ms: now_ms(&ctx) });
        if s == Stop::Cancelled {
            return cancelled(probes);
        }
        if s != Stop::Deadline {
            let u = load_phase(&ctx, "upload", start_upload(addr.ip()), &mut cpu, UP_BYTES_CAP, if_index);
            if u.1 == Stop::Cancelled {
                return cancelled(probes);
            }
            up = Some(u);
        }
    }
    // Waits for in-flight probes, so every probe that started in a phase is in.
    stop_probes(probes);

    // Internet probe stats per phase (by START time).
    let idle_seq = window(&ctx.inet, idle_mark.measure_ms, idle_mark.end_ms);
    let down_seq = window(&ctx.inet, down_mark.measure_ms, down_mark.end_ms);
    let up_seq = up.as_ref().map(|u| window(&ctx.inet, u.0.measure_ms, u.0.end_ms)).unwrap_or_default();
    r.idle = phase_stats(&idle_seq);
    r.download = phase_stats(&down_seq);
    r.upload = phase_stats(&up_seq);
    if r.idle.p50.is_none() {
        return Err((false, format!("No latency probes reached {HOST} ({}). Check your connection or firewall.", r.server_ip)));
    }
    let threshold = r.idle.p50.map(|p| p + SPIKE_MS);
    r.spike_threshold_ms = threshold;
    if let Some(th) = threshold {
        r.idle.spikes = count_spikes(&idle_seq, th);
        r.download.spikes = count_spikes(&down_seq, th);
        r.upload.spikes = count_spikes(&up_seq, th);
        // Isolated spikes only where latency wasn't raised as a whole: idle,
        // cooldown, and a load phase whose median stayed near idle.
        let mut iso = isolated_spike_runs(&idle_seq, th);
        if let Some(c) = &cooldown_mark {
            iso += isolated_spike_runs(&window(&ctx.inet, c.start_ms, c.end_ms), th);
        }
        for (seq, st) in [(&down_seq, &r.download), (&up_seq, &r.upload)] {
            if st.p50.is_some_and(|p| p < th - SPIKE_MS + 15.0) {
                iso += isolated_spike_runs(seq, th);
            }
        }
        r.isolated_spikes = iso;
    }

    // Load validity per direction.
    r.down_load = summarise_load("download", true, down_stop, &dm, &down_sh, r.download.answered);
    r.bytes_down = r.down_load.app_bytes;
    r.down_mbps = r.down_load.mbps;
    match &up {
        Some((_, st, um, sh)) => {
            r.up_load = summarise_load("upload", false, *st, um, sh, r.upload.answered);
            r.bytes_up = r.up_load.app_bytes;
            r.up_mbps = r.up_load.mbps;
        }
        None => {
            r.up_load = DirLoad { reasons: direction_reasons("upload", false, "", 0, 0, None, 0), ..Default::default() };
        }
    }
    if down_stop == Stop::Deadline || up.as_ref().is_some_and(|u| u.1 == Stop::Deadline) || up.is_none() {
        r.warnings.push("The test reached its 40-second limit and was cut short.".into());
    }
    if let Some(c) = cpu.mean() {
        if c > 85.0 {
            r.warnings.push(format!(
                "CPU averaged {c:.0}% during the load phases: the PC may have limited the test rather than the line, and busy-CPU scheduling adds delay to the probe timing itself."
            ));
        }
    }
    let idle_ok = r.idle.answered >= MIN_IDLE_ANSWERED;
    if !idle_ok {
        r.incomplete_reasons.push(format!(
            "Idle baseline: only {} latency probes answered (needs at least {MIN_IDLE_ANSWERED}).",
            r.idle.answered
        ));
    }
    for (label, d) in [("Download", &r.down_load), ("Upload", &r.up_load)] {
        if !d.valid {
            r.incomplete_reasons.push(format!("{label}: {}", d.reasons.join(" ")));
        }
    }

    // Added latency only for valid directions.
    let added = |p: Option<f64>| p.zip(r.idle.p50).map(|(l, i)| (l - i).max(0.0));
    let down_ok = r.down_load.valid && idle_ok;
    let up_ok = r.up_load.valid && idle_ok;
    if down_ok {
        r.down_added_ms = added(r.download.p50);
        r.down_added_p90_ms = added(r.download.p90);
    }
    if up_ok {
        r.up_added_ms = added(r.upload.p50);
        r.up_added_p90_ms = added(r.upload.p90);
    }
    let loaded_loss = [(down_ok, r.download.loss_pct), (up_ok, r.upload.loss_pct)]
        .iter()
        .filter(|(ok, _)| *ok)
        .map(|(_, l)| *l)
        .fold(0.0, f64::max);
    match overall_grade(r.down_added_ms, r.up_added_ms, loaded_loss) {
        Some((g, capped)) => {
            r.grade = Some(g.into());
            r.grade_capped_by_loss = capped;
            r.grade_p90 = overall_grade(r.down_added_p90_ms, r.up_added_p90_ms, loaded_loss).map(|(g, _)| g.to_string());
        }
        None => {
            r.incomplete = true;
            if r.incomplete_reasons.is_empty() {
                r.incomplete_reasons.push("Latency under load couldn't be measured in both directions.".into());
            }
        }
    }

    // Gateway: per direction, matched to the same direction's internet figure.
    if gw.is_some() {
        let gi = phase_stats(&window(&ctx.gw, idle_mark.measure_ms, idle_mark.end_ms));
        if gi.p50.is_none() {
            r.bottleneck_note = Some("Your router doesn't answer ping, so GridLock can't tell Wi-Fi/LAN delay from router delay.".into());
        } else {
            let gd = phase_stats(&window(&ctx.gw, down_mark.measure_ms, down_mark.end_ms));
            let gu = up.as_ref().map(|u| phase_stats(&window(&ctx.gw, u.0.measure_ms, u.0.end_ms)));
            let gadd = |p: Option<f64>| p.zip(gi.p50).map(|(l, i)| (l - i).max(0.0));
            if down_ok {
                r.gw_down_added_ms = gadd(gd.p50);
            }
            if up_ok {
                r.gw_up_added_ms = gadd(gu.as_ref().and_then(|g| g.p50));
            }
            r.gw_idle = Some(gi);
            r.gw_download = Some(gd);
            r.gw_upload = gu;
        }
    }
    let (verdict, dir) = worse_direction_bottleneck((r.down_added_ms, r.gw_down_added_ms), (r.up_added_ms, r.gw_up_added_ms));
    r.bottleneck = verdict.into();
    r.bottleneck_dir = dir;
    r.gw_added_ms = match dir {
        Some("upload") => r.gw_up_added_ms,
        Some(_) => r.gw_down_added_ms,
        None => None,
    };

    r.timeline = ctx
        .inet
        .lock()
        .map(|v| {
            let mut v: Vec<(u64, Option<f64>)> = v
                .iter()
                .filter_map(|(t, p)| match p {
                    Probe::Ok(x) => Some((*t, Some((x * 10.0).round() / 10.0))),
                    Probe::Timeout(_) => Some((*t, None)),
                    _ => None,
                })
                .collect();
            v.sort_by_key(|(t, _)| *t);
            let step = (v.len() / 400).max(1);
            v.into_iter().step_by(step).collect()
        })
        .unwrap_or_default();
    r.phases = std::iter::once(idle_mark)
        .chain(std::iter::once(down_mark))
        .chain(cooldown_mark)
        .chain(up.map(|u| u.0))
        .collect();
    r.duration_ms = t_start.elapsed().as_millis() as u64;
    r.finished_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    r.ok = true;
    Ok(r)
}

struct RunGuard;
impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Run one bufferbloat test (≈32 s, capped at 40 s). Streams `latency_progress`
/// events and resolves with the full result. A second call while one runs is
/// refused (`busy`).
#[tauri::command]
pub async fn latency_run(app: AppHandle) -> Value {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "busy": true, "error": "A latency test is already running." });
    }
    CANCEL.store(false, Ordering::SeqCst);
    crate::util::blocking(move || {
        let _guard = RunGuard;
        let out = match run_test(&app) {
            Ok(r) => serde_json::to_value(r).unwrap_or_else(|e| json!({ "ok": false, "error": e.to_string() })),
            Err((cancelled, e)) => json!({ "ok": false, "cancelled": cancelled, "error": e }),
        };
        let _ = app.emit(
            "latency_progress",
            Progress { phase: "done", elapsed_ms: 0, phase_ms: 0, phase_total_ms: 0, rtt_ms: None, gw_ms: None, mbps: None },
        );
        out
    })
    .await
}

#[tauri::command]
pub fn latency_cancel() -> Value {
    let running = RUNNING.load(Ordering::SeqCst);
    if running {
        CANCEL.store(true, Ordering::SeqCst);
    }
    json!({ "ok": true, "running": running })
}

#[tauri::command]
pub fn latency_running() -> Value {
    json!({ "ok": true, "running": RUNNING.load(Ordering::SeqCst) })
}

// ── Detection ────────────────────────────────────────────────

const DO_KEY: &str = "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DeliveryOptimization";
const DO_BG: &str = "DOMaxBackgroundDownloadBandwidth";
const DO_FG: &str = "DOMaxForegroundDownloadBandwidth";
const DO_ID: &str = "latency_do_cap";

const WIFI_SUB: &str = "19cbb8fa-5279-450e-9fac-8a3d5fedd0c1";
const WIFI_PS: &str = "12bbebe6-58d6-4636-95bb-3217ef867c1a";
const WIFI_ID: &str = "latency_wifi_power";

/// Known bulk uploaders the QoS throttle covers (exe names, fixed list).
pub const QOS_APPS: &[&str] = &[
    "obs64.exe", "OneDrive.exe", "Dropbox.exe", "GoogleDriveFS.exe", "qbittorrent.exe",
    "uTorrent.exe", "BitTorrent.exe", "bztransmit64.exe",
];
const QOS_PREFIX: &str = "GridLock-Throttle-";

/// Background-transfer apps worth knowing about while gaming (lower-case exe).
const BULK_APPS: &[(&str, &str)] = &[
    ("steam.exe", "Steam"), ("epicgameslauncher.exe", "Epic Games Launcher"), ("battle.net.exe", "Battle.net"),
    ("eadesktop.exe", "EA app"), ("onedrive.exe", "OneDrive"), ("dropbox.exe", "Dropbox"),
    ("googledrivefs.exe", "Google Drive"), ("qbittorrent.exe", "qBittorrent"), ("utorrent.exe", "uTorrent"),
    ("bittorrent.exe", "BitTorrent"), ("obs64.exe", "OBS Studio"), ("bztransmit64.exe", "Backblaze"),
];

const DETECT_PS: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$r = Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1
$a = $null; if ($r) { $a = Get-NetAdapter -InterfaceIndex $r.InterfaceIndex }
$rx = $null; $tx = $null
if ($a) {
  $s1 = Get-NetAdapterStatistics -Name $a.Name; Start-Sleep -Milliseconds 1000; $s2 = Get-NetAdapterStatistics -Name $a.Name
  if ($s1 -and $s2) { $rx = [double]($s2.ReceivedBytes - $s1.ReceivedBytes) * 8; $tx = [double]($s2.SentBytes - $s1.SentBytes) * 8 }
}
$tcp = Get-NetTCPSetting -SettingName Internet
$do = $null
if (Get-Command Get-DeliveryOptimizationStatus -ErrorAction SilentlyContinue) {
  $do = @(Get-DeliveryOptimizationStatus | Where-Object { [string]$_.Status -match 'Download' }).Count
}
$qos = $null
try {
  $q = @(Get-NetQosPolicy -PolicyStore ActiveStore -ErrorAction Stop | Where-Object { $_.Name -like 'GridLock-Throttle-*' })
  $qos = [pscustomobject]@{ count = $q.Count; bps = if ($q.Count) { [double]$q[0].ThrottleRateAction } else { $null }; apps = @($q | ForEach-Object { [string]$_.AppPathNameMatchCondition }) }
} catch { }
[pscustomobject]@{
  adapter = if ($a) { [pscustomobject]@{ name = [string]$a.Name; desc = [string]$a.InterfaceDescription; media = [string]$a.MediaType; physical = [string]$a.PhysicalMediaType; ndis = [int]$a.NdisPhysicalMedium; link = [string]$a.LinkSpeed; driver = [string]$a.DriverVersionString; driver_date = [string]$a.DriverDate } } else { $null }
  rx_bps = $rx; tx_bps = $tx
  autotuning = if ($tcp) { [string]$tcp.AutoTuningLevelLocal } else { $null }
  ecn = if ($tcp) { [string]$tcp.EcnCapability } else { $null }
  do_active = $do
  qos = $qos
} | ConvertTo-Json -Compress -Depth 4
"#;

fn netsh_wlan() -> Option<String> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let exe = format!("{root}\\System32\\netsh.exe");
    let out = std::process::Command::new(exe)
        .args(["wlan", "show", "interfaces"])
        .creation_flags(crate::util::NO_WINDOW)
        .output()
        .ok()?;
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.truncate(64 * 1024);
    Some(s)
}

fn reg_dword(key: &str, name: &str) -> Option<u32> {
    crate::regcore::read_value(key, name).ok().flatten().and_then(|v| v.trim().parse::<u32>().ok())
}

fn wifi_power() -> Value {
    let ac = crate::powercore::read_index(WIFI_SUB, WIFI_PS, true);
    let dc = crate::powercore::read_index(WIFI_SUB, WIFI_PS, false);
    json!({ "ac": ac, "dc": dc })
}

fn do_state() -> Value {
    json!({ "background_kbps": reg_dword(DO_KEY, DO_BG), "foreground_kbps": reg_dword(DO_KEY, DO_FG) })
}

fn bulk_running() -> Vec<&'static str> {
    let mut sys = match crate::util::SYS.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let names: std::collections::HashSet<String> =
        sys.processes().values().map(|p| p.name().to_string_lossy().to_ascii_lowercase()).collect();
    BULK_APPS.iter().filter(|(exe, _)| names.contains(*exe)).map(|(_, label)| *label).collect()
}

/// Connection type, Wi-Fi link details, background traffic and the current state
/// of every setting the panel can change. Unknowns stay null — never guessed.
#[tauri::command]
pub async fn latency_detect() -> Value {
    crate::util::blocking(|| {
        let (out, _, _) = crate::util::ps(DETECT_PS);
        let ps: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
        let wlan_raw = netsh_wlan();
        let wlan = wlan_raw.as_deref().map(parse_netsh_wlan).unwrap_or_default();
        // 24H2+: netsh wlan needs the Location permission and prints a notice instead.
        let wlan_blocked = wlan.is_empty()
            && wlan_raw.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains("location"));
        let wifi = wlan.iter().find(|w| w.connected).cloned();
        json!({
            "ok": true,
            "elevated": crate::regcore::is_elevated(),
            "adapter": ps.get("adapter").cloned().unwrap_or(Value::Null),
            "gateway": default_gateway().map(|g| g.to_string()),
            "rx_bps": ps.get("rx_bps").cloned().unwrap_or(Value::Null),
            "tx_bps": ps.get("tx_bps").cloned().unwrap_or(Value::Null),
            "autotuning": ps.get("autotuning").cloned().unwrap_or(Value::Null),
            "ecn": ps.get("ecn").cloned().unwrap_or(Value::Null),
            "do_active": ps.get("do_active").cloned().unwrap_or(Value::Null),
            "qos": ps.get("qos").cloned().unwrap_or(Value::Null),
            "wifi": wifi,
            "wifi_blocked_by_location": wlan_blocked,
            "wifi_power": wifi_power(),
            "do_caps": do_state(),
            "bulk_apps": bulk_running(),
            "qos_running": qos_running(),
        })
    })
    .await
}

/// Bulk uploaders from QOS_APPS running right now (exact exe names from the list).
fn qos_running() -> Vec<&'static str> {
    let mut sys = match crate::util::SYS.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let names: std::collections::HashSet<String> =
        sys.processes().values().map(|p| p.name().to_string_lossy().to_ascii_lowercase()).collect();
    QOS_APPS.iter().copied().filter(|a| names.contains(&a.to_ascii_lowercase())).collect()
}

// ── Apply / revert ───────────────────────────────────────────

/// KB/s cap for Delivery Optimization: 80% of the measured download speed.
pub fn do_cap_kbps(down_mbps: f64) -> u32 {
    let m = down_mbps.clamp(1.0, 10_000.0);
    // Mbit/s → kB/s is ×125; DO's limits are in kilobytes per second.
    (m * 125.0 * 0.8).round() as u32
}

/// Per-app outbound throttle: ONE budget of 85% of the measured upload speed,
/// split evenly between the `apps` throttled bulk uploaders.
pub fn qos_rate_bps(up_mbps: f64, apps: usize) -> u64 {
    (up_mbps.clamp(1.0, 10_000.0) * 0.85 * 1e6 / apps.max(1) as f64).round() as u64
}

fn admin_err() -> Value {
    json!({ "ok": false, "needs_admin": true, "error": crate::regcore::Denied::NeedsAdmin.message() })
}

fn do_target(name: &str, original: Option<crate::restore::RegValue>) -> crate::restore::RestoreTarget {
    crate::restore::RestoreTarget::Registry { key: DO_KEY.into(), name: name.into(), original }
}

/// Text for the off-switch result when the backup came from another feature's
/// capture of the same target (first-write-wins kept that one).
fn fallback_note(r: &Value) -> &'static str {
    if r["fallback"] == json!(true) {
        " (from the backup another GridLock feature had taken of the same setting)"
    } else {
        ""
    }
}

/// Undo a half-applied change: through the restore entries when there are any
/// under `id`, otherwise by writing back what was read just before applying.
fn rollback(id: &str, direct: impl FnOnce() -> Result<(), String>) -> String {
    let r = crate::restore::restore_one_sync(id.into());
    if r["ok"] == json!(true) {
        return "Everything was put back as it was.".into();
    }
    match direct() {
        Ok(()) => "Everything was put back as it was.".into(),
        Err(e) => format!("Rolling back also failed ({e}); use Restore Points to put it back."),
    }
}

fn apply_do_cap(on: bool, mbps: Option<f64>) -> Value {
    if !on {
        let r = crate::restore::restore_one_or_matching(DO_ID, &[do_target(DO_BG, None), do_target(DO_FG, None)]);
        return json!({
            "ok": r["ok"], "error": r["error"],
            "msg": format!("Delivery Optimization limits restored{}", fallback_note(&r)),
            "state": do_state(),
        });
    }
    let Some(m) = mbps.filter(|m| m.is_finite() && *m > 0.0) else {
        return json!({ "ok": false, "error": "Run a complete latency test first so the cap can be set from your measured speed." });
    };
    for name in [DO_BG, DO_FG] {
        if let Err(d) = crate::regcore::check(DO_KEY, name) {
            return if d == crate::regcore::Denied::NeedsAdmin { admin_err() } else { json!({ "ok": false, "error": d.message() }) };
        }
    }
    let kbps = do_cap_kbps(m);
    // 1. Back up EVERY target before changing anything.
    let mut originals = Vec::new();
    for name in [DO_BG, DO_FG] {
        let original = match crate::restore::reg_read_original(DO_KEY, name) {
            Ok(v) => v,
            Err(e) => return json!({ "ok": false, "error": format!("Couldn't back up the current value, so nothing was changed: {e}") }),
        };
        if let Err(e) = crate::restore::capture(DO_ID, "Delivery Optimization download cap", do_target(name, original.clone()), false) {
            return json!({ "ok": false, "error": format!("Couldn't save a restore point, so nothing was changed: {e}") });
        }
        originals.push((name, original));
    }
    let undo = |orig: &[(&str, Option<crate::restore::RegValue>)]| {
        let orig = orig.to_vec();
        rollback(DO_ID, move || {
            for (name, o) in &orig {
                crate::restore::reg_apply(DO_KEY, name, o.as_ref())?;
            }
            Ok(())
        })
    };
    // 2. Write; any failure rolls everything back.
    for (name, _) in &originals {
        if let Err(e) = crate::regcore::write_value(DO_KEY, name, &kbps.to_string(), "dword") {
            let rb = undo(&originals);
            return json!({ "ok": false, "error": format!("Couldn't write {name}: {e}. {rb}"), "state": do_state() });
        }
    }
    let state = do_state();
    if !(state["background_kbps"] == json!(kbps) && state["foreground_kbps"] == json!(kbps)) {
        let rb = undo(&originals);
        return json!({ "ok": false, "error": format!("The values didn't read back as written. {rb}"), "state": do_state() });
    }
    json!({
        "ok": true,
        "msg": format!("Windows Update / Store downloads capped at {kbps} KB/s (80% of {m:.0} Mbps). Re-run the test to see if it helped."),
        "error": "",
        "state": state,
    })
}

fn wifi_target(scheme: Option<String>, ac: u32, dc: u32) -> crate::restore::RestoreTarget {
    crate::restore::RestoreTarget::PowerValueIndex {
        scheme_guid: scheme,
        sub_guid: WIFI_SUB.into(),
        setting_guid: WIFI_PS.into(),
        original_ac: ac,
        original_dc: dc,
    }
}

fn apply_wifi_power(on: bool) -> Value {
    if !on {
        let mut targets = vec![wifi_target(None, 0, 0)];
        if let Some(s) = crate::powercore::get_active_scheme() {
            targets.push(wifi_target(Some(s), 0, 0));
        }
        let r = crate::restore::restore_one_or_matching(WIFI_ID, &targets);
        return json!({
            "ok": r["ok"], "error": r["error"],
            "msg": format!("Wi-Fi power saving restored{}", fallback_note(&r)),
            "state": wifi_power(),
        });
    }
    let Some(scheme) = crate::powercore::get_active_scheme() else {
        return json!({ "ok": false, "error": "No active power plan found." });
    };
    let (Some(ac), Some(dc)) = (
        crate::powercore::read_index_in(&scheme, WIFI_SUB, WIFI_PS, true),
        crate::powercore::read_index_in(&scheme, WIFI_SUB, WIFI_PS, false),
    ) else {
        return json!({ "ok": false, "error": "This power plan has no Wi-Fi power saving setting." });
    };
    if let Err(e) = crate::restore::capture(WIFI_ID, "Wi-Fi adapter power saving", wifi_target(Some(scheme.clone()), ac, dc), false) {
        return json!({ "ok": false, "error": format!("Couldn't save a restore point, so nothing was changed: {e}") });
    }
    let undo = || {
        let s = scheme.clone();
        rollback(WIFI_ID, move || {
            crate::powercore::write_index_in(&s, WIFI_SUB, WIFI_PS, true, ac)?;
            crate::powercore::write_index_in(&s, WIFI_SUB, WIFI_PS, false, dc)
        })
    };
    for is_ac in [true, false] {
        if let Err(e) = crate::powercore::write_index_in(&scheme, WIFI_SUB, WIFI_PS, is_ac, 0) {
            let rb = undo();
            return json!({ "ok": false, "error": format!("{e}. {rb}"), "state": wifi_power() });
        }
    }
    let state = wifi_power();
    if !(state["ac"] == json!(0) && state["dc"] == json!(0)) {
        let rb = undo();
        return json!({ "ok": false, "error": format!("The setting didn't read back as written. {rb}"), "state": wifi_power() });
    }
    json!({
        "ok": true,
        "msg": "Wi-Fi adapter set to Maximum Performance (plugged in and on battery). Re-run the test to see if it helped.",
        "error": "",
        "state": state,
    })
}

const QOS_ID: &str = "latency_qos_upload";

/// Creates one policy per app (GL_APPS, from the fixed QOS_APPS list) at GL_RATE.
const QOS_ON_PS: &str = r#"
$ErrorActionPreference = 'Stop'
$rate = [uint64]$env:GL_RATE
foreach ($a in ($env:GL_APPS -split ',')) {
  $n = 'GridLock-Throttle-' + ($a -replace '\.exe$', '')
  New-NetQosPolicy -Name $n -AppPathNameMatchCondition $a -ThrottleRateActionBitsPerSecond $rate -NetworkProfile All -PolicyStore ActiveStore | Out-Null
}
"#;

/// Every GridLock throttle policy as JSON [{name, app, bps}].
const QOS_READ_PS: &str = r#"
$ErrorActionPreference = 'Stop'
$p = @(Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' } | ForEach-Object {
  [pscustomobject]@{ name = [string]$_.Name; app = [string]$_.AppPathNameMatchCondition; bps = [uint64]$_.ThrottleRateAction }
})
ConvertTo-Json -InputObject $p -Compress -Depth 3
"#;

const QOS_OFF_PS: &str = r#"
$ErrorActionPreference = 'Stop'
Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' } | ForEach-Object {
  Remove-NetQosPolicy -Name $_.Name -PolicyStore ActiveStore -Confirm:$false
}
@(Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' }).Count
"#;

#[derive(serde::Deserialize, Debug, Clone, PartialEq)]
pub struct QosPolicy {
    pub name: String,
    pub app: String,
    pub bps: u64,
}

pub fn qos_policy_name(exe: &str) -> String {
    format!("{QOS_PREFIX}{}", exe.strip_suffix(".exe").unwrap_or(exe))
}

/// The read-back set must be EXACTLY one policy per expected app, with the
/// right name, app match condition and rate — nothing missing, nothing extra.
pub fn verify_qos(expected_apps: &[&str], rate: u64, got: &[QosPolicy]) -> Result<(), String> {
    if got.len() != expected_apps.len() {
        return Err(format!("expected {} policies, found {}", expected_apps.len(), got.len()));
    }
    for a in expected_apps {
        let name = qos_policy_name(a);
        let Some(p) = got.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) else {
            return Err(format!("{name} is missing"));
        };
        if !p.app.eq_ignore_ascii_case(a) {
            return Err(format!("{name} matches {} instead of {a}", p.app));
        }
        if p.bps != rate {
            return Err(format!("{name} is set to {} bit/s instead of {rate}", p.bps));
        }
    }
    Ok(())
}

fn read_qos() -> Result<Vec<QosPolicy>, String> {
    let (out, err, ok) = crate::util::ps(QOS_READ_PS);
    if !ok {
        return Err(if err.is_empty() { "couldn't read the QoS policies".into() } else { err });
    }
    let t = out.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(t).map_err(|e| format!("couldn't parse the QoS policies: {e}"))
}

/// Remove every GridLock-Throttle-* policy from the ActiveStore. Also the
/// revert of the restore manifest's QosThrottlePolicies entry.
pub fn remove_qos_policies() -> Result<(), String> {
    let (out, err, ok) = crate::util::ps(QOS_OFF_PS);
    let count = out.lines().last().and_then(|l| l.trim().parse::<usize>().ok());
    if ok && count == Some(0) {
        Ok(())
    } else if err.is_empty() {
        Err(format!("{} GridLock QoS policies are still present", count.map_or("Some".into(), |c| c.to_string())))
    } else {
        Err(err)
    }
}

fn apply_qos(on: bool, mbps: Option<f64>) -> Value {
    if !crate::regcore::is_elevated() {
        return admin_err();
    }
    debug_assert!(QOS_ON_PS.contains(QOS_PREFIX) && QOS_OFF_PS.contains(QOS_PREFIX) && QOS_READ_PS.contains(QOS_PREFIX));
    if !on {
        let r = crate::restore::restore_one_sync(QOS_ID.into());
        let res = if r["ok"] == json!(true) { Ok(()) } else { remove_qos_policies() };
        return match res {
            Ok(()) => json!({ "ok": true, "msg": "GridLock upload throttles removed", "error": "", "state": { "count": 0, "bps": Value::Null } }),
            Err(e) => json!({ "ok": false, "error": e, "state": Value::Null }),
        };
    }
    let Some(m) = mbps.filter(|m| m.is_finite() && *m > 0.0) else {
        return json!({ "ok": false, "error": "Run a complete latency test first so the throttle can be set from your measured upload speed." });
    };
    let apps = qos_running();
    if apps.is_empty() {
        return json!({ "ok": false, "error": "None of the listed bulk uploaders is running right now, so there is nothing to throttle. Nothing was changed." });
    }
    let rate = qos_rate_bps(m, apps.len());
    // Restore Points' "restore all" removes these policies through this entry.
    if let Err(e) = crate::restore::capture(QOS_ID, "GridLock QoS throttle policies (ActiveStore)", crate::restore::RestoreTarget::QosThrottlePolicies {}, false) {
        return json!({ "ok": false, "error": format!("Couldn't save a restore point, so nothing was changed: {e}") });
    }
    // All-or-nothing: start clean, create, read back; any failure removes every
    // GridLock policy again.
    let fail = |why: String| {
        let undo = match crate::restore::restore_one_sync(QOS_ID.into()) {
            r if r["ok"] == json!(true) => Ok(()),
            _ => remove_qos_policies(),
        };
        let tail = match undo {
            Ok(()) => "Every GridLock throttle policy was removed again.".to_string(),
            Err(e) => format!("Removing the policies also failed ({e}); restart Windows to clear them."),
        };
        json!({ "ok": false, "error": format!("{why}. {tail}"), "state": Value::Null })
    };
    if let Err(e) = remove_qos_policies() {
        return fail(format!("Couldn't clear old policies: {e}"));
    }
    let (_, err, ok) = crate::util::ps_env(QOS_ON_PS, &[("GL_RATE", &rate.to_string()), ("GL_APPS", &apps.join(","))]);
    if !ok {
        return fail(if err.is_empty() { "Creating the policies failed".into() } else { err });
    }
    match read_qos().and_then(|got| verify_qos(&apps, rate, &got)) {
        Ok(()) => {
            let per = rate as f64 / 1e6;
            json!({
                "ok": true,
                "msg": format!(
                    "Uploads from {} limited to {per:.1} Mbps each (one 85% budget of {m:.0} Mbps, shared) until Windows restarts. It doesn't cover other devices or apps started later. Re-run the test to see if it helped.",
                    apps.join(", ")
                ),
                "error": "",
                "state": { "count": apps.len(), "bps": rate },
            })
        }
        Err(e) => fail(format!("The policies didn't read back as created: {e}")),
    }
}

/// Apply or revert one of the panel's evidence-based switches. `id` selects a
/// fixed action; `mbps` (the last measured speed) only sizes the cap.
#[tauri::command]
pub async fn latency_apply(id: String, on: bool, mbps: Option<f64>) -> Value {
    crate::util::blocking(move || match id.as_str() {
        "do_cap" => apply_do_cap(on, mbps),
        "wifi_power" => apply_wifi_power(on),
        "qos_upload" => apply_qos(on, mbps),
        _ => json!({ "ok": false, "error": "Unknown latency action" }),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grades_follow_waveform_thresholds() {
        assert_eq!(grade_for(0.0), "A+");
        assert_eq!(grade_for(4.9), "A+");
        assert_eq!(grade_for(5.0), "A");
        assert_eq!(grade_for(29.9), "A");
        assert_eq!(grade_for(30.0), "B");
        assert_eq!(grade_for(59.9), "B");
        assert_eq!(grade_for(60.0), "C");
        assert_eq!(grade_for(199.0), "C");
        assert_eq!(grade_for(200.0), "D");
        assert_eq!(grade_for(399.9), "D");
        assert_eq!(grade_for(400.0), "F");
        assert_eq!(grade_for(5000.0), "F");
    }

    #[test]
    fn overall_grade_uses_worse_direction_and_loss_cap() {
        assert_eq!(overall_grade(Some(3.0), Some(120.0), 0.0), Some(("C", false)));
        assert_eq!(overall_grade(Some(250.0), Some(10.0), 0.0), Some(("D", false)));
        assert_eq!(overall_grade(None, None, 0.0), None);
        // >2% loss under load caps a good grade at C, but never improves a bad one.
        assert_eq!(overall_grade(Some(2.0), Some(3.0), 5.0), Some(("C", true)));
        assert_eq!(overall_grade(Some(2.0), Some(3.0), 2.0), Some(("A+", false)));
        assert_eq!(overall_grade(Some(450.0), Some(3.0), 9.0), Some(("F", false)));
    }

    #[test]
    fn overall_grade_is_incomplete_with_a_missing_direction() {
        // Half a test is not an A+: one direction missing/invalid → no grade.
        assert_eq!(overall_grade(Some(2.0), None, 0.0), None);
        assert_eq!(overall_grade(None, Some(2.0), 0.0), None);
        assert_eq!(overall_grade(None, Some(500.0), 50.0), None);
    }

    #[test]
    fn percentile_interpolates() {
        let v = [10.0, 20.0, 30.0, 40.0];
        assert_eq!(percentile(&v, 0.0), Some(10.0));
        assert_eq!(percentile(&v, 1.0), Some(40.0));
        assert_eq!(percentile(&v, 0.5), Some(25.0));
        assert!((percentile(&v, 0.9).unwrap() - 37.0).abs() < 1e-9);
        assert_eq!(percentile(&[7.0], 0.9), Some(7.0));
        assert_eq!(percentile(&[], 0.5), None);
    }

    #[test]
    fn jitter_is_mean_abs_consecutive_difference() {
        assert_eq!(jitter(&[Some(10.0), Some(12.0), Some(9.0), Some(9.0)]), Some((2.0 + 3.0 + 0.0) / 3.0));
        assert_eq!(jitter(&[Some(5.0)]), None);
    }

    #[test]
    fn jitter_does_not_bridge_gaps() {
        // 10 → (gap) → 100 must NOT count as a 90 ms step: only 10→12 and 100→104.
        let j = jitter(&[Some(10.0), Some(12.0), None, Some(100.0), Some(104.0)]).unwrap();
        assert_eq!(j, (2.0 + 4.0) / 2.0);
        assert_eq!(jitter(&[Some(10.0), None, Some(20.0)]), None);
        // phase_stats uses the same rule with errors/skips as gaps.
        let s = phase_stats(&[Probe::Ok(10.0), Probe::Error, Probe::Ok(50.0), Probe::Ok(52.0), Probe::Skipped, Probe::Ok(1.0)]);
        assert_eq!(s.jitter, Some(2.0));
    }

    #[test]
    fn classify_failure_separates_timeouts_from_errors() {
        let t = Duration::from_millis(1000);
        assert_eq!(classify_failure(false, Duration::from_millis(3), t), Probe::Error);
        assert_eq!(classify_failure(true, Duration::from_millis(1004), t), Probe::Timeout(1004.0));
        // A timeout reported slightly early still counts as at least the timeout.
        assert_eq!(classify_failure(true, Duration::from_millis(990), t), Probe::Timeout(1000.0));
        // An unclassified failure that took ~the whole timeout is a timeout.
        assert_eq!(classify_failure(false, Duration::from_millis(950), t), Probe::Timeout(1000.0));
    }

    #[test]
    fn phase_stats_timeouts_vs_errors() {
        let s = phase_stats(&[Probe::Ok(10.0), Probe::Ok(20.0), Probe::Timeout(1200.0), Probe::Ok(30.0), Probe::Error, Probe::Error, Probe::Skipped]);
        assert_eq!(s.samples, 4, "answered + lost; errors and skips excluded");
        assert_eq!(s.answered, 3);
        assert_eq!(s.lost, 1);
        assert_eq!(s.errors, 2);
        assert_eq!(s.skipped, 1);
        assert_eq!(s.loss_pct, 25.0, "errors are not loss");
        assert_eq!(s.min, Some(10.0));
        assert_eq!(s.mean, Some(20.0));
        // Timeout at its real elapsed time: sorted [10,20,30,1200].
        assert_eq!(s.p50, Some(25.0));
        assert_eq!(s.max, Some(1200.0));
        assert!(s.p90.unwrap() > 30.0);
        assert_eq!(s.p99, None);
        // Errors alone never invent latency.
        let e = phase_stats(&[Probe::Ok(10.0), Probe::Error, Probe::Error]);
        assert_eq!(e.p90, Some(10.0));
        assert_eq!(e.loss_pct, 0.0);
        let empty = phase_stats(&[]);
        assert_eq!(empty.p50, None);
        assert_eq!(empty.loss_pct, 0.0);
        let all_lost = phase_stats(&[Probe::Timeout(1000.0), Probe::Timeout(1000.0)]);
        assert_eq!(all_lost.p50, None);
        assert_eq!(all_lost.loss_pct, 100.0);
    }

    #[test]
    fn p99_needs_200_samples() {
        let few: Vec<Probe> = (0..199).map(|i| Probe::Ok(i as f64)).collect();
        assert_eq!(phase_stats(&few).p99, None);
        let many: Vec<Probe> = (0..200).map(|i| Probe::Ok(i as f64)).collect();
        assert!(phase_stats(&many).p99.is_some());
    }

    #[test]
    fn spikes_are_counted_and_isolated_runs_detected() {
        let th = 20.0 + SPIKE_MS;
        let seq = [
            Probe::Ok(20.0), Probe::Ok(150.0), Probe::Ok(21.0), // isolated 1-run
            Probe::Ok(20.0), Probe::Ok(200.0), Probe::Timeout(1000.0), Probe::Ok(19.0), // isolated 2-run
            Probe::Ok(80.0), Probe::Ok(90.0), Probe::Ok(95.0), Probe::Ok(99.0), Probe::Ok(20.0), // 4-run: sustained
            Probe::Ok(200.0), // at the end: no normal after
        ];
        assert_eq!(count_spikes(&seq, th), 8);
        assert_eq!(isolated_spike_runs(&seq, th), 2);
        // A run next to an error isn't "bordered by normal".
        assert_eq!(isolated_spike_runs(&[Probe::Ok(20.0), Probe::Ok(200.0), Probe::Error], th), 0);
    }

    // Probes belong to the phase they STARTED in, even if they finished later.
    #[test]
    fn window_uses_start_timestamps() {
        let s: Samples = Arc::new(Mutex::new(vec![
            (4_990, Probe::Timeout(1000.0)), // started at idle end, finished in download
            (5_100, Probe::Ok(40.0)),
            (4_900, Probe::Ok(10.0)),
            (5_000, Probe::Ok(30.0)),
        ]));
        assert_eq!(window(&s, 0, 5_000), vec![Probe::Ok(10.0), Probe::Timeout(1000.0)]);
        assert_eq!(window(&s, 5_000, 6_000), vec![Probe::Ok(30.0), Probe::Ok(40.0)]);
    }

    #[test]
    fn direction_validity_rules() {
        // A healthy direction: 10 s, 100 MB, 80 Mbps, 95 probes.
        assert!(direction_reasons("download", true, "done", 10_000, 100_000_000, Some(80.0), 95).is_empty());
        // Too little data / too slow.
        let r = direction_reasons("upload", true, "done", 10_000, 500_000, Some(0.4), 95);
        assert_eq!(r.len(), 2, "{r:?}");
        assert!(r[0].contains("0.5 MB") && r[1].contains("0.40 Mbps"), "{r:?}");
        assert!(r[1].starts_with("Upload"), "sentence case: {r:?}");
        // Cut short by the data cap below 6 s: says so.
        let r = direction_reasons("download", true, "capped", 3_000, 900_000_000, Some(2400.0), 28);
        assert!(r.iter().any(|s| s.contains("3.0 s") && s.contains("data cap")), "{r:?}");
        assert!(r.iter().any(|s| s.contains("28 latency probes")), "{r:?}");
        // Deadline.
        let r = direction_reasons("upload", true, "deadline", 4_000, 50_000_000, Some(100.0), 40);
        assert!(r.iter().any(|s| s.contains("40-second")), "{r:?}");
        // Boundaries are inclusive.
        assert!(direction_reasons("upload", true, "done", MIN_MEASURE_MS, MIN_LOAD_BYTES, Some(MIN_LOAD_MBPS), MIN_ANSWERED).is_empty());
        // No throughput figure / didn't run.
        assert!(!direction_reasons("upload", true, "done", 10_000, 5_000_000, None, 90).is_empty());
        let r = direction_reasons("upload", false, "", 0, 0, None, 0);
        assert_eq!(r.len(), 1);
        assert!(r[0].contains("didn't run"));
    }

    #[test]
    fn still_climbing_rule() {
        assert!(still_climbing(50.0, 60.0));
        assert!(!still_climbing(50.0, 57.0));
        assert!(!still_climbing(0.0, 10.0));
    }

    #[test]
    fn bottleneck_localisation_is_conservative() {
        assert_eq!(locate_bottleneck(None, Some(1.0)), "unknown");
        assert_eq!(locate_bottleneck(Some(12.0), Some(1.0)), "none");
        assert_eq!(locate_bottleneck(Some(150.0), Some(2.0)), "router");
        assert_eq!(locate_bottleneck(Some(100.0), Some(25.0)), "router");
        assert_eq!(locate_bottleneck(Some(150.0), None), "unknown");
        assert_eq!(locate_bottleneck(Some(80.0), Some(70.0)), "lan");
        assert_eq!(locate_bottleneck(Some(200.0), Some(60.0)), "both");
        // The old "g >= a/2" rule called these lan; now they're not clear enough.
        assert_eq!(locate_bottleneck(Some(40.0), Some(20.0)), "unknown");
        assert_eq!(locate_bottleneck(Some(60.0), Some(25.0)), "unknown");
    }

    #[test]
    fn bottleneck_per_direction_uses_matching_gateway_figure() {
        // Download: big internet rise, gateway flat → router. Upload: small.
        assert_eq!(worse_direction_bottleneck((Some(150.0), Some(3.0)), (Some(10.0), Some(60.0))), ("router", Some("download")));
        // Upload is worse and its own gateway figure rose with it → lan, even
        // though the download gateway was flat (no cross-direction maxing).
        assert_eq!(worse_direction_bottleneck((Some(40.0), Some(1.0)), (Some(90.0), Some(80.0))), ("lan", Some("upload")));
        assert_eq!(worse_direction_bottleneck((None, None), (None, None)), ("unknown", None));
        assert_eq!(worse_direction_bottleneck((None, None), (Some(120.0), None)), ("unknown", Some("upload")));
    }

    #[test]
    fn vpn_and_medium_detection() {
        assert!(is_vpn_like(IF_TYPE_TUNNEL, "Anything", "x"));
        assert!(is_vpn_like(IF_TYPE_PROP_VIRTUAL, "WireGuard Tunnel", "wg0"));
        assert!(is_vpn_like(IF_TYPE_ETHERNET, "TAP-Windows Adapter V9", "Ethernet 3"));
        assert!(is_vpn_like(IF_TYPE_ETHERNET, "Tailscale Tunnel", "Tailscale"));
        assert!(is_vpn_like(IF_TYPE_ETHERNET, "ZeroTier Virtual Port", "ZeroTier One"));
        assert!(is_vpn_like(IF_TYPE_ETHERNET, "Some Corp VPN Adapter", "x"));
        assert!(!is_vpn_like(IF_TYPE_ETHERNET, "Intel(R) Ethernet Controller I225-V", "Ethernet"));
        assert!(!is_vpn_like(IF_TYPE_WIFI, "Intel(R) Wi-Fi 6E AX211 160MHz", "Wi-Fi"));
        // "tun"/"tap" only as whole words.
        assert!(!is_vpn_like(IF_TYPE_ETHERNET, "Realtek Tuned Gaming Adapter", "Ethernet"));
        assert_eq!(medium_for(IF_TYPE_WIFI), "wifi");
        assert_eq!(medium_for(IF_TYPE_ETHERNET), "ethernet");
        assert_eq!(medium_for(IF_TYPE_TUNNEL), "tunnel");
        assert_eq!(medium_for(24), "other");
    }

    #[test]
    fn trace_colo_parses() {
        let body = "fl=12f\nh=speed.cloudflare.com\nip=1.2.3.4\nts=1.0\ncolo=FRA\nhttp=http/1.1\n";
        assert_eq!(parse_trace_colo(body), Some("FRA".into()));
        assert_eq!(parse_trace_colo("colo=\n"), None);
        assert_eq!(parse_trace_colo("nothing"), None);
        assert_eq!(parse_trace_colo("colo=<script>"), Some("script".into()));
    }

    const NETSH_W11: &str = "\r\nThere is 1 interface on the system:\r\n\r\n    Name                   : Wi-Fi\r\n    Description            : Intel(R) Wi-Fi 6E AX211 160MHz\r\n    GUID                   : 0b1c1d1e-0000-1111-2222-333344445555\r\n    Physical address       : aa:bb:cc:dd:ee:ff\r\n    Interface type         : Primary\r\n    State                  : connected\r\n    SSID                   : Home: 5G\r\n    AP BSSID               : 11:22:33:44:55:66\r\n    Band                   : 5 GHz\r\n    Channel                : 36\r\n    Network type           : Infrastructure\r\n    Radio type             : 802.11ax\r\n    Authentication         : WPA2-Personal\r\n    Cipher                 : CCMP\r\n    Connection mode        : Auto Connect\r\n    Receive rate (Mbps)    : 1201\r\n    Transmit rate (Mbps)   : 960.5\r\n    Signal                 : 88% \r\n    Profile                : Home\r\n\r\n    Hosted network status  : Not available\r\n";

    #[test]
    fn netsh_parser_reads_windows11_output() {
        let v = parse_netsh_wlan(NETSH_W11);
        assert_eq!(v.len(), 1);
        let w = &v[0];
        assert_eq!(w.name, "Wi-Fi");
        assert_eq!(w.description, "Intel(R) Wi-Fi 6E AX211 160MHz");
        assert!(w.connected);
        assert_eq!(w.band.as_deref(), Some("5 GHz"));
        assert_eq!(w.channel, Some(36));
        assert_eq!(w.radio_type.as_deref(), Some("802.11ax"));
        assert_eq!(w.signal_pct, Some(88));
        assert_eq!(w.rx_mbps, Some(1201.0));
        assert_eq!(w.tx_mbps, Some(960.5));
    }

    #[test]
    fn netsh_parser_handles_win10_disconnected_and_junk() {
        let win10 = "    Name                   : WLAN\n    State                  : connected\n    Channel                : 6\n    Signal                 : 41%\n    Name                   : WLAN 2\n    State                  : disconnected\n";
        let v = parse_netsh_wlan(win10);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].band.as_deref(), Some("2.4 GHz"));
        assert_eq!(v[0].signal_pct, Some(41));
        assert!(!v[1].connected);
        assert_eq!(v[1].band, None);
        // Location-permission notice / localised output / garbage → nothing, no panic.
        assert!(parse_netsh_wlan("Network shell commands need location permission to access WLAN information.").is_empty());
        assert!(parse_netsh_wlan("    Nom : Wi-Fi\n    État : connecté").is_empty());
        assert!(parse_netsh_wlan("").is_empty());
        let bad = parse_netsh_wlan("Name : x\nSignal : 250%\nChannel : abc\nReceive rate (Mbps) : n/a");
        assert_eq!(bad[0].signal_pct, None);
        assert_eq!(bad[0].channel, None);
        assert_eq!(bad[0].rx_mbps, None);
    }

    #[test]
    fn band_label_rules() {
        assert_eq!(band_label(Some("2.4 GHz"), Some(1)).as_deref(), Some("2.4 GHz"));
        assert_eq!(band_label(Some("6 GHz"), Some(5)).as_deref(), Some("6 GHz"));
        assert_eq!(band_label(None, Some(149)).as_deref(), Some("5 GHz"));
        assert_eq!(band_label(None, Some(200)), None);
        assert_eq!(band_label(None, None), None);
    }

    #[test]
    fn caps_are_sized_from_measured_speed() {
        assert_eq!(do_cap_kbps(100.0), 10_000); // 100 Mbps = 12 500 kB/s, ×0.8
        assert_eq!(do_cap_kbps(0.0), 100); // clamped to 1 Mbps
        // One 85% budget shared by the throttled apps.
        assert_eq!(qos_rate_bps(20.0, 1), 17_000_000);
        assert_eq!(qos_rate_bps(20.0, 4), 4_250_000);
        assert_eq!(qos_rate_bps(20.0, 0), 17_000_000);
        assert_eq!(qos_rate_bps(f64::INFINITY, 1), 8_500_000_000);
    }

    #[test]
    fn qos_readback_must_match_exactly() {
        let p = |n: &str, a: &str, b: u64| QosPolicy { name: n.into(), app: a.into(), bps: b };
        let apps = ["obs64.exe", "OneDrive.exe"];
        let good = [p("GridLock-Throttle-obs64", "obs64.exe", 5), p("GridLock-Throttle-OneDrive", "onedrive.exe", 5)];
        assert_eq!(verify_qos(&apps, 5, &good), Ok(()));
        assert!(verify_qos(&apps, 5, &good[..1]).is_err(), "missing one");
        assert!(verify_qos(&apps[..1], 5, &good).is_err(), "extra one");
        assert!(verify_qos(&apps, 6, &good).is_err(), "wrong rate");
        let wrong_app = [p("GridLock-Throttle-obs64", "evil.exe", 5), good[1].clone()];
        assert!(verify_qos(&apps, 5, &wrong_app).is_err(), "wrong app");
        assert_eq!(qos_policy_name("obs64.exe"), "GridLock-Throttle-obs64");
        let parsed: Vec<QosPolicy> =
            serde_json::from_str(r#"[{"name":"GridLock-Throttle-obs64","app":"obs64.exe","bps":5}]"#).unwrap();
        assert_eq!(parsed, vec![good[0].clone()]);
    }

    #[test]
    fn do_key_is_writable_through_regcore() {
        assert!(crate::regcore::is_allowed(DO_KEY));
        assert!(!crate::watchdog::is_protected_reg_write(DO_KEY, DO_BG));
        assert!(!crate::watchdog::is_protected_reg_write(DO_KEY, DO_FG));
    }

    #[test]
    fn qos_app_list_is_plain_exe_names() {
        for a in QOS_APPS {
            assert!(a.ends_with(".exe"));
            assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-'), "{a}");
        }
    }
}
