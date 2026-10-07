// ════════════════════════════════════════════════════════════
// Network & Latency — a bufferbloat test plus evidence-based suggestions
// ════════════════════════════════════════════════════════════
// The test works the way Waveform's bufferbloat test does: latency is measured at
// idle, then while the line is saturated in each direction, and the grade is the
// latency ADDED under load (A+ <5 ms … F ≥400 ms), graded on the worse direction.
//
//   • Load: Cloudflare's public speed-test endpoints (speed.cloudflare.com
//     `__down` / `__up`, the same ones speed.cloudflare.com and Waveform use),
//     6 parallel download streams / 4 parallel upload streams. Nothing is posted
//     to Cloudflare's results endpoint.
//   • Internet probe: TCP connect time to the pinned Cloudflare edge IP every
//     100 ms (SYN/SYN-ACK is answered in the kernel and at the edge — no TLS, no
//     HTTP parsing, no CPU artefacts). A probe that takes >1 s counts as lost.
//   • Gateway probe: ICMP echo to the default gateway every 100 ms (IcmpSendEcho,
//     no admin). If the gateway's latency rises under load the delay is on the
//     Wi-Fi/LAN link; if only the internet probe rises it's the router/modem/ISP
//     queue, and router SQM is the fix.
//
// Safety: one test at a time (RUNNING), cancellable (CANCEL), hard 40 s cap,
// per-direction byte caps, honest User-Agent. Detection and the few Apply
// switches (Delivery Optimization caps, Wi-Fi adapter power saving, a QoS
// outbound throttle on known bulk uploaders) are all reversible: registry and
// power values go through regcore + the restore manifest; the QoS policies live
// in the non-persistent ActiveStore under a fixed `GridLock-Throttle-` prefix.

use serde::Serialize;
use serde_json::{json, Value};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const HOST: &str = "speed.cloudflare.com";
const UA: &str = concat!("GridLock/", env!("CARGO_PKG_VERSION"), " (bufferbloat test)");

const PROBE_EVERY: Duration = Duration::from_millis(100);
const PROBE_TIMEOUT: Duration = Duration::from_millis(1000);
/// Value a lost probe contributes to the percentiles (it waited at least this long).
const LOST_MS: f64 = 1000.0;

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

