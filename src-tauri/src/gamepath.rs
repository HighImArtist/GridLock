// ════════════════════════════════════════════════════════════
// Game-path A/B test — does a change lower the delay to YOUR game server?
// ════════════════════════════════════════════════════════════
// The bufferbloat test (latency.rs) measures a Cloudflare edge. This measures
// the server a game actually talks to, so a change can be judged on the path
// that matters. One call runs ONE round; the UI runs rounds in an ABBA order
// (A B B A A B …), asks the user to switch condition between them, and compares
// the rounds (src/panels/gamePathModel.ts).
//
// A round: ping the server every 100 ms (ICMP echo, or a TCP connect to a port
// it accepts) for 20 s. Optionally GridLock loads the line through Cloudflare
// while it does (3 s ramp first, not measured). With no GridLock load, the
// background is whatever the PC is doing: start a real download yourself to test
// that case. Each round also records what could make rounds unequal: the adapter
// traffic, GridLock's own load speed, CPU, the network path, and the Windows
// settings the Network panel can change, read BEFORE the round starts.
//
// What it is NOT: game packet delivery, tick or input lag. Ping and TCP
// connects are answered by the server's OS, and many game servers rate-limit
// or drop ping. The same limits apply to A and B, so the comparison stays fair;
// absolute "loss" may be the server's rate limit, not the network.
//
// Safety: shares latency.rs's one-test-at-a-time lock and Cancel, 40 s cap per
// round, 10 probes/s to one address (no scanning: one host, one port).

use crate::latency::{self, CpuMeter, PhaseStats, PathInfo, Probe, Samples};
use serde::Serialize;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const RAMP: Duration = Duration::from_millis(3000);
const MEASURE: Duration = Duration::from_millis(20_000);
const HARD_CAP: Duration = Duration::from_secs(40);
/// Answered probes a round needs (of ~200 slots). Fewer and the median rests
/// on too little, or the server is rate-limiting the probes.
pub const MIN_ROUND_ANSWERED: usize = 100;
/// GridLock's background load must move at least this much in the measured
/// window, or the round didn't have the load it claims.
const MIN_LOAD_BYTES: u64 = 2_000_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Method {
    Icmp,
    Tcp,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LoadKind {
    None,
    Download,
    Upload,
}

impl LoadKind {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(LoadKind::None),
            "download" => Some(LoadKind::Download),
            "upload" => Some(LoadKind::Upload),
            _ => None,
        }
    }
}

/// Split "host", "host:port", "[v6]:port", "1.2.3.4:port" or a bare IPv6
/// literal into (host, port). Hostnames are plain ASCII DNS names only; no
/// scheme, path or spaces. The address itself is checked after resolving.
pub fn parse_target(input: &str) -> Result<(String, Option<u16>), String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("Enter the game server's address".into());
    }
    if s.len() > 260 || s.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#')) {
        return Err("Enter just an address like 203.0.113.7 or eu.server.example.com, optionally with :port".into());
    }
    let port = |p: &str| -> Result<u16, String> {
        match p.parse::<u16>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("'{p}' isn't a valid port (1–65535)")),
        }
    };
    // [v6] or [v6]:port
    if let Some(rest) = s.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']').ok_or("Missing ']' after the IPv6 address")?;
        addr.parse::<Ipv6Addr>().map_err(|_| format!("'{addr}' isn't an IPv6 address"))?;
        let p = match tail {
            "" => None,
            t => Some(port(t.strip_prefix(':').ok_or("Expected ':port' after ']'")?)?),
        };
        return Ok((addr.to_string(), p));
    }
    // Bare IPv6 (two or more colons, no brackets): no port possible.
    if s.matches(':').count() >= 2 {
        let a = s.parse::<Ipv6Addr>().map_err(|_| format!("'{s}' isn't an IPv6 address (use [address]:port to add a port)"))?;
        return Ok((a.to_string(), None));
    }
    let (host, p) = match s.split_once(':') {
        Some((h, p)) => (h, Some(port(p)?)),
        None => (s, None),
    };
    let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !l.starts_with('-') && !l.ends_with('-');
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.len() > 253 || !host.split('.').all(label_ok) {
        return Err(format!("'{host}' isn't a valid host name or IP address"));
    }
    Ok((host.to_ascii_lowercase(), p))
}

/// Addresses that can't be a game server: this PC, nothing, or a group.
pub fn usable_addr(ip: IpAddr) -> Result<(), String> {
    let bad = match ip {
        IpAddr::V4(v) => v.is_unspecified() || v.is_loopback() || v.is_multicast() || v.is_broadcast(),
        IpAddr::V6(v) => v.is_unspecified() || v.is_loopback() || v.is_multicast(),
    };
    if bad {
        Err(format!("{ip} isn't a server address (it's this PC, a broadcast or a multicast group)"))
    } else {
        Ok(())
    }
}

