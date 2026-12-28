//! The path to the internet and the pings sent along it.
use super::*;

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

// Probes
/// (start t_ms since the test's t0, outcome). Pushed on completion, so the Vec
/// is not in order — `window` sorts by start time.
pub(crate) type Samples = Arc<Mutex<Vec<(u64, Probe)>>>;

pub(super) fn push(s: &Samples, t_ms: u64, p: Probe) {
    if let Ok(mut v) = s.lock() {
        v.push((t_ms, p));
    }
}

pub(crate) type ProbeFn = Arc<dyn Fn() -> Probe + Send + Sync>;

/// One ICMP echo to `ip` (no admin): the round trip in ms, or None.
pub fn ping_once(ip: Ipv4Addr) -> Option<f64> {
    match icmp_probe(ip)() {
        Probe::Ok(ms) => Some(ms),
        _ => None,
    }
}

/// Launch `probe` on a fixed 100 ms schedule, each in its own thread, with at
/// most MAX_IN_FLIGHT outstanding. A probe's timestamp is its START, so it
/// belongs to the phase it was sent in. Slots that can't launch (too many in
/// flight, or the scheduler itself fell behind) are recorded as skipped.
pub(crate) fn spawn_scheduler(t0: Instant, stop: Arc<AtomicBool>, out: Samples, probe: ProbeFn) -> JoinHandle<()> {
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

pub(crate) fn tcp_probe(addr: SocketAddr) -> ProbeFn {
    Arc::new(move || {
        let start = Instant::now();
        match TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) {
            Ok(s) => {
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                drop(s);
                Probe::Ok(ms)
            }
            Err(e) => classify_failure(e.kind() == std::io::ErrorKind::TimedOut, start.elapsed()),
        }
    })
}