/// Cloudflare's jitter: mean absolute difference between consecutive samples.
pub fn jitter(seq: &[f64]) -> Option<f64> {
    if seq.len() < 2 {
        return None;
    }
    let sum: f64 = seq.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
    Some(sum / (seq.len() - 1) as f64)
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct PhaseStats {
    pub samples: usize,
    pub lost: usize,
    pub loss_pct: f64,
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    /// Only with ≥100 samples (fewer can't say anything about the 99th).
    pub p99: Option<f64>,
    pub min: Option<f64>,
    pub mean: Option<f64>,
    pub jitter: Option<f64>,
}

/// Stats over one phase's probes (`None` = lost). Lost probes count as LOST_MS
/// in the percentiles — they waited at least that long — but not in min/mean/
/// jitter, which describe the probes that answered.
pub fn phase_stats(samples: &[Option<f64>]) -> PhaseStats {
    let ok: Vec<f64> = samples.iter().flatten().copied().collect();
    let lost = samples.len() - ok.len();
    let mut all: Vec<f64> = samples.iter().map(|s| s.unwrap_or(LOST_MS)).collect();
    all.sort_by(|a, b| a.total_cmp(b));
    let has_ok = !ok.is_empty();
    PhaseStats {
        samples: samples.len(),
        lost,
        loss_pct: if samples.is_empty() { 0.0 } else { lost as f64 * 100.0 / samples.len() as f64 },
        p50: if has_ok { percentile(&all, 0.5) } else { None },
        p90: if has_ok { percentile(&all, 0.9) } else { None },
        p99: if has_ok && all.len() >= 100 { percentile(&all, 0.99) } else { None },
        min: ok.iter().copied().reduce(f64::min),
        mean: if has_ok { Some(ok.iter().sum::<f64>() / ok.len() as f64) } else { None },
        jitter: jitter(&ok),
    }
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
/// median says). Returns (grade, capped_by_loss); None when neither direction
/// produced a figure.
pub fn overall_grade(down_added: Option<f64>, up_added: Option<f64>, loaded_loss_pct: f64) -> Option<(&'static str, bool)> {
    let worst = match (down_added, up_added) {
        (Some(d), Some(u)) => d.max(u),
        (Some(x), None) | (None, Some(x)) => x,
        (None, None) => return None,
    };
    let g = grade_for(worst);
    if loaded_loss_pct > 2.0 {
        let gi = GRADE_ORDER.iter().position(|x| *x == g).unwrap_or(0);
        let ci = GRADE_ORDER.iter().position(|x| *x == "C").unwrap_or(3);
        if gi < ci {
            return Some(("C", true));
        }
    }
    Some((g, false))
}

/// Where the added delay builds up, from the internet probe's added latency and
/// the gateway probe's. "none" below 30 ms (grade A or better); "lan" when the
/// gateway itself slows down (the Wi-Fi/LAN hop is the queue); "router" when only
/// the path past the gateway slows (router/modem/ISP queue); "both" when each
/// adds ≥30 ms of its own; "unknown" without gateway data.
pub fn locate_bottleneck(inet_added: Option<f64>, gw_added: Option<f64>) -> &'static str {
    let Some(a) = inet_added else { return "unknown" };
    if a < 30.0 {
        return "none";
    }
    match gw_added {
        None => "unknown",
        Some(g) if g >= 30.0 && a - g >= 30.0 => "both",
        Some(g) if g >= 30.0 || g >= a * 0.5 => "lan",
        Some(_) => "router",
    }
}

/// `colo=` from Cloudflare's /cdn-cgi/trace (the edge PoP the test ran against).
pub fn parse_trace_colo(body: &str) -> Option<String> {
    body.lines()
        .find_map(|l| l.trim().strip_prefix("colo="))
        .map(|v| v.trim().chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>())
        .filter(|v| !v.is_empty())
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

// ── Probes ───────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct Sample {
    t_ms: u64,
    rtt: Option<f64>,
}

type Samples = Arc<Mutex<Vec<Sample>>>;

fn push(s: &Samples, t0: Instant, rtt: Option<f64>) {
    let t_ms = t0.elapsed().as_millis() as u64;
    if let Ok(mut v) = s.lock() {
        v.push(Sample { t_ms, rtt });
    }
}

/// Sleep to the next 100 ms slot (no catch-up burst after a slow probe).
fn pace(next: &mut Instant) {
    *next += PROBE_EVERY;
    let now = Instant::now();
    if *next > now {
        std::thread::sleep(*next - now);
    } else {
        *next = now;
    }
}

fn spawn_tcp_probe(addr: SocketAddr, t0: Instant, stop: Arc<AtomicBool>, out: Samples) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut next = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let start = Instant::now();
            let rtt = match TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) {
                Ok(s) => {
                    let ms = start.elapsed().as_secs_f64() * 1000.0;
                    drop(s);
                    Some(ms)
                }
                Err(_) => None,
            };
            push(&out, t0, rtt);
            pace(&mut next);
        }
    })
}

fn spawn_gateway_probe(gw: Ipv4Addr, t0: Instant, stop: Arc<AtomicBool>, out: Samples) -> JoinHandle<()> {
    use windows::Win32::NetworkManagement::IpHelper::{IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY};
    std::thread::spawn(move || {
        let Ok(handle) = (unsafe { IcmpCreateFile() }) else { return };
        let dest = u32::from_ne_bytes(gw.octets());
        let payload = [0x47u8; 32];
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 64];
        let mut next = Instant::now();
        while !stop.load(Ordering::Relaxed) {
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
            let ok = n > 0 && {
                let r = unsafe { std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
                r.Status == 0
            };
            // Timed here rather than from RoundTripTime, which is whole ms only.
            push(&out, t0, ok.then(|| start.elapsed().as_secs_f64() * 1000.0));
            pace(&mut next);
        }
        let _ = unsafe { IcmpCloseHandle(handle) };
    })
}

