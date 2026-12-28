//! One whole test: idle, download, upload.
use super::*;

#[derive(Serialize, Clone)]
pub(super) struct Progress {
    pub(super) phase: &'static str,
    pub(super) elapsed_ms: u64,
    pub(super) phase_ms: u64,
    pub(super) phase_total_ms: u64,
    pub(super) rtt_ms: Option<f64>,
    pub(super) gw_ms: Option<f64>,
    pub(super) mbps: Option<f64>,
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
pub(super) enum Stop {
    Done,
    Cancelled,
    Deadline,
    Capped,
    /// Cloudflare answered 429 (too many requests).
    RateLimited,
}

impl Stop {
    fn label(self) -> &'static str {
        match self {
            Stop::Done => "done",
            Stop::Cancelled => "cancelled",
            Stop::Deadline => "deadline",
            Stop::Capped => "capped",
            Stop::RateLimited => "rate_limited",
        }
    }
}

pub(super) struct Ctx<'a> {
    pub(super) _life: std::marker::PhantomData<&'a ()>,
    pub(super) t0: Instant,
    pub(super) deadline: Instant,
    pub(super) inet: Samples,
    pub(super) gw: Samples,
}

/// Most recent answered probe (by start time) for the live readout.
pub(crate) fn last_rtt(s: &Samples) -> Option<f64> {
    s.lock().ok().and_then(|v| v.iter().filter_map(|(t, p)| p.answered().map(|r| (*t, r))).max_by_key(|(t, _)| *t).map(|(_, r)| r))
}

pub(super) fn now_ms(ctx: &Ctx) -> u64 {
    ctx.t0.elapsed().as_millis() as u64
}