/// Resolve to the address every round will use. ICMP needs IPv4; TCP prefers it
/// too, so the route lookup (path, adapter counters) works.
fn resolve(host: &str, port: u16, method: Method) -> Result<IpAddr, String> {
    let addrs: Vec<IpAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("Couldn't resolve {host}: {e}"))?
        .map(|a| a.ip())
        .collect();
    let v4 = addrs.iter().find(|a| a.is_ipv4()).copied();
    let ip = match method {
        Method::Icmp => v4.ok_or_else(|| format!("{host} has no IPv4 address; ping here is IPv4 only. Use TCP for an IPv6 server."))?,
        Method::Tcp => v4.or_else(|| addrs.first().copied()).ok_or_else(|| format!("{host} has no address"))?,
    };
    usable_addr(ip)?;
    Ok(ip)
}

/// Why a finished round can't be compared (empty = usable).
pub fn round_problems(s: &PhaseStats, load: LoadKind, load_bytes: Option<u64>, method: Method) -> Vec<String> {
    let mut v = Vec::new();
    if s.answered == 0 {
        v.push(match method {
            Method::Icmp => "The server didn't answer ping. Many game servers block it: try TCP with a port the server accepts, or another server in the same region.".to_string(),
            Method::Tcp => "The server didn't accept a TCP connection on that port. Check the port, or use ping.".to_string(),
        });
        return v;
    }
    if s.answered < MIN_ROUND_ANSWERED {
        v.push(format!(
            "Only {} of {} probes were answered (needs {MIN_ROUND_ANSWERED}). The server may be rate-limiting them; try TCP or another server in the same region.",
            s.answered, s.scheduled
        ));
    }
    v.extend(latency::coverage_reasons("the round", s, MIN_ROUND_ANSWERED).into_iter().filter(|r| !r.starts_with("only ")).map(|r| {
        let mut c = r.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str() + ".").unwrap_or_default()
    }));
    if s.at_least.p50 {
        v.push("More than half the probes got no answer, so the median isn't known.".into());
    }
    if load != LoadKind::None && load_bytes.unwrap_or(0) < MIN_LOAD_BYTES {
        v.push("GridLock's background load barely ran (Cloudflare may have refused it), so this round didn't have the load it was meant to.".into());
    }
    v
}

#[derive(Serialize, Clone, Debug)]
pub struct GameRound {
    pub ok: bool,
    /// What the user typed, and the address every round uses.
    pub target: String,
    pub ip: String,
    pub method: &'static str,
    pub port: Option<u16>,
    pub load: &'static str,
    pub started_at: u64,
    pub measure_ms: u64,
    pub stats: PhaseStats,
    /// GridLock's own load in the measured window (None: no load requested).
    pub load_mbps: Option<f64>,
    /// Everything on the adapter carrying the route, in / out, Mbps.
    pub iface_in_mbps: Option<f64>,
    pub iface_out_mbps: Option<f64>,
    pub cpu_pct: Option<f32>,
    pub path: PathInfo,
    /// The Windows settings the Network panel can change, read before the round.
    pub settings: Value,
    pub problems: Vec<String>,
}

#[derive(Serialize, Clone)]
struct Progress {
    stage: &'static str,
    ms: u64,
    total_ms: u64,
    rtt_ms: Option<f64>,
    mbps: Option<f64>,
}

/// One snapshot of what GridLock can see and change. Unknowns stay null.
fn settings_snapshot() -> Value {
    let qos = latency::read_qos().ok().map(|v| v.len());
    let wp = latency::wifi_power();
    let dc = latency::do_state();
    json!({
        "autotuning": latency::read_autotune().ok().map(|a| a.level),
        "do_background_kbps": dc["background_kbps"],
        "do_foreground_kbps": dc["foreground_kbps"],
        "qos_policies": qos,
        "wifi_power_ac": wp["ac"],
        "wifi_power_dc": wp["dc"],
    })
}

fn mbps(bytes: u64, ms: u64) -> Option<f64> {
    (ms > 0).then(|| bytes as f64 * 8.0 / (ms as f64 / 1000.0) / 1e6)
}