/// IPv4 default gateway (next hop of the best route to 1.1.1.1). None when the
/// route is on-link or there is no IPv4 route.
fn default_gateway() -> Option<Ipv4Addr> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    let dest = u32::from_ne_bytes([1, 1, 1, 1]);
    let mut row = MIB_IPFORWARDROW::default();
    let rc = unsafe { GetBestRoute(dest, None, &mut row) };
    if rc != 0 || row.dwForwardNextHop == 0 {
        return None;
    }
    Some(Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes()))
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

struct Load {
    stop: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    http_status: Arc<AtomicU16>,
    handles: Vec<JoinHandle<()>>,
}

impl Load {
    fn finish(self) {
        self.stop.store(true, Ordering::Relaxed);
        for h in self.handles {
            let _ = h.join();
        }
    }
}

fn note_err(e: &ureq::Error, status: &AtomicU16) {
    if let ureq::Error::Status(code, _) = e {
        status.store(*code, Ordering::Relaxed);
    }
}

fn start_download(ip: IpAddr) -> Load {
    let stop = Arc::new(AtomicBool::new(false));
    let bytes = Arc::new(AtomicU64::new(0));
    let http_status = Arc::new(AtomicU16::new(0));
    let url = format!("https://{HOST}/__down?bytes={DOWN_REQ_BYTES}");
    let handles = (0..DOWN_STREAMS)
        .map(|_| {
            let (stop, bytes, status, url) = (stop.clone(), bytes.clone(), http_status.clone(), url.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                let mut buf = vec![0u8; 256 * 1024];
                while !stop.load(Ordering::Relaxed) && bytes.load(Ordering::Relaxed) < DOWN_BYTES_CAP {
                    match a.get(&url).call() {
                        Ok(resp) => {
                            let mut r = resp.into_reader();
                            while !stop.load(Ordering::Relaxed) {
                                match r.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        bytes.fetch_add(n as u64, Ordering::Relaxed);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            note_err(&e, &status);
                            std::thread::sleep(Duration::from_millis(300));
                        }
                    }
                }
            })
        })
        .collect();
    Load { stop, bytes, http_status, handles }
}

/// Request body for an upload stream: slices of one shared pre-filled buffer (no
/// per-request generation), counting bytes as they're handed to the socket and
/// aborting the request as soon as the phase stops.
struct UpBody {
    data: Arc<Vec<u8>>,
    pos: usize,
    stop: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
}

impl Read for UpBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("phase stopped"));
        }
        let n = buf.len().min(self.data.len() - self.pos).min(64 * 1024);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn start_upload(ip: IpAddr) -> Load {
    let stop = Arc::new(AtomicBool::new(false));
    let bytes = Arc::new(AtomicU64::new(0));
    let http_status = Arc::new(AtomicU16::new(0));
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
            let (stop, bytes, status, url, data) =
                (stop.clone(), bytes.clone(), http_status.clone(), url.clone(), data.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                while !stop.load(Ordering::Relaxed) && bytes.load(Ordering::Relaxed) < UP_BYTES_CAP {
                    let body = UpBody { data: data.clone(), pos: 0, stop: stop.clone(), bytes: bytes.clone() };
                    let res = a
                        .post(&url)
                        .set("Content-Type", "application/octet-stream")
                        .set("Content-Length", &UP_BODY_BYTES.to_string())
                        .send(body);
                    if let Err(e) = res {
                        note_err(&e, &status);
                        if !stop.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(300));
                        }
                    }
                }
            })
        })
        .collect();
    Load { stop, bytes, http_status, handles }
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

enum Stop {
    Done,
    Cancelled,
    Deadline,
    Capped,
}

struct Ctx<'a> {
    app: &'a AppHandle,
    t0: Instant,
    deadline: Instant,
    inet: Samples,
    gw: Samples,
}