/// Wait out one phase, emitting `latency_progress` ~4×/s. `mark` is called every
/// tick with the time spent in the phase (load phases record ramp/mid marks).
pub(super) fn run_phase(
    ctx: &Ctx,
    phase: &'static str,
    total: Duration,
    bytes: Option<(&AtomicU64, u64)>,
    rate_limited: Option<&AtomicBool>,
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
        if rate_limited.is_some_and(|r| r.load(Ordering::Relaxed)) {
            return Stop::RateLimited;
        }
        if let Some((b, cap)) = bytes {
            if b.load(Ordering::Relaxed) >= cap {
                return Stop::Capped;
            }
            cpu.tick();
        }
        if last_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
            let mbps = bytes.map(|(b, _)| {
                let now_b = b.load(Ordering::Relaxed);
                let dt = last_t.elapsed().as_secs_f64().max(0.001);
                let v = (now_b.saturating_sub(last_bytes)) as f64 * 8.0 / dt / 1e6;
                last_bytes = now_b;
                last_t = Instant::now();
                v
            });
            set_progress(Progress {
                phase,
                elapsed_ms: now_ms(ctx),
                phase_ms: el.as_millis() as u64,
                phase_total_ms: total.as_millis() as u64,
                rtt_ms: last_rtt(&ctx.inet),
                gw_ms: last_rtt(&ctx.gw),
                mbps,
            });
            last_emit = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Coarse CPU check during load: a saturated CPU (TLS, slow machine) can be the
/// bottleneck instead of the line, and user-space probe timing suffers too.
pub(crate) struct CpuMeter {
    pub(super) sys: Option<sysinfo::System>,
    pub(super) last: Instant,
    pub(super) readings: Vec<f32>,
}

impl CpuMeter {
    pub(crate) fn new() -> Self {
        let mut sys = sysinfo::System::new().ok();
        if let Some(s) = &mut sys {
            s.refresh_cpu_usage();
        }
        CpuMeter { sys, last: Instant::now(), readings: Vec::new() }
    }
    pub(crate) fn tick(&mut self) {
        if self.last.elapsed() >= Duration::from_secs(1)
            && let Some(sys) = &mut self.sys
        {
            sys.refresh_cpu_usage();
            self.readings.push(sys.global_cpu_usage());
            self.last = Instant::now();
        }
    }
    pub(crate) fn mean(&self) -> Option<f32> {
        (!self.readings.is_empty()).then(|| self.readings.iter().sum::<f32>() / self.readings.len() as f32)
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct LatencyResult {
    /// Measurement-rules version (SCHEMA). Missing in results from older builds.
    pub schema: u32,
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
    /// GridLock's own test goodput per direction (never adapter-wide traffic).
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    pub down_load: DirLoad,
    pub up_load: DirLoad,
    /// Other traffic on the adapter during the idle baseline (in, out), Mbps.
    pub idle_other_mbps: Option<(f64, f64)>,
    #[serde(flatten)]
    pub assessment: Assessment,
    /// Gateway added latency for each direction (median), and the one matching
    /// the direction the bottleneck verdict came from.
    pub gw_down_added_ms: Option<f64>,
    pub gw_up_added_ms: Option<f64>,
    pub gw_added_ms: Option<f64>,
    pub bottleneck: String,
    pub bottleneck_dir: Option<&'static str>,
    pub bottleneck_note: Option<String>,
    /// Idle median + 50 ms.
    pub spike_threshold_ms: Option<f64>,
    /// Isolated 1–3-probe spikes outside a sustained rise (Wi-Fi scan pattern).
    pub isolated_spikes: usize,
    pub bytes_down: u64,
    pub bytes_up: u64,
    /// Internet probe record for the chart, every schedule slot in start order:
    /// [t_ms, rtt_ms | null, kind] with kind "ok" / "lost" (no answer within
    /// 1 s: RTT unknown) / "error" / "skipped". Nothing is dropped or thinned.
    pub timeline: Vec<(u64, Option<f64>, &'static str)>,
    pub phases: Vec<PhaseMark>,
    pub warnings: Vec<String>,
}

/// Probes that STARTED in [from, to), in start order.
pub(crate) fn window(s: &Samples, from: u64, to: u64) -> Vec<Probe> {
    let mut v: Vec<(u64, Probe)> = s.lock().map(|v| v.iter().filter(|(t, _)| *t >= from && *t < to).copied().collect()).unwrap_or_default();
    v.sort_by_key(|(t, _)| *t);
    v.into_iter().map(|(_, p)| p).collect()
}

/// The full probe record for the chart (every slot, start order).
pub fn timeline_of(mut v: Vec<(u64, Probe)>) -> Vec<(u64, Option<f64>, &'static str)> {
    v.sort_by_key(|(t, _)| *t);
    v.into_iter()
        .map(|(t, p)| match p {
            Probe::Ok(x) => (t, Some((x * 10.0).round() / 10.0), "ok"),
            Probe::Timeout(_) => (t, None, "lost"),
            Probe::Error => (t, None, "error"),
            Probe::Skipped => (t, None, "skipped"),
        })
        .collect()
}

/// Gateway stats are only used when that phase's record is complete enough.
pub(super) fn gw_usable(s: &PhaseStats, min_answered: usize) -> bool {
    coverage_reasons("", s, min_answered).is_empty() && !s.at_least.p50
}

/// IPv4 first: the gateway probe is IPv4, and the route used for it and for the
/// interface counters must be the test address's own.
pub(crate) fn resolve_host() -> Result<SocketAddr, String> {
    let addrs: Vec<SocketAddr> = (HOST, 443).to_socket_addrs().map_err(|e| format!("Couldn't resolve {HOST}: {e}"))?.collect();
    addrs.iter().find(|a| a.is_ipv4()).or_else(|| addrs.first()).copied().ok_or_else(|| format!("{HOST} has no address"))
}

/// (t_ms, app bytes, errors, status errors, interface (in, out) octets) at one instant.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub(super) t: u64,
    pub(super) app: u64,
    pub(super) errors: u32,
    pub(super) status_errors: u32,
    pub(super) iface: Option<(u64, u64)>,
}

pub(super) struct LoadMarks {
    /// Start of the measured window (after ramp-up).
    pub(super) measure: Option<Mark>,
    /// GridLock's byte count at each whole second after `measure`.
    pub(super) seconds: Vec<(u64, u64)>,
    pub(super) end: Mark,
}

/// Run a load phase; returns the window, stop reason, byte marks and the load's
/// shared counters (after its streams have stopped).
pub(super) fn load_phase(
    ctx: &Ctx,
    name: &'static str,
    load: Load,
    cpu: &mut CpuMeter,
    cap: u64,
    if_index: Option<u32>,
) -> (PhaseMark, Stop, LoadMarks, Arc<LoadShared>) {
    let start_ms = now_ms(ctx);
    let mut measure: Option<Mark> = None;
    let mut seconds: Vec<(u64, u64)> = Vec::new();
    let sh = load.sh.clone();
    let snap = |ctx: &Ctx| Mark {
        t: now_ms(ctx),
        app: sh.bytes.load(Ordering::Relaxed),
        errors: sh.errors.load(Ordering::Relaxed),
        status_errors: sh.status_errors.load(Ordering::Relaxed),
        iface: if_index.and_then(if_octets),
    };
    let stop = run_phase(ctx, name, LOAD, Some((&sh.bytes, cap)), Some(&sh.rate_limited), cpu, |el| {
        if el >= RAMP && measure.is_none() {
            measure = Some(snap(ctx));
        }
        if let Some(m) = measure {
            let due = m.t + 1000 * (seconds.len() as u64 + 1);
            if now_ms(ctx) >= due {
                seconds.push((now_ms(ctx), sh.bytes.load(Ordering::Relaxed)));
            }
        }
    });
    let end = snap(ctx);
    let sh = load.finish();
    let measure_ms = measure.map(|m| m.t).unwrap_or(end.t);
    (PhaseMark { name, start_ms, measure_ms, end_ms: end.t }, stop, LoadMarks { measure, seconds, end }, sh)
}

/// The plain-number evidence for `assess_load` from one phase's marks.
pub(super) fn evidence(download: bool, stop: Stop, m: &LoadMarks, sh: &LoadShared) -> LoadEvidence {
    let pick = |x: (u64, u64)| if download { x.0 } else { x.1 };
    let mut ev = LoadEvidence {
        ran: true,
        stop: stop.label(),
        app_total: sh.bytes.load(Ordering::Relaxed),
        last_error: sh.last_error.lock().ok().and_then(|l| l.clone()),
        ..Default::default()
    };
    if let Some(ms) = m.measure {
        ev.app.push((ms.t, ms.app));
        ev.app.extend(m.seconds.iter().copied().filter(|(t, _)| *t < m.end.t));
        ev.app.push((m.end.t, m.end.app));
        ev.iface = ms.iface.zip(m.end.iface).map(|(a, b)| (pick(a), pick(b)));
        ev.errors = m.end.errors.saturating_sub(ms.errors);
        ev.status_errors = m.end.status_errors.saturating_sub(ms.status_errors);
        if ev.status_errors > 0 {
            ev.http_status = Some(sh.http_status.load(Ordering::Relaxed)).filter(|c| *c != 0);
        }
    }
    ev
}

pub(super) fn run_test() -> Result<LatencyResult, (bool, String)> {
    let addr = resolve_host().map_err(|e| (false, e))?;
    let mut r = LatencyResult { schema: SCHEMA, server: HOST.into(), server_ip: addr.ip().to_string(), ..Default::default() };
    // Route to the TEST address: its interface carries the load (counters, VPN
    // check) and its next hop is the router we ping.
    let (if_index, gw) = route_to(addr.ip(), &mut r);
    r.gateway = gw.map(|g| g.to_string());
    let t_start = Instant::now();
    r.colo = edge_name(addr.ip());

    let t0 = Instant::now();
    let ctx = Ctx {
        _life: std::marker::PhantomData,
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

    // Idle (adapter counters around it: traffic during the baseline).
    let idle_if0 = if_index.and_then(if_octets);
    let s = run_phase(&ctx, "idle", IDLE, None, None, &mut cpu, |_| {});
    let idle_mark = PhaseMark { name: "idle", start_ms: 0, measure_ms: 0, end_ms: now_ms(&ctx) };
    let idle_if1 = if_index.and_then(if_octets);
    if s == Stop::Cancelled {
        return cancelled(probes);
    }

    // Download under load.
    let (down_mark, down_stop, dm, down_sh) = load_phase(&ctx, "download", start_download(addr.ip()), &mut cpu, DOWN_BYTES_CAP, if_index);
    if down_stop == Stop::Cancelled {
        return cancelled(probes);
    }
    if down_stop == Stop::RateLimited {
        stop_probes(probes);
        return Err((false, rate_limit_message(note_rate_limit(&down_sh))));
    }
    let mut cooldown_mark = None;
    let mut up: Option<Loaded> = None;
    if down_stop != Stop::Deadline {
        // Cooldown: let the queues drain before loading the other direction.
        let c_start = now_ms(&ctx);
        let s = run_phase(&ctx, "cooldown", COOLDOWN, None, None, &mut cpu, |_| {});
        cooldown_mark = Some(PhaseMark { name: "cooldown", start_ms: c_start, measure_ms: c_start, end_ms: now_ms(&ctx) });
        if s == Stop::Cancelled {
            return cancelled(probes);
        }
        if s != Stop::Deadline {
            let u = load_phase(&ctx, "upload", start_upload(addr.ip()), &mut cpu, UP_BYTES_CAP, if_index);
            if u.1 == Stop::Cancelled {
                return cancelled(probes);
            }
            if u.1 == Stop::RateLimited {
                stop_probes(probes);
                return Err((false, rate_limit_message(note_rate_limit(&u.3))));
            }
            up = Some(u);
        }
    }
    // Waits for in-flight probes, so every probe that started in a phase is in.
    stop_probes(probes);

    phase_results(&mut r, &ctx.inet, &idle_mark, &down_mark, cooldown_mark.as_ref(), up.as_ref())?;
    let down = (down_mark, down_stop, dm, down_sh);
    load_results(&mut r, &down, up.as_ref());
    let cpu_busy = cpu.mean().is_some_and(|c| c > 85.0);
    let doubts = extra_doubts(&mut r, &cpu, &idle_mark, [idle_if0, idle_if1]);
    r.assessment = assess(&r.idle, &r.download, &r.upload, &r.down_load, &r.up_load, doubts);
    if gw.is_some() {
        router_delay(&mut r, &ctx.gw, &idle_mark, &down.0, up.as_ref());
    }
    name_bottleneck(&mut r, cpu_busy);

    r.timeline = timeline_of(ctx.inet.lock().map(|v| v.clone()).unwrap_or_default());
    r.phases = std::iter::once(idle_mark).chain(std::iter::once(down.0)).chain(cooldown_mark).chain(up.map(|u| u.0)).collect();
    r.duration_ms = t_start.elapsed().as_millis() as u64;
    r.finished_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    r.ok = true;
    Ok(r)
}

/// A finished load phase: its window, why it ended and what it transferred.
type Loaded = (PhaseMark, Stop, LoadMarks, Arc<LoadShared>);

/// The interface the test leaves by and the router on that route, when there is one to ping.
fn route_to(ip: IpAddr, r: &mut LatencyResult) -> (Option<u32>, Option<Ipv4Addr>) {
    let mut gw: Option<Ipv4Addr> = None;
    let mut if_index: Option<u32> = None;
    match ip {
        IpAddr::V4(v4) => {
            match route_v4(v4) {
                Some((idx, hop)) => {
                    if_index = Some(idx);
                    r.path = path_info(idx);
                    if r.path.vpn {
                        r.bottleneck_note = Some("The route to the test server goes through a VPN/tunnel adapter, so the router ping can't show where the delay is.".into());
                    } else if hop.is_none() {
                        r.bottleneck_note =
                            Some("The test server is reached without a gateway on this route, so there's no router to ping.".into());
                    } else {
                        gw = hop;
                    }
                }
                None => {
                    r.bottleneck_note =
                        Some("The system reported no IPv4 route to the test server, so the router couldn't be pinged.".into())
                }
            }
        }
        IpAddr::V6(_) => {
            r.bottleneck_note = Some(
                "The test server was only reachable over IPv6; the router ping is IPv4, so it can't be compared with the same path.".into(),
            );
        }
    }
    (if_index, gw)
}

/// The Cloudflare edge that answered: idle latency is to it, not to any game server.
fn edge_name(ip: IpAddr) -> Option<String> {
    let url = format!("https://{HOST}/cdn-cgi/trace");
    let mut resp = agent(ip).get(url).config().timeout_global(Some(Duration::from_secs(4))).build().call().ok()?;
    resp.body_mut().read_to_string().ok().and_then(|b| parse_trace_colo(&b))
}

/// Percentiles and spikes of the internet pings, by the phase they started in.
fn phase_results(
    r: &mut LatencyResult,
    inet: &Samples,
    idle_mark: &PhaseMark,
    down_mark: &PhaseMark,
    cooldown_mark: Option<&PhaseMark>,
    up: Option<&Loaded>,
) -> Result<(), (bool, String)> {
    let idle_seq = window(inet, idle_mark.measure_ms, idle_mark.end_ms);
    let down_seq = window(inet, down_mark.measure_ms, down_mark.end_ms);
    let up_seq = up.map(|u| window(inet, u.0.measure_ms, u.0.end_ms)).unwrap_or_default();
    r.idle = phase_stats(&idle_seq);
    r.download = phase_stats(&down_seq);
    r.upload = phase_stats(&up_seq);
    if r.idle.answered == 0 {
        return Err((false, format!("No latency probes reached {HOST} ({}). Check your connection or firewall.", r.server_ip)));
    }
    let threshold = r.idle.p50.filter(|_| !r.idle.at_least.p50).map(|p| p + SPIKE_MS);
    r.spike_threshold_ms = threshold;
    if let Some(th) = threshold {
        r.idle.spikes = count_spikes(&idle_seq, th);
        r.download.spikes = count_spikes(&down_seq, th);
        r.upload.spikes = count_spikes(&up_seq, th);
        // Isolated spikes only where latency wasn't raised as a whole: idle,
        // cooldown, and a load phase whose median stayed near idle.
        let mut iso = isolated_spike_runs(&idle_seq, th);
        if let Some(c) = cooldown_mark {
            iso += isolated_spike_runs(&window(inet, c.start_ms, c.end_ms), th);
        }
        for (seq, st) in [(&down_seq, &r.download), (&up_seq, &r.upload)] {
            if st.p50.is_some_and(|p| p < th - SPIKE_MS + 15.0) {
                iso += isolated_spike_runs(seq, th);
            }
        }
        r.isolated_spikes = iso;
    }
    Ok(())
}

/// What each direction's own transfer achieved.
fn load_results(r: &mut LatencyResult, down: &Loaded, up: Option<&Loaded>) {
    let (_, down_stop, dm, down_sh) = down;
    r.down_load = assess_load("download", &evidence(true, *down_stop, dm, down_sh), &r.download);
    r.bytes_down = r.down_load.app_bytes;
    r.down_mbps = r.down_load.mbps;
    r.up_load = match up {
        Some((_, st, um, sh)) => assess_load("upload", &evidence(false, *st, um, sh), &r.upload),
        None => assess_load("upload", &LoadEvidence::default(), &r.upload),
    };
    r.bytes_up = r.up_load.app_bytes;
    r.up_mbps = r.up_load.mbps;
    if *down_stop == Stop::Deadline || up.is_some_and(|u| u.1 == Stop::Deadline) || up.is_none() {
        r.warnings.push("The test reached its 40-second limit and was cut short.".into());
    }
}

/// Reasons to trust the added delay less: a busy CPU, or other traffic during the baseline.
fn extra_doubts(r: &mut LatencyResult, cpu: &CpuMeter, idle_mark: &PhaseMark, idle_if: [Option<(u64, u64)>; 2]) -> Vec<String> {
    let mut extra_doubts = Vec::new();
    if let Some(c) = cpu.mean()
        && c > 85.0
    {
        extra_doubts.push(format!(
                "CPU averaged {c:.0}% during the load phases: the PC may have limited the load rather than the line, and busy-CPU scheduling adds delay to the probe timing itself."
            ));
    }
    // Other traffic during the idle baseline would raise it and hide added delay.
    let idle_ms = idle_mark.end_ms.saturating_sub(idle_mark.start_ms);
    if let (Some(a), Some(b)) = (idle_if[0], idle_if[1]) {
        let rx = mbps_over(b.0.saturating_sub(a.0), idle_ms).unwrap_or(0.0);
        let tx = mbps_over(b.1.saturating_sub(a.1), idle_ms).unwrap_or(0.0);
        r.idle_other_mbps = Some((rx, tx));
        let busy = |idle: f64, test: Option<f64>| idle >= 0.5 && test.is_none_or(|t| idle >= t * 0.1);
        if busy(rx, r.down_mbps) || busy(tx, r.up_mbps) {
            extra_doubts.push(format!(
                "{rx:.1} Mbps in / {tx:.1} Mbps out of other traffic crossed the adapter during the idle baseline. If it used the internet link, the baseline already included queueing and added delay is understated."
            ));
        }
    }
    extra_doubts
}

/// How much of the added delay the router's own answers account for.
fn router_delay(r: &mut LatencyResult, pings: &Samples, idle_mark: &PhaseMark, down_mark: &PhaseMark, up: Option<&Loaded>) {
    let (down_ok, up_ok) = (r.assessment.down_added_ms.is_some(), r.assessment.up_added_ms.is_some());
    let gi = phase_stats(&window(pings, idle_mark.measure_ms, idle_mark.end_ms));
    if !gw_usable(&gi, MIN_IDLE_ANSWERED) {
        r.bottleneck_note =
            Some("Your router didn't answer enough pings at idle, so GridLock can't tell Wi-Fi/LAN delay from router delay.".into());
    } else {
        let gd = phase_stats(&window(pings, down_mark.measure_ms, down_mark.end_ms));
        let gu = up.map(|u| phase_stats(&window(pings, u.0.measure_ms, u.0.end_ms)));
        let gadd = |s: &PhaseStats| s.p50.zip(gi.p50).filter(|_| gw_usable(s, MIN_ANSWERED)).map(|(l, i)| (l - i).max(0.0));
        if down_ok {
            r.gw_down_added_ms = gadd(&gd);
        }
        if up_ok {
            r.gw_up_added_ms = gu.as_ref().and_then(gadd);
        }
        r.gw_idle = Some(gi);
        r.gw_download = Some(gd);
        r.gw_upload = gu;
    }
}

/// Where the worse direction's delay builds up.
fn name_bottleneck(r: &mut LatencyResult, cpu_busy: bool) {
    let (verdict, dir) =
        worse_direction_bottleneck((r.assessment.down_added_ms, r.gw_down_added_ms), (r.assessment.up_added_ms, r.gw_up_added_ms));
    r.bottleneck = verdict.into();
    r.bottleneck_dir = dir;
    if cpu_busy && matches!(verdict, "router" | "lan" | "both") {
        // Busy-CPU scheduling delays the probes themselves; don't pin the delay
        // on the router or Wi-Fi when the PC may have caused part of it.
        r.bottleneck = "unknown".into();
        r.bottleneck_note = Some("The CPU was nearly saturated during the test, so part of the delay may come from this PC rather than the network. Re-test with fewer programs running.".into());
    }
    r.gw_added_ms = match dir {
        Some("upload") => r.gw_up_added_ms,
        Some(_) => r.gw_down_added_ms,
        None => None,
    };
}

pub(crate) struct RunGuard;
impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Latest progress of the running test (the UI polls it ~4×/s).
pub(super) static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);

pub(super) fn set_progress(p: Progress) {
    if let Ok(mut g) = PROGRESS.lock() {
        *g = Some(p);
    }
}

pub fn progress() -> Option<Value> {
    PROGRESS.lock().ok().and_then(|g| g.as_ref().map(|p| serde_json::to_value(p).unwrap_or(Value::Null)))
}

/// Run one bufferbloat test (≈32 s, capped at 40 s) on the calling thread.
/// A second call while one runs is refused (`busy`).
pub fn run() -> Value {
    if let Some(left) = rate_limit_remaining() {
        return json!({ "ok": false, "rate_limited": true, "retry_in_s": left, "error": rate_limit_refusal(left) });
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "busy": true, "error": "A latency test is already running." });
    }
    CANCEL.store(false, Ordering::SeqCst);
    let _guard = RunGuard;
    let out = match run_test() {
        Ok(r) => serde_json::to_value(r).unwrap_or_else(|e| json!({ "ok": false, "error": e.to_string() })),
        Err((cancelled, e)) => json!({ "ok": false, "cancelled": cancelled, "error": e }),
    };
    if let Ok(mut g) = PROGRESS.lock() {
        *g = None;
    }
    out
}

pub fn cancel() -> Value {
    let running = RUNNING.load(Ordering::SeqCst);
    if running {
        CANCEL.store(true, Ordering::SeqCst);
    }
    json!({ "ok": true, "running": running })
}

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}