fn run_round(app: &AppHandle, target: &str, method: Method, port: Option<u16>, load: LoadKind) -> Result<GameRound, (bool, String)> {
    let (host, typed_port) = parse_target(target).map_err(|e| (false, e))?;
    let port = typed_port.or(port);
    if method == Method::Tcp && port.is_none() {
        return Err((false, "TCP needs a port: add it to the address (host:port) or the port field.".into()));
    }
    let ip = resolve(&host, port.unwrap_or(0), method).map_err(|e| (false, e))?;

    let if_index = match ip {
        IpAddr::V4(v4) => latency::route_v4(v4).map(|(i, _)| i),
        IpAddr::V6(_) => None,
    };
    let path = if_index.map(latency::path_info).unwrap_or_default();
    let settings = settings_snapshot();
    if load != LoadKind::None {
        if let Some(left) = latency::rate_limit_remaining() {
            return Err((false, latency::rate_limit_refusal(left)));
        }
    }
    let cf = match load {
        LoadKind::None => None,
        _ => Some(latency::resolve_host().map_err(|e| (false, format!("Background load: {e}")))?),
    };

    let t_start = Instant::now();
    let deadline = t_start + HARD_CAP;
    let started_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let samples: Samples = Arc::new(Mutex::new(Vec::with_capacity(300)));
    let stop = Arc::new(AtomicBool::new(false));
    let probe = match method {
        Method::Icmp => match ip {
            IpAddr::V4(v4) => latency::icmp_probe(v4),
            IpAddr::V6(_) => return Err((false, "Ping here is IPv4 only".into())),
        },
        Method::Tcp => latency::tcp_probe(SocketAddr::new(ip, port.unwrap_or(0))),
    };
    let t0 = Instant::now();
    let sched = latency::spawn_scheduler(t0, stop.clone(), samples.clone(), probe);
    let running_load = cf.map(|a| match load {
        LoadKind::Upload => latency::start_upload(a.ip()),
        _ => latency::start_download(a.ip()),
    });
    let ramp = if running_load.is_some() { RAMP } else { Duration::ZERO };
    let mut cpu = CpuMeter::new();

    let load_bytes = || running_load.as_ref().map(|l| l.sh.bytes.load(Ordering::Relaxed));
    let octets = || if_index.and_then(latency::if_octets);
    let mut start_mark: Option<(u64, Option<u64>, Option<(u64, u64)>)> = None;
    let mut last_emit: Option<Instant> = None;
    let mut last_b = (Instant::now(), load_bytes().unwrap_or(0));
    let outcome: Result<(), (bool, String)> = loop {
        let el = t0.elapsed();
        if latency::CANCEL.load(Ordering::Relaxed) {
            break Err((true, "Cancelled".into()));
        }
        if Instant::now() >= deadline {
            break Err((false, "The round hit its 40-second limit".into()));
        }
        if el >= ramp && start_mark.is_none() {
            start_mark = Some((t0.elapsed().as_millis() as u64, load_bytes(), octets()));
        }
        if el >= ramp + MEASURE {
            break Ok(());
        }
        if let Some(l) = &running_load {
            if l.sh.rate_limited.load(Ordering::Relaxed) {
                break Err((false, latency::rate_limit_message(latency::note_rate_limit(&l.sh))));
            }
        }
        cpu.tick();
        if last_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
            let rate = load_bytes().map(|b| {
                let dt = last_b.0.elapsed().as_secs_f64().max(0.001);
                let v = b.saturating_sub(last_b.1) as f64 * 8.0 / dt / 1e6;
                last_b = (Instant::now(), b);
                v
            });
            let (stage, ms, total) = if el < ramp { ("ramp", el, ramp) } else { ("measure", el - ramp, MEASURE) };
            let _ = app.emit(
                "gamepath_progress",
                Progress { stage, ms: ms.as_millis() as u64, total_ms: total.as_millis() as u64, rtt_ms: latency::last_rtt(&samples), mbps: rate },
            );
            last_emit = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let end_ms = t0.elapsed().as_millis() as u64;
    let end_bytes = load_bytes();
    let end_oct = octets();
    let sh = running_load.map(|l| l.finish());
    stop.store(true, Ordering::Relaxed);
    let _ = sched.join();
    outcome?;

    let (m_ms, m_bytes, m_oct) = start_mark.unwrap_or((end_ms, end_bytes, end_oct));
    let window_ms = end_ms.saturating_sub(m_ms);
    let seq: Vec<Probe> = latency::window(&samples, m_ms, end_ms);
    let stats = latency::phase_stats(&seq);
    let window_load = sh.as_ref().map(|_| end_bytes.unwrap_or(0).saturating_sub(m_bytes.unwrap_or(0)));
    let (iface_in_mbps, iface_out_mbps) = match (m_oct, end_oct) {
        (Some(a), Some(b)) => (mbps(b.0.saturating_sub(a.0), window_ms), mbps(b.1.saturating_sub(a.1), window_ms)),
        _ => (None, None),
    };
    let problems = round_problems(&stats, load, window_load, method);
    Ok(GameRound {
        ok: true,
        target: target.trim().to_string(),
        ip: ip.to_string(),
        method: if method == Method::Icmp { "icmp" } else { "tcp" },
        port: if method == Method::Tcp { port } else { None },
        load: match load {
            LoadKind::None => "none",
            LoadKind::Download => "download",
            LoadKind::Upload => "upload",
        },
        started_at,
        measure_ms: window_ms,
        stats,
        load_mbps: window_load.and_then(|b| mbps(b, window_ms)),
        iface_in_mbps,
        iface_out_mbps,
        cpu_pct: cpu.mean(),
        path,
        settings,
        problems,
    })
}

/// Run one A/B round against a game server (≈20 s, 23 s with a GridLock load).
/// `target` is the address the user typed for the first round and the pinned IP
/// after that, so every round measures the same server. Streams
/// `gamepath_progress`; refused while any latency test runs.
#[tauri::command]
pub async fn gamepath_round(app: AppHandle, target: String, method: String, port: Option<u16>, load: String) -> Value {
    let method = match method.as_str() {
        "icmp" => Method::Icmp,
        "tcp" => Method::Tcp,
        _ => return json!({ "ok": false, "error": "Unknown probe method" }),
    };
    let Some(load) = LoadKind::parse(&load) else {
        return json!({ "ok": false, "error": "Unknown background load" });
    };
    if latency::RUNNING.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "busy": true, "error": "A latency test is already running." });
    }
    latency::CANCEL.store(false, Ordering::SeqCst);
    crate::util::blocking(move || {
        let _guard = latency::RunGuard;
        let out = match run_round(&app, &target, method, port, load) {
            Ok(r) => serde_json::to_value(r).unwrap_or_else(|e| json!({ "ok": false, "error": e.to_string() })),
            Err((cancelled, e)) => json!({ "ok": false, "cancelled": cancelled, "error": e }),
        };
        let _ = app.emit("gamepath_progress", Progress { stage: "done", ms: 0, total_ms: 0, rtt_ms: None, mbps: None });
        out
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn targets_are_parsed_strictly() {
        assert_eq!(parse_target(" 203.0.113.7 "), Ok(("203.0.113.7".into(), None)));
        assert_eq!(parse_target("203.0.113.7:27015"), Ok(("203.0.113.7".into(), Some(27015))));
        assert_eq!(parse_target("EU.Server.example.com."), Ok(("eu.server.example.com".into(), None)));
        assert_eq!(parse_target("[2001:db8::1]:3074"), Ok(("2001:db8::1".into(), Some(3074))));
        assert_eq!(parse_target("2001:db8::1"), Ok(("2001:db8::1".into(), None)));
        for bad in ["", "host:0", "host:70000", "http://x.com", "a b", "x.com/path", "-bad.com", "user@x.com", "[::1", "[zz]:1", "a..b"] {
            assert!(parse_target(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn non_server_addresses_are_refused() {
        assert!(usable_addr("127.0.0.1".parse().unwrap()).is_err());
        assert!(usable_addr("0.0.0.0".parse().unwrap()).is_err());
        assert!(usable_addr("255.255.255.255".parse().unwrap()).is_err());
        assert!(usable_addr("224.0.0.1".parse().unwrap()).is_err());
        assert!(usable_addr("::1".parse().unwrap()).is_err());
        assert!(usable_addr("192.168.1.20".parse().unwrap()).is_ok(), "a LAN server is a server");
        assert!(usable_addr(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7))).is_ok());
    }

    fn seq(ok: usize, lost: usize, err: usize) -> Vec<Probe> {
        let mut v = vec![Probe::Ok(20.0); ok];
        v.extend(vec![Probe::Timeout(1000.0); lost]);
        v.extend(vec![Probe::Error; err]);
        v
    }

    #[test]
    fn rounds_need_enough_answers_and_a_real_load() {
        let good = latency::phase_stats(&seq(195, 5, 0));
        assert!(round_problems(&good, LoadKind::None, None, Method::Icmp).is_empty());
        assert!(round_problems(&good, LoadKind::Download, Some(50_000_000), Method::Icmp).is_empty());
        // A load that didn't run makes the round unusable.
        assert_eq!(round_problems(&good, LoadKind::Upload, Some(10_000), Method::Icmp).len(), 1);
        // No answers at all: one clear reason, method-specific.
        let none = latency::phase_stats(&seq(0, 200, 0));
        let p = round_problems(&none, LoadKind::None, None, Method::Icmp);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("ping"));
        // Rate-limited: answered too few, median a lower bound.
        let thin = latency::phase_stats(&seq(80, 120, 0));
        let p = round_problems(&thin, LoadKind::None, None, Method::Tcp);
        assert!(p.iter().any(|r| r.contains("Only 80 of 200")));
        assert!(p.iter().any(|r| r.contains("median")));
        // Holes in the record (immediate failures) count against coverage.
        let holes = latency::phase_stats(&seq(120, 0, 80));
        assert!(round_problems(&holes, LoadKind::None, None, Method::Tcp).iter().any(|r| r.contains("gave no latency observation")));
    }
}