fn last_rtt(s: &Samples) -> Option<f64> {
    s.lock().ok().and_then(|v| v.last().and_then(|x| x.rtt))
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
/// bottleneck instead of the line, which would understate both speed and bloat.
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

#[derive(Serialize, Clone, Debug, Default)]
pub struct LatencyResult {
    pub ok: bool,
    pub finished_at: u64,
    pub duration_ms: u64,
    pub server: String,
    pub server_ip: String,
    pub colo: Option<String>,
    pub gateway: Option<String>,
    pub idle: PhaseStats,
    pub download: PhaseStats,
    pub upload: PhaseStats,
    pub gw_idle: Option<PhaseStats>,
    pub gw_download: Option<PhaseStats>,
    pub gw_upload: Option<PhaseStats>,
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    pub down_added_ms: Option<f64>,
    pub up_added_ms: Option<f64>,
    pub down_added_p90_ms: Option<f64>,
    pub up_added_p90_ms: Option<f64>,
    pub gw_added_ms: Option<f64>,
    pub grade: Option<String>,
    pub grade_capped_by_loss: bool,
    pub bottleneck: String,
    pub bytes_down: u64,
    pub bytes_up: u64,
    /// Internet probe timeline for the chart: [t_ms, rtt_ms | null].
    pub timeline: Vec<(u64, Option<f64>)>,
    pub phases: Vec<PhaseMark>,
    pub warnings: Vec<String>,
}

fn window(s: &Samples, from: u64, to: u64) -> Vec<Option<f64>> {
    s.lock()
        .map(|v| v.iter().filter(|x| x.t_ms >= from && x.t_ms < to).map(|x| x.rtt).collect())
        .unwrap_or_default()
}

fn mbps_between(b0: u64, t0: u64, b1: u64, t1: u64) -> Option<f64> {
    (t1 > t0 + 200).then(|| b1.saturating_sub(b0) as f64 * 8.0 / ((t1 - t0) as f64 / 1000.0) / 1e6)
}

fn resolve_host() -> Result<SocketAddr, String> {
    let addrs: Vec<SocketAddr> = (HOST, 443)
        .to_socket_addrs()
        .map_err(|e| format!("Couldn't resolve {HOST}: {e}"))?
        .collect();
    // IPv4 first so the internet probe and the IPv4 gateway ping share a path.
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .ok_or_else(|| format!("{HOST} has no address"))
}

struct LoadMarks {
    measure: Option<(u64, u64)>, // (t_ms, bytes) at ramp end
    mid: Option<(u64, u64)>,
}

/// Run a load phase; returns the window, stop reason and byte marks.
fn load_phase(ctx: &Ctx, name: &'static str, load: Load, cpu: &mut CpuMeter, cap: u64) -> (PhaseMark, Stop, LoadMarks, u64, u16) {
    let start_ms = now_ms(ctx);
    let mut marks = LoadMarks { measure: None, mid: None };
    let mid_at = RAMP + (LOAD - RAMP) / 2;
    let stop = {
        let bytes = &load.bytes;
        run_phase(ctx, name, LOAD, Some((bytes, cap)), cpu, |el| {
            if el >= RAMP && marks.measure.is_none() {
                marks.measure = Some((now_ms(ctx), bytes.load(Ordering::Relaxed)));
            }
            if el >= mid_at && marks.mid.is_none() {
                marks.mid = Some((now_ms(ctx), bytes.load(Ordering::Relaxed)));
            }
        })
    };
    let end_ms = now_ms(ctx);
    let end_bytes = load.bytes.load(Ordering::Relaxed);
    let status = load.http_status.load(Ordering::Relaxed);
    load.finish();
    let measure_ms = marks.measure.map(|m| m.0).unwrap_or(end_ms);
    (PhaseMark { name, start_ms, measure_ms, end_ms }, stop, marks, end_bytes, status)
}

fn run_test(app: &AppHandle) -> Result<LatencyResult, (bool, String)> {
    let addr = resolve_host().map_err(|e| (false, e))?;
    let gw = default_gateway();
    let mut r = LatencyResult {
        server: HOST.into(),
        server_ip: addr.ip().to_string(),
        gateway: gw.map(|g| g.to_string()),
        ..Default::default()
    };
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
    let mut probes = vec![spawn_tcp_probe(addr, t0, probes_stop.clone(), ctx.inet.clone())];
    if let Some(g) = gw {
        probes.push(spawn_gateway_probe(g, t0, probes_stop.clone(), ctx.gw.clone()));
    }
    let stop_probes = |probes: Vec<JoinHandle<()>>| {
        probes_stop.store(true, Ordering::Relaxed);
        for h in probes {
            let _ = h.join();
        }
    };
    let mut cpu = CpuMeter::new();
    let mut cut_short = false;

    // Idle.
    let idle_mark = PhaseMark { name: "idle", start_ms: 0, measure_ms: 0, end_ms: 0 };
    let s = run_phase(&ctx, "idle", IDLE, None, &mut cpu, |_| {});
    let idle_mark = PhaseMark { end_ms: now_ms(&ctx), ..idle_mark };
    if matches!(s, Stop::Cancelled) {
        stop_probes(probes);
        return Err((true, "Cancelled".into()));
    }

    // Download under load.
    let (down_mark, s, dm, down_end_b, down_status) = load_phase(&ctx, "download", start_download(addr.ip()), &mut cpu, DOWN_BYTES_CAP);
    r.bytes_down = down_end_b;
    if matches!(s, Stop::Cancelled) {
        stop_probes(probes);
        return Err((true, "Cancelled".into()));
    }
    cut_short |= matches!(s, Stop::Deadline);
    if matches!(s, Stop::Capped) {
        r.warnings.push("The download phase hit GridLock's data cap early, so it was shortened.".into());
    }
    if let Some((t, b)) = dm.measure {
        r.down_mbps = mbps_between(b, t, down_end_b, down_mark.end_ms);
        if let (Some((tm, bm)), Some(total)) = (dm.mid, r.down_mbps) {
            let first = mbps_between(b, t, bm, tm).unwrap_or(total);
            let second = mbps_between(bm, tm, down_end_b, down_mark.end_ms).unwrap_or(total);
            if second > first * 1.15 {
                r.warnings.push("Download speed was still climbing at the end, so the line may not have been fully loaded — bloat may be understated.".into());
            }
        }
    }
    let mut cooldown_mark = None;
    let mut up_mark = None;
    let mut up_status = 0;
    if !matches!(s, Stop::Deadline) {
        // Cooldown: let the queues drain before loading the other direction.
        let c_start = now_ms(&ctx);
        let s = run_phase(&ctx, "cooldown", COOLDOWN, None, &mut cpu, |_| {});
        cooldown_mark = Some(PhaseMark { name: "cooldown", start_ms: c_start, measure_ms: c_start, end_ms: now_ms(&ctx) });
        if matches!(s, Stop::Cancelled) {
            stop_probes(probes);
            return Err((true, "Cancelled".into()));
        }
        cut_short |= matches!(s, Stop::Deadline);
        if !matches!(s, Stop::Deadline) {
            let (m, s, um, up_end_b, st) = load_phase(&ctx, "upload", start_upload(addr.ip()), &mut cpu, UP_BYTES_CAP);
            r.bytes_up = up_end_b;
            up_status = st;
            if matches!(s, Stop::Cancelled) {
                stop_probes(probes);
                return Err((true, "Cancelled".into()));
            }
            cut_short |= matches!(s, Stop::Deadline);
            if matches!(s, Stop::Capped) {
                r.warnings.push("The upload phase hit GridLock's data cap early, so it was shortened.".into());
            }
            if let Some((t, b)) = um.measure {
                r.up_mbps = mbps_between(b, t, up_end_b, m.end_ms);
            }
            up_mark = Some(m);
        }
    }
    stop_probes(probes);
    if cut_short {
        r.warnings.push("The test reached its 40-second limit and was cut short.".into());
    }
    for (code, dir) in [(down_status, "download"), (up_status, "upload")] {
        if code != 0 {
            r.warnings.push(format!(
                "Cloudflare answered some {dir} requests with HTTP {code}{}. Results for that direction may be incomplete.",
                if code == 429 { " (too many requests — wait a few minutes before testing again)" } else { "" }
            ));
        }
    }
    if let Some(c) = cpu.mean() {
        if c > 85.0 {
            r.warnings.push(format!("CPU averaged {c:.0}% during the load phases, so the PC may have limited the test rather than the line."));
        }
    }

    // Stats.
    r.idle = phase_stats(&window(&ctx.inet, idle_mark.measure_ms, idle_mark.end_ms));
    r.download = phase_stats(&window(&ctx.inet, down_mark.measure_ms, down_mark.end_ms));
    if let Some(m) = &up_mark {
        r.upload = phase_stats(&window(&ctx.inet, m.measure_ms, m.end_ms));
    }
    if gw.is_some() {
        let gi = phase_stats(&window(&ctx.gw, idle_mark.measure_ms, idle_mark.end_ms));
        if gi.p50.is_none() {
            r.warnings.push("Your router doesn't answer ping, so GridLock can't tell Wi-Fi/LAN delay from router delay.".into());
        } else {
            let gd = phase_stats(&window(&ctx.gw, down_mark.measure_ms, down_mark.end_ms));
            let gu = up_mark.as_ref().map(|m| phase_stats(&window(&ctx.gw, m.measure_ms, m.end_ms)));
            let add = |p: Option<f64>| p.zip(gi.p50).map(|(l, i)| (l - i).max(0.0));
            let gd_add = add(gd.p50);
            let gu_add = gu.as_ref().and_then(|g| add(g.p50));
            r.gw_added_ms = match (gd_add, gu_add) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            r.gw_idle = Some(gi);
            r.gw_download = Some(gd);
            r.gw_upload = gu;
        }
    }
    let added = |p: Option<f64>| p.zip(r.idle.p50).map(|(l, i)| (l - i).max(0.0));
    r.down_added_ms = added(r.download.p50);
    r.up_added_ms = added(r.upload.p50);
    r.down_added_p90_ms = added(r.download.p90);
    r.up_added_p90_ms = added(r.upload.p90);
    let loaded_loss = r.download.loss_pct.max(r.upload.loss_pct);
    if let Some((g, capped)) = overall_grade(r.down_added_ms, r.up_added_ms, loaded_loss) {
        r.grade = Some(g.into());
        r.grade_capped_by_loss = capped;
    }
    let worst = match (r.down_added_ms, r.up_added_ms) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    r.bottleneck = locate_bottleneck(worst, r.gw_added_ms).into();
    if r.idle.p50.is_none() {
        return Err((false, format!("No latency probes reached {HOST} ({}). Check your connection or firewall.", r.server_ip)));
    }

    r.timeline = ctx
        .inet
        .lock()
        .map(|v| {
            let step = (v.len() / 400).max(1);
            v.iter().step_by(step).map(|s| (s.t_ms, s.rtt.map(|x| (x * 10.0).round() / 10.0))).collect()
        })
        .unwrap_or_default();
    r.phases = std::iter::once(idle_mark)
        .chain(std::iter::once(down_mark))
        .chain(cooldown_mark)
        .chain(up_mark)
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
  $qos = [pscustomobject]@{ count = $q.Count; bps = if ($q.Count) { [double]$q[0].ThrottleRateAction } else { $null } }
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
        })
    })
    .await
}

// ── Apply / revert ───────────────────────────────────────────

/// KB/s cap for Delivery Optimization: 80% of the measured download speed.
pub fn do_cap_kbps(down_mbps: f64) -> u32 {
    let m = down_mbps.clamp(1.0, 10_000.0);
    // Mbit/s → kB/s is ×125; DO's limits are in kilobytes per second.
    (m * 125.0 * 0.8).round() as u32
}

/// Outbound throttle for bulk uploaders: 85% of the measured upload speed.
pub fn qos_rate_bps(up_mbps: f64) -> u64 {
    (up_mbps.clamp(1.0, 10_000.0) * 0.85 * 1e6).round() as u64
}

fn admin_err() -> Value {
    json!({ "ok": false, "needs_admin": true, "error": crate::regcore::Denied::NeedsAdmin.message() })
}

fn apply_do_cap(on: bool, mbps: Option<f64>) -> Value {
    if !on {
        let r = crate::restore::restore_one_sync(DO_ID.into());
        return json!({ "ok": r["ok"], "error": r["error"], "msg": "Delivery Optimization limits restored", "state": do_state() });
    }
    let Some(m) = mbps.filter(|m| m.is_finite() && *m > 0.0) else {
        return json!({ "ok": false, "error": "Run a latency test first so the cap can be set from your measured speed." });
    };
    for name in [DO_BG, DO_FG] {
        if let Err(d) = crate::regcore::check(DO_KEY, name) {
            return if d == crate::regcore::Denied::NeedsAdmin { admin_err() } else { json!({ "ok": false, "error": d.message() }) };
        }
    }
    let kbps = do_cap_kbps(m);
    for name in [DO_BG, DO_FG] {
        let original = match crate::restore::reg_read_original(DO_KEY, name) {
            Ok(v) => v,
            Err(e) => return json!({ "ok": false, "error": format!("Couldn't back up the current value, so nothing was changed: {e}") }),
        };
        if let Err(e) = crate::restore::capture(
            DO_ID,
            "Delivery Optimization download cap",
            crate::restore::RestoreTarget::Registry { key: DO_KEY.into(), name: name.into(), original },
            false,
        ) {
            eprintln!("[restore] capture failed for {DO_ID}: {e}");
        }
        if let Err(e) = crate::regcore::write_value(DO_KEY, name, &kbps.to_string(), "dword") {
            return json!({ "ok": false, "error": e });
        }
    }
    let state = do_state();
    let ok = state["background_kbps"] == json!(kbps) && state["foreground_kbps"] == json!(kbps);
    json!({
        "ok": ok,
        "msg": format!("Windows Update / Store downloads capped at {} KB/s (80% of {m:.0} Mbps)", kbps),
        "error": if ok { "" } else { "The values didn't read back as written." },
        "state": state,
    })
}

fn apply_wifi_power(on: bool) -> Value {
    if !on {
        let r = crate::restore::restore_one_sync(WIFI_ID.into());
        return json!({ "ok": r["ok"], "error": r["error"], "msg": "Wi-Fi power saving restored", "state": wifi_power() });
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
    if let Err(e) = crate::restore::capture(
        WIFI_ID,
        "Wi-Fi adapter power saving",
        crate::restore::RestoreTarget::PowerValueIndex {
            scheme_guid: Some(scheme.clone()),
            sub_guid: WIFI_SUB.into(),
            setting_guid: WIFI_PS.into(),
            original_ac: ac,
            original_dc: dc,
        },
        false,
    ) {
        eprintln!("[restore] capture failed for {WIFI_ID}: {e}");
    }
    for is_ac in [true, false] {
        if let Err(e) = crate::powercore::write_index_in(&scheme, WIFI_SUB, WIFI_PS, is_ac, 0) {
            return json!({ "ok": false, "error": e });
        }
    }
    let state = wifi_power();
    let ok = state["ac"] == json!(0) && state["dc"] == json!(0);
    json!({
        "ok": ok,
        "msg": "Wi-Fi adapter set to Maximum Performance (plugged in and on battery)",
        "error": if ok { "" } else { "The setting didn't read back as written." },
        "state": state,
    })
}

const QOS_ON_PS: &str = r#"
$ErrorActionPreference = 'Stop'
$rate = [uint64]$env:GL_RATE
$apps = $env:GL_APPS -split ','
$made = 0
foreach ($a in $apps) {
  $n = 'GridLock-Throttle-' + ($a -replace '\.exe$', '')
  Remove-NetQosPolicy -Name $n -PolicyStore ActiveStore -Confirm:$false -ErrorAction SilentlyContinue
  New-NetQosPolicy -Name $n -AppPathNameMatchCondition $a -ThrottleRateActionBitsPerSecond $rate -NetworkProfile All -PolicyStore ActiveStore | Out-Null
  $made++
}
@(Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' }).Count
"#;

const QOS_OFF_PS: &str = r#"
$ErrorActionPreference = 'Stop'
Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' } | ForEach-Object {
  Remove-NetQosPolicy -Name $_.Name -PolicyStore ActiveStore -Confirm:$false
}
@(Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' }).Count
"#;

fn apply_qos(on: bool, mbps: Option<f64>) -> Value {
    if !crate::regcore::is_elevated() {
        return admin_err();
    }
    debug_assert!(QOS_ON_PS.contains(QOS_PREFIX) && QOS_OFF_PS.contains(QOS_PREFIX));
    if on {
        let Some(m) = mbps.filter(|m| m.is_finite() && *m > 0.0) else {
            return json!({ "ok": false, "error": "Run a latency test first so the throttle can be set from your measured upload speed." });
        };
        let rate = qos_rate_bps(m);
        let apps = QOS_APPS.join(",");
        let (out, err, ok) = crate::util::ps_env(QOS_ON_PS, &[("GL_RATE", &rate.to_string()), ("GL_APPS", &apps)]);
        let count = out.lines().last().and_then(|l| l.trim().parse::<usize>().ok()).unwrap_or(0);
        let ok = ok && count == QOS_APPS.len();
        json!({
            "ok": ok,
            "msg": format!("Uploads from {} known bulk apps throttled to {:.1} Mbps until Windows restarts", QOS_APPS.len(), rate as f64 / 1e6),
            "error": if ok { String::new() } else if err.is_empty() { "The policies didn't read back as created.".into() } else { err },
            "state": { "count": count, "bps": rate },
        })
    } else {
        let (out, err, ok) = crate::util::ps(QOS_OFF_PS);
        let count = out.lines().last().and_then(|l| l.trim().parse::<usize>().ok());
        let ok = ok && count == Some(0);
        json!({
            "ok": ok,
            "msg": "GridLock upload throttles removed",
            "error": if ok { String::new() } else if err.is_empty() { "Some policies are still present.".into() } else { err },
            "state": { "count": count.unwrap_or(0), "bps": Value::Null },
        })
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
        assert_eq!(overall_grade(Some(2.0), None, 0.0), Some(("A+", false)));
        assert_eq!(overall_grade(None, None, 0.0), None);
        // >2% loss under load caps a good grade at C, but never improves a bad one.
        assert_eq!(overall_grade(Some(2.0), Some(3.0), 5.0), Some(("C", true)));
        assert_eq!(overall_grade(Some(2.0), Some(3.0), 2.0), Some(("A+", false)));
        assert_eq!(overall_grade(Some(450.0), Some(3.0), 9.0), Some(("F", false)));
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
        assert_eq!(jitter(&[10.0, 12.0, 9.0, 9.0]), Some((2.0 + 3.0 + 0.0) / 3.0));
        assert_eq!(jitter(&[5.0]), None);
    }

    #[test]
    fn phase_stats_counts_lost_probes() {
        let s = phase_stats(&[Some(10.0), Some(20.0), None, Some(30.0)]);
        assert_eq!(s.samples, 4);
        assert_eq!(s.lost, 1);
        assert_eq!(s.loss_pct, 25.0);
        assert_eq!(s.min, Some(10.0));
        assert_eq!(s.mean, Some(20.0));
        assert_eq!(s.jitter, Some(10.0));
        // Lost probe counts as 1000 ms in the percentiles: sorted [10,20,30,1000].
        assert_eq!(s.p50, Some(25.0));
        assert!(s.p90.unwrap() > 30.0);
        assert_eq!(s.p99, None);
        let empty = phase_stats(&[]);
        assert_eq!(empty.p50, None);
        assert_eq!(empty.loss_pct, 0.0);
        let all_lost = phase_stats(&[None, None]);
        assert_eq!(all_lost.p50, None);
        assert_eq!(all_lost.loss_pct, 100.0);
    }

    #[test]
    fn bottleneck_localisation() {
        assert_eq!(locate_bottleneck(None, Some(1.0)), "unknown");
        assert_eq!(locate_bottleneck(Some(12.0), Some(1.0)), "none");
        assert_eq!(locate_bottleneck(Some(150.0), Some(2.0)), "router");
        assert_eq!(locate_bottleneck(Some(150.0), None), "unknown");
        assert_eq!(locate_bottleneck(Some(80.0), Some(70.0)), "lan");
        assert_eq!(locate_bottleneck(Some(200.0), Some(60.0)), "both");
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
        assert_eq!(qos_rate_bps(20.0), 17_000_000);
        assert_eq!(qos_rate_bps(f64::INFINITY), 8_500_000_000);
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
