// ════════════════════════════════════════════════════════════
// Network & Latency — a bufferbloat test plus evidence-based suggestions
// ════════════════════════════════════════════════════════════
// What it measures: TCP connection-establishment time to a Cloudflare edge
// (speed.cloudflare.com) at idle, then while GridLock itself loads the line in
// each direction. The grade is the latency ADDED under that load, on the worse
// direction, using Waveform's published thresholds (A+ <5 ms … F ≥400 ms). The
// thresholds are borrowed; the method is not Waveform's or Cloudflare's (their
// browser tests time HTTP requests), so the results aren't interchangeable.
//
// What it does NOT measure: game-server RTT, game packet delivery, server tick,
// frame times or input lag. A good grade doesn't rule those out.
//
//   • Load: Cloudflare's public speed-test endpoints (`__down` / `__up`), 6
//     download / 4 upload streams. Nothing is posted to Cloudflare's results
//     endpoint. Validity rests on GridLock's OWN transfer (bytes its streams
//     moved, continuously, without the endpoint refusing them). The adapter's
//     counters include unrelated traffic (NAS, casting, other apps), so they are
//     context only: they corroborate upload bytes and estimate "other traffic".
//   • Saturation can't be proven from here: a server limit, a weak PC or a
//     transfer cap can keep the load below the line's capacity. A large added
//     delay is evidence of a queue whatever the load; a SMALL added delay is only
//     "low at the speed reached". Anything that suggests the load fell short is
//     listed as a load doubt and makes a good grade provisional.
//   • Internet probe: TCP connect launched on a fixed 100 ms schedule (up to
//     MAX_IN_FLIGHT at once; a slot that can't launch is "skipped"). Timed in
//     user space, so a busy PC adds delay of its own. No answer within 1 s =
//     lost: an INCOMPLETE observation (≥1 s), never treated as an exact RTT.
//     Percentiles that fall among lost probes are reported as lower bounds.
//     Immediate failures (refused/unreachable) are errors: not latency, not loss,
//     but they and skipped slots count against a phase's coverage.
//   • ~100 probes per measured load window and ~50 at idle: enough for a median
//     and a 90th percentile, not for a 99th, so none is reported.
//   • Gateway probe: ICMP echo to the next hop of the route to the TEST address
//     (IcmpSendEcho, no admin). Routers answer ping at low priority, so its
//     timing is an indication of where the queue is, not proof.
//   • The idle baseline must be reliable (mostly answered, steady, not undercut
//     by the loaded figures) and both directions valid, or there's no grade.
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

/// Version of the result's measurement rules. The UI treats anything saved
/// without it (or older) as legacy evidence: viewable, never graded or used to
/// size a change under the current rules.
pub const SCHEMA: u32 = 2;

// Measurement validity (is there enough trustworthy data?). None of these is a
// claim that the line was saturated — that can't be shown from here.
/// Minimum measured (post-ramp) window.
pub const MIN_MEASURE_MS: u64 = 6_000;
/// GridLock's own transfer must make progress in at least this share of the
/// measured window's whole seconds (a stalled or failing generator fails).
pub const MIN_ACTIVE_SHARE: f64 = 0.8;
/// Share of a phase's schedule slots that must yield a latency observation
/// (answered or lost). Errors and skipped slots are holes in the record.
pub const MIN_COVERAGE: f64 = 0.8;
/// Minimum answered latency probes in a measured load window.
pub const MIN_ANSWERED: usize = 30;
/// Minimum answered probes at idle (the baseline everything is compared with).
pub const MIN_IDLE_ANSWERED: usize = 20;
/// A sample this far above the idle median counts as a spike. Also the idle
/// spread (p90 − min) above which the baseline counts as unsteady.
pub const SPIKE_MS: f64 = 50.0;
/// Added delay at or above this is a measured queue (grade B or worse).
pub const QUEUE_MS: f64 = 30.0;
/// Overhead allowance (TCP/IP/TLS framing) when comparing adapter octets with
/// GridLock's payload bytes.
const WIRE_OVERHEAD: f64 = 1.06;

pub(crate) static RUNNING: AtomicBool = AtomicBool::new(false);
pub(crate) static CANCEL: AtomicBool = AtomicBool::new(false);

// ── Pure statistics ──────────────────────────────────────────

/// Percentile over answered RTTs plus `censored` lost probes, each known only to
/// be ≥ `bound` ms. Lost probes sort above every answer. When the requested rank
/// touches a lost probe the result is a LOWER BOUND (`true`): the interpolation
/// uses `bound` for the unknown value, so the real percentile is at least that.
/// `answered` must be sorted ascending.
pub fn percentile_censored(answered: &[f64], censored: usize, bound: f64, p: f64) -> Option<(f64, bool)> {
    let n = answered.len() + censored;
    if n == 0 {
        return None;
    }
    // Lost probes are only known to be >= `bound`. Answers below `bound` sort
    // before them for certain; an answer at or above `bound` can't be ordered
    // against them, so any rank from there up is only known to be >= `bound`.
    let at = |i: usize| -> (f64, bool) {
        match answered.get(i) {
            Some(v) if censored == 0 || *v < bound => (*v, false),
            _ => (bound, true),
        }
    };
    let pos = p.clamp(0.0, 1.0) * (n - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    let frac = pos - lo as f64;
    let (a, a_b) = at(lo);
    let (b, b_b) = at(hi);
    let bounded = a_b || (b_b && frac > 0.0);
    Some((a + (b - a) * frac, bounded))
}

/// One latency probe's outcome, in launch order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Probe {
    /// Answered; round-trip in ms.
    Ok(f64),
    /// No answer within the timeout ("lost"); the real time waited, in ms. The
    /// RTT is unknown: only that it exceeded this.
    Timeout(f64),
    /// Failed straight away (refused, unreachable, no route…). Not latency, not loss.
    Error,
    /// The slot wasn't launched: too many probes already in flight.
    Skipped,
}

impl Probe {
    pub(crate) fn answered(&self) -> Option<f64> {
        match self {
            Probe::Ok(v) => Some(*v),
            _ => None,
        }
    }
}

/// Classify a failed probe from what the OS REPORTED: a timeout is "lost",
/// known only to be at least the time actually waited; every other error is an
/// error, however long it took (a late refusal is not a lost probe).
pub fn classify_failure(timed_out: bool, elapsed: Duration) -> Probe {
    if timed_out {
        Probe::Timeout(elapsed.as_secs_f64() * 1000.0)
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

/// Which reported figures are lower bounds (they rest on lost probes).
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct AtLeast {
    pub p50: bool,
    pub p90: bool,
    pub max: bool,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct PhaseStats {
    /// Every schedule slot in the window: answered + lost + errors + skipped.
    pub scheduled: usize,
    /// Probes that are latency observations: answered + lost (lost = censored).
    pub samples: usize,
    pub answered: usize,
    /// Timed out (no answer within 1 s): RTT unknown, ≥ 1 s.
    pub lost: usize,
    /// Failed immediately (refused / unreachable). Excluded from latency and loss.
    pub errors: usize,
    /// Schedule slots not launched because too many probes were in flight.
    pub skipped: usize,
    /// samples / scheduled (0 when nothing was scheduled).
    pub coverage: f64,
    /// lost / (answered + lost).
    pub loss_pct: f64,
    /// Over answered + lost (lost as ≥ 1 s); see `at_least`.
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    pub max: Option<f64>,
    pub at_least: AtLeast,
    /// min / mean / jitter: answered probes only.
    pub min: Option<f64>,
    pub mean: Option<f64>,
    pub jitter: Option<f64>,
    /// Samples above the spike threshold (idle median + 50 ms); lost probes count.
    pub spikes: usize,
}

/// Stats over one phase's probes, in launch order. Percentiles and max cover
/// answered AND lost probes, a lost probe being known only as "≥ the time
/// waited" — so a figure that rests on one is flagged in `at_least`, never
/// presented as an exact RTT. min/mean/jitter describe answered probes only.
/// Errors and skipped slots are counted and lower `coverage`.
pub fn phase_stats(seq: &[Probe]) -> PhaseStats {
    let mut ok: Vec<f64> = seq.iter().filter_map(|p| p.answered()).collect();
    ok.sort_by(|a, b| a.total_cmp(b));
    let waited: Vec<f64> = seq
        .iter()
        .filter_map(|p| match p {
            Probe::Timeout(v) => Some(*v),
            _ => None,
        })
        .collect();
    let lost = waited.len();
    // The weakest statement every lost probe supports: it took at least the
    // SHORTEST wait among them.
    let bound = waited.iter().copied().reduce(f64::min).unwrap_or(0.0);
    let errors = seq.iter().filter(|p| matches!(p, Probe::Error)).count();
    let skipped = seq.iter().filter(|p| matches!(p, Probe::Skipped)).count();
    let has_ok = !ok.is_empty();
    let samples = ok.len() + lost;
    let seq_opt: Vec<Option<f64>> = seq.iter().map(|p| p.answered()).collect();
    let pc = |p: f64| if has_ok { percentile_censored(&ok, lost, bound, p) } else { None };
    let (p50, p90) = (pc(0.5), pc(0.9));
    let max = if !has_ok {
        None
    } else if lost > 0 {
        Some((bound.max(*ok.last().unwrap_or(&0.0)), true))
    } else {
        ok.last().map(|v| (*v, false))
    };
    PhaseStats {
        scheduled: seq.len(),
        samples,
        answered: ok.len(),
        lost,
        errors,
        skipped,
        coverage: if seq.is_empty() { 0.0 } else { samples as f64 / seq.len() as f64 },
        loss_pct: if samples == 0 { 0.0 } else { lost as f64 * 100.0 / samples as f64 },
        p50: p50.map(|x| x.0),
        p90: p90.map(|x| x.0),
        max: max.map(|x| x.0),
        at_least: AtLeast {
            p50: p50.is_some_and(|x| x.1),
            p90: p90.is_some_and(|x| x.1),
            max: max.is_some_and(|x| x.1),
        },
        min: ok.first().copied(),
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

/// Bufferbloat grade for an added-latency figure (ms), on Waveform's thresholds.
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

fn sentence_case(s: String) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

/// Why a phase's latency record is too thin to use (empty = usable): too few
/// answers, or too many slots that produced no observation at all.
pub fn coverage_reasons(label: &str, s: &PhaseStats, min_answered: usize) -> Vec<String> {
    let mut v = Vec::new();
    if s.answered < min_answered {
        v.push(format!("only {} latency probes answered during {label} (needs at least {min_answered})", s.answered));
    }
    if s.scheduled > 0 && s.coverage < MIN_COVERAGE {
        v.push(format!(
            "{} of {} probe slots during {label} gave no latency observation ({} failed immediately, {} skipped)",
            s.errors + s.skipped,
            s.scheduled,
            s.errors,
            s.skipped
        ));
    }
    v
}

/// Is the idle baseline fit to compare against? Returns (reasons it is NOT —
/// no grade, doubts — a good grade becomes provisional). Sample count alone
/// isn't enough: a baseline dominated by lost probes, or a median that is
/// itself a lower bound, says nothing about the unloaded connection.
pub fn baseline_check(idle: &PhaseStats) -> (Vec<String>, Vec<String>) {
    let mut bad: Vec<String> = coverage_reasons("idle", idle, MIN_IDLE_ANSWERED)
        .into_iter()
        .map(|r| sentence_case(format!("idle baseline: {r}.")))
        .collect();
    let answered_share = if idle.scheduled == 0 { 0.0 } else { idle.answered as f64 / idle.scheduled as f64 };
    if idle.scheduled > 0 && answered_share < MIN_COVERAGE {
        bad.push(format!(
            "Idle baseline: only {} of {} probes answered ({} lost), so the connection was already failing before any load.",
            idle.answered, idle.scheduled, idle.lost
        ));
    }
    if idle.at_least.p50 {
        bad.push("Idle baseline: the median rests on lost probes, so the baseline is unknown.".into());
    }
    let mut doubts = Vec::new();
    if let (Some(p90), Some(min)) = (idle.p90, idle.min) {
        if p90 - min >= SPIKE_MS && bad.is_empty() {
            doubts.push(format!(
                "The idle baseline was unsteady ({min:.0} to {p90:.0} ms at the 90th percentile): something was probably already using the line, which would hide added delay."
            ));
        }
    }
    (bad, doubts)
}

/// A loaded median well BELOW the idle median means the baseline was raised by
/// something else (another transfer, a burst of loss): clamping the difference
/// to zero would turn that into a perfect score.
pub fn baseline_undercut(idle_p50: f64, loaded_p50: f64) -> bool {
    loaded_p50 < idle_p50 - (idle_p50 * 0.25).max(10.0)
}

/// Second half of the measured window more than 15% faster than the first: the
/// connection was still ramping, so the line may not have been fully loaded.
pub fn still_climbing(first_mbps: f64, second_mbps: f64) -> bool {
    first_mbps > 0.0 && second_mbps > first_mbps * 1.15
}

/// Everything known about one load direction's measured window, as plain
/// numbers (so the validity rules are testable without a network).
#[derive(Clone, Debug, Default)]
pub struct LoadEvidence {
    /// The phase started.
    pub ran: bool,
    /// "done" / "capped" / "deadline".
    pub stop: &'static str,
    /// GridLock's own byte counter at the start of the measured window, at each
    /// whole second after it, and at its end: (t_ms, bytes). Download: payload
    /// received. Upload: payload handed to Windows (not proof of delivery).
    pub app: Vec<(u64, u64)>,
    /// Adapter octets for this direction at the window's start and end (None:
    /// unreadable). All traffic on the adapter, not just GridLock's.
    pub iface: Option<(u64, u64)>,
    /// Failed requests/reads during the measured window, and how many of them
    /// were HTTP error statuses (the endpoint refusing or limiting the test).
    pub errors: u32,
    pub status_errors: u32,
    pub http_status: Option<u16>,
    pub last_error: Option<String>,
    /// GridLock's byte count for the whole phase.
    pub app_total: u64,
}

/// One load direction: what GridLock moved, whether the measurement is usable,
/// and why the load may not have filled the line.
#[derive(Serialize, Clone, Debug, Default)]
pub struct DirLoad {
    pub ran: bool,
    /// The measurement is usable: GridLock's transfer ran through the window,
    /// it was long enough and the latency record is complete enough. NOT a
    /// claim that the line was saturated.
    pub valid: bool,
    /// Why this direction can't be graded (empty when valid).
    pub reasons: Vec<String>,
    /// Reasons the load may have fallen short of the line's capacity. A large
    /// added delay stands regardless; a small one becomes provisional.
    pub doubts: Vec<String>,
    /// Context that neither invalidates nor casts doubt (other traffic, sources).
    pub notes: Vec<String>,
    /// "done" / "capped" / "deadline" / "" (didn't run).
    pub stop: &'static str,
    /// Length of the measured (post-ramp) window.
    pub measured_ms: u64,
    /// GridLock's own goodput in the window (upload: also bounded by what the
    /// adapter actually sent). This is the speed shown and used for sizing.
    pub mbps: Option<f64>,
    /// "app" (GridLock's count) or "app+adapter" (upload, corroborated).
    pub mbps_source: Option<&'static str>,
    /// GridLock's bytes in the window (same basis as `mbps`).
    pub window_bytes: u64,
    /// Whole seconds of the window with transfer progress / seconds measured.
    pub active_secs: u32,
    pub total_secs: u32,
    /// Adapter throughput in the window (all traffic) — context only.
    pub iface_mbps: Option<f64>,
    /// Estimated traffic on the adapter that wasn't GridLock's test.
    pub other_mbps: Option<f64>,
    /// GridLock's own byte count for the whole phase.
    pub app_bytes: u64,
    /// Failed requests/reads in the measured window.
    pub errors: u32,
    pub last_error: Option<String>,
    pub http_status: Option<u16>,
    pub still_climbing: bool,
}

fn mbps_over(bytes: u64, ms: u64) -> Option<f64> {
    (ms > 200).then(|| bytes as f64 * 8.0 / (ms as f64 / 1000.0) / 1e6)
}

/// Judge one load direction from GridLock's OWN transfer. Adapter counters never
/// make a direction valid: they can be full of unrelated LAN traffic.
pub fn assess_load(dir: &str, ev: &LoadEvidence, probes: &PhaseStats) -> DirLoad {
    let mut d = DirLoad {
        ran: ev.ran,
        stop: ev.stop,
        app_bytes: ev.app_total,
        errors: ev.errors,
        last_error: ev.last_error.clone(),
        http_status: ev.http_status,
        ..Default::default()
    };
    if !ev.ran {
        d.reasons.push(format!("The {dir} phase didn't run: the test reached its 40-second limit first."));
        return d;
    }
    let upload = dir == "upload";
    let (t0, b0) = ev.app.first().copied().unwrap_or((0, 0));
    let (t1, b1) = ev.app.last().copied().unwrap_or((t0, b0));
    d.measured_ms = t1.saturating_sub(t0);
    let app_bytes = b1.saturating_sub(b0);
    let iface_bytes = ev.iface.map(|(a, b)| b.saturating_sub(a));
    d.iface_mbps = iface_bytes.and_then(|b| mbps_over(b, d.measured_ms));
    // Upload: bytes handed to Windows aren't proof they left. Bound them by what
    // the adapter sent (which can only be MORE when other traffic was present).
    d.window_bytes = match (upload, iface_bytes) {
        (true, Some(ib)) => app_bytes.min(ib),
        _ => app_bytes,
    };
    d.mbps = mbps_over(d.window_bytes, d.measured_ms);
    d.mbps_source = d.mbps.map(|_| if upload && iface_bytes.is_some() { "app+adapter" } else { "app" });
    // Continuity: per whole-second interval, did GridLock's counter move?
    let steps: Vec<u64> = ev.app.windows(2).filter(|w| w[1].0 > w[0].0 + 500).map(|w| w[1].1.saturating_sub(w[0].1)).collect();
    d.total_secs = steps.len() as u32;
    d.active_secs = steps.iter().filter(|b| **b > 0).count() as u32;

    // ── Validity (measurement usable) ──
    if d.measured_ms < MIN_MEASURE_MS {
        let why = match ev.stop {
            "capped" => ": it was cut short by GridLock's data cap",
            "deadline" => ": it was cut short by the 40-second test limit",
            _ => "",
        };
        d.reasons.push(format!(
            "Only {:.1} s of {dir} load was measured (needs at least {} s){why}.",
            d.measured_ms as f64 / 1000.0,
            MIN_MEASURE_MS / 1000
        ));
    }
    let refused = ev.http_status.map(|c| format!(" (HTTP {c})")).unwrap_or_default();
    if app_bytes == 0 {
        d.reasons.push(format!(
            "GridLock's {dir} transfer moved no data during the measurement{}, so the test generated no load. Traffic on the adapter from other apps or devices doesn't count.",
            ev.last_error.as_deref().map(|e| format!(" (last error: {e})")).unwrap_or(refused.clone())
        ));
    } else if d.total_secs > 0 && (d.active_secs as f64) < d.total_secs as f64 * MIN_ACTIVE_SHARE {
        d.reasons.push(format!(
            "GridLock's {dir} transfer stalled: it made progress in only {} of {} seconds{}.",
            d.active_secs, d.total_secs, refused
        ));
    }
    if upload && iface_bytes.is_some_and(|ib| (ib as f64) < app_bytes as f64 * 0.5) {
        d.reasons.push(format!(
            "The adapter sent far less than GridLock's upload streams handed to Windows ({:.1} vs {:.1} MB), so the upload can't be confirmed.",
            iface_bytes.unwrap_or(0) as f64 / 1e6,
            app_bytes as f64 / 1e6
        ));
    }
    for r in coverage_reasons(&format!("the {dir} load"), probes, MIN_ANSWERED) {
        d.reasons.push(sentence_case(format!("{r}.")));
    }
    d.valid = d.reasons.is_empty();

    // ── Load doubts (may not have filled the line) ──
    if ev.status_errors > 0 {
        d.doubts.push(if ev.http_status == Some(429) {
            format!("Cloudflare rate-limited the {dir} test (HTTP 429) {} time(s): the server, not your line, limited the load. Wait a few minutes before testing again.", ev.status_errors)
        } else {
            format!("The test server refused {} {dir} request(s){refused}: the load was limited by the server, not your line.", ev.status_errors)
        });
    }
    let other_errors = ev.errors.saturating_sub(ev.status_errors);
    if other_errors > 0 {
        d.doubts.push(format!(
            "{other_errors} {dir} request(s) failed during the measurement{}: the affected streams paused, so the load dipped.",
            ev.last_error.as_deref().map(|e| format!(" (last: {e})")).unwrap_or_default()
        ));
    }
    if ev.app.len() >= 3 {
        let mid = ev.app[ev.app.len() / 2];
        if let (Some(f), Some(s)) = (mbps_over(mid.1.saturating_sub(b0), mid.0.saturating_sub(t0)), mbps_over(b1.saturating_sub(mid.1), t1.saturating_sub(mid.0))) {
            d.still_climbing = still_climbing(f, s);
        }
    }
    if d.still_climbing {
        d.doubts.push(format!("{} speed was still climbing at the end, so the line may not have been full.", sentence_case(dir.to_string())));
    }
    match ev.stop {
        "capped" => d.notes.push(format!("The {dir} phase hit GridLock's data cap and stopped early (the line is fast; the window was shorter).")),
        "deadline" => d.doubts.push(format!("The {dir} phase was stopped by the 40-second test limit.")),
        _ => {}
    }

    // ── Context ──
    match iface_bytes {
        Some(ib) => {
            let other = ib as f64 - app_bytes as f64 * WIRE_OVERHEAD;
            if !upload && (ib as f64) < app_bytes as f64 * 0.9 {
                d.notes.push("The adapter's counters don't match GridLock's download, so the test traffic may have used another adapter; they were ignored.".into());
            } else if other > (app_bytes as f64 * 0.1).max(500_000.0) {
                d.other_mbps = mbps_over(other as u64, d.measured_ms);
                d.notes.push(format!(
                    "About {:.1} Mbps of other traffic crossed the adapter during the {dir} measurement. If it went over the internet it added to the load; if it was local (NAS, casting) it didn't. It isn't counted as test load.",
                    d.other_mbps.unwrap_or(0.0)
                ));
            }
        }
        None if upload => d.notes.push("Upload speed is GridLock's own count of data handed to Windows (the adapter's counters weren't readable to confirm it left).".into()),
        None => {}
    }
    d
}

/// The verdict on a run, from the per-phase stats and per-direction loads.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Assessment {
    /// Median added latency per direction — None when that direction or the
    /// baseline isn't usable.
    pub down_added_ms: Option<f64>,
    pub up_added_ms: Option<f64>,
    pub down_added_p90_ms: Option<f64>,
    pub up_added_p90_ms: Option<f64>,
    pub grade: Option<String>,
    pub grade_p90: Option<String>,
    pub grade_capped_by_loss: bool,
    /// The median grade rests on lost probes: the real grade is this or WORSE.
    pub grade_is_bound: bool,
    pub grade_p90_is_bound: bool,
    /// "incomplete" (no grade), "delay" (a queue was measured: B or worse, or
    /// capped by loss), "low_at_load" (A/A+ at the speed GridLock reached, no
    /// specific doubt — still not proof the line was full),
    /// "provisional" (A/A+, but the load or baseline is in doubt).
    pub verdict: &'static str,
    pub incomplete: bool,
    pub incomplete_reasons: Vec<String>,
    /// Why the load or baseline may not support a reassuring grade.
    pub load_doubts: Vec<String>,
}

/// Grade a run. `extra_doubts` are run-wide (CPU, traffic during idle).
pub fn assess(idle: &PhaseStats, down: &PhaseStats, up: &PhaseStats, dl: &DirLoad, ul: &DirLoad, extra_doubts: Vec<String>) -> Assessment {
    let mut a = Assessment::default();
    let (mut bad, base_doubts) = baseline_check(idle);
    if let Some(i) = idle.p50.filter(|_| bad.is_empty()) {
        for (label, d, s) in [("download", dl, down), ("upload", ul, up)] {
            if let Some(l) = s.p50.filter(|_| d.valid && !s.at_least.p50) {
                if baseline_undercut(i, l) {
                    bad.push(format!(
                        "Idle baseline: latency during {label} load ({l:.0} ms) was clearly LOWER than at idle ({i:.0} ms), so the baseline was raised by something else and can't be compared."
                    ));
                }
            }
        }
    }
    let idle_ok = bad.is_empty();
    a.incomplete_reasons = bad;
    for (label, d) in [("Download", dl), ("Upload", ul)] {
        if !d.valid {
            a.incomplete_reasons.push(format!("{label}: {}", d.reasons.join(" ")));
        }
    }
    let added = |p: Option<f64>| p.zip(idle.p50).map(|(l, i)| (l - i).max(0.0));
    let down_ok = dl.valid && idle_ok;
    let up_ok = ul.valid && idle_ok;
    if down_ok {
        a.down_added_ms = added(down.p50);
        a.down_added_p90_ms = added(down.p90);
    }
    if up_ok {
        a.up_added_ms = added(up.p50);
        a.up_added_p90_ms = added(up.p90);
    }
    let loaded_loss = [(down_ok, down.loss_pct), (up_ok, up.loss_pct)]
        .iter()
        .filter(|(ok, _)| *ok)
        .map(|(_, l)| *l)
        .fold(0.0, f64::max);
    // The worse direction decides; its figure is a bound if it rests on lost probes.
    let worse_is_bound = |d: Option<f64>, u: Option<f64>, db: bool, ub: bool| match (d, u) {
        (Some(d), Some(u)) => if u > d { ub } else if d > u { db } else { db || ub },
        _ => false,
    };
    match overall_grade(a.down_added_ms, a.up_added_ms, loaded_loss) {
        Some((g, capped)) => {
            a.grade = Some(g.into());
            a.grade_capped_by_loss = capped;
            a.grade_is_bound = g != "F" && worse_is_bound(a.down_added_ms, a.up_added_ms, down.at_least.p50, up.at_least.p50);
            let g90 = overall_grade(a.down_added_p90_ms, a.up_added_p90_ms, loaded_loss).map(|(g, _)| g);
            a.grade_p90 = g90.map(String::from);
            a.grade_p90_is_bound = g90.is_some_and(|g| g != "F") && worse_is_bound(a.down_added_p90_ms, a.up_added_p90_ms, down.at_least.p90, up.at_least.p90);
        }
        None => {
            a.incomplete = true;
            if a.incomplete_reasons.is_empty() {
                a.incomplete_reasons.push("Latency under load couldn't be measured in both directions.".into());
            }
        }
    }
    a.load_doubts = dl.doubts.iter().chain(ul.doubts.iter()).cloned().chain(base_doubts).chain(extra_doubts).collect();
    a.verdict = match a.grade.as_deref() {
        None => "incomplete",
        Some("A+" | "A") if !a.grade_capped_by_loss => {
            if a.load_doubts.is_empty() {
                "low_at_load"
            } else {
                "provisional"
            }
        }
        Some(_) => "delay",
    };
    a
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
    if a < QUEUE_MS {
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
pub(crate) fn route_v4(dest: Ipv4Addr) -> Option<(u32, Option<Ipv4Addr>)> {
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
pub(crate) fn if_octets(index: u32) -> Option<(u64, u64)> {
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

pub(crate) fn path_info(if_index: u32) -> PathInfo {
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
                // Only the WLAN interface that IS this adapter: with two
                // connected radios, the first one may not be the tested path.
                .find(|w| w.description == desc || w.name == alias)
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
pub(crate) type Samples = Arc<Mutex<Vec<(u64, Probe)>>>;

fn push(s: &Samples, t_ms: u64, p: Probe) {
    if let Ok(mut v) = s.lock() {
        v.push((t_ms, p));
    }
}

pub(crate) type ProbeFn = Arc<dyn Fn() -> Probe + Send + Sync>;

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

pub(crate) fn icmp_probe(gw: Ipv4Addr) -> ProbeFn {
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
            // IcmpSendEcho reports why it got no reply through GetLastError.
            let code = unsafe { windows::Win32::Foundation::GetLastError() }.0;
            return classify_failure(code == IP_REQ_TIMED_OUT, elapsed);
        }
        let r = unsafe { std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
        match r.Status {
            // Timed here rather than from RoundTripTime, which is whole ms only.
            0 => Probe::Ok(elapsed.as_secs_f64() * 1000.0),
            IP_REQ_TIMED_OUT => classify_failure(true, elapsed),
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
pub(crate) struct LoadShared {
    stop: AtomicBool,
    /// App-level bytes (download: received; upload: handed to the HTTP body —
    /// not proof of delivery, so only a fallback/diagnostic).
    pub(crate) bytes: AtomicU64,
    /// Every failed request or read: transport, TLS, reset, timeout, HTTP status.
    pub(crate) errors: AtomicU32,
    /// The subset of `errors` that were HTTP error statuses (refusal, 429…).
    status_errors: AtomicU32,
    http_status: AtomicU16,
    last_error: Mutex<Option<String>>,
    /// Cloudflare answered 429: every stream stops at once (retrying only makes
    /// the block longer) and the phase ends.
    pub(crate) rate_limited: AtomicBool,
    /// Its Retry-After, in seconds (0 = not given).
    pub(crate) retry_after_s: AtomicU32,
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
            ureq::Error::Status(code, resp) => {
                if !self.stop.load(Ordering::Relaxed) {
                    self.http_status.store(*code, Ordering::Relaxed);
                    self.status_errors.fetch_add(1, Ordering::Relaxed);
                    if *code == 429 {
                        let secs = resp.header("Retry-After").and_then(parse_retry_after).unwrap_or(0);
                        self.retry_after_s.store(secs.min(u32::MAX as u64) as u32, Ordering::Relaxed);
                        self.rate_limited.store(true, Ordering::Relaxed);
                    }
                }
                self.note(format!("HTTP {code}"));
            }
            ureq::Error::Transport(t) => self.note(t.kind().to_string()),
        }
    }
}

pub(crate) struct Load {
    pub(crate) sh: Arc<LoadShared>,
    handles: Vec<JoinHandle<()>>,
}

impl Load {
    pub(crate) fn finish(self) -> Arc<LoadShared> {
        self.sh.stop.store(true, Ordering::Relaxed);
        for h in self.handles {
            let _ = h.join();
        }
        self.sh
    }
}

pub(crate) fn start_download(ip: IpAddr) -> Load {
    let sh = Arc::new(LoadShared::default());
    let url = format!("https://{HOST}/__down?bytes={DOWN_REQ_BYTES}");
    let handles = (0..DOWN_STREAMS)
        .map(|_| {
            let (sh, url) = (sh.clone(), url.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                let mut buf = vec![0u8; 256 * 1024];
                while !sh.stop.load(Ordering::Relaxed) && !sh.rate_limited.load(Ordering::Relaxed) && sh.bytes.load(Ordering::Relaxed) < DOWN_BYTES_CAP {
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
                            if !sh.rate_limited.load(Ordering::Relaxed) {
                                std::thread::sleep(Duration::from_millis(300));
                            }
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

pub(crate) fn start_upload(ip: IpAddr) -> Load {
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
                while !sh.stop.load(Ordering::Relaxed) && !sh.rate_limited.load(Ordering::Relaxed) && sh.bytes.load(Ordering::Relaxed) < UP_BYTES_CAP {
                    let body = UpBody { data: data.clone(), pos: 0, sh: sh.clone() };
                    let res = a
                        .post(&url)
                        .set("Content-Type", "application/octet-stream")
                        .set("Content-Length", &UP_BODY_BYTES.to_string())
                        .send(body);
                    if let Err(e) = res {
                        sh.note_ureq(&e);
                        if !sh.stop.load(Ordering::Relaxed) && !sh.rate_limited.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(300));
                        }
                    }
                }
            })
        })
        .collect();
    Load { sh, handles }
}

// ── Rate limiting ────────────────────────────────────────────
// speed.cloudflare.com answers 429 after a lot of test traffic from one
// connection (several tests or A/B rounds in a row). Retrying makes the block
// longer, so the first 429 ends the test, and no new load starts until the wait
// Cloudflare asked for (or a default, when it doesn't say) has passed.

/// When Cloudflare gives no Retry-After.
const RATE_LIMIT_DEFAULT_S: u64 = 180;
/// Unix seconds before which no new GridLock load is started.
static BLOCKED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Retry-After as delay-seconds. (The HTTP-date form isn't used by Cloudflare's
/// speed-test endpoints; it falls back to the default wait.)
pub fn parse_retry_after(v: &str) -> Option<u64> {
    v.trim().parse::<u64>().ok()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The wait to honour for a 429, in seconds: Cloudflare's, kept within 30 s–1 h.
pub fn rate_limit_wait_s(retry_after_s: u64) -> u64 {
    if retry_after_s == 0 { RATE_LIMIT_DEFAULT_S } else { retry_after_s.clamp(30, 3600) }
}

/// Record a 429 from this load; returns how long to wait.
pub(crate) fn note_rate_limit(sh: &LoadShared) -> u64 {
    let wait = rate_limit_wait_s(sh.retry_after_s.load(Ordering::Relaxed) as u64);
    BLOCKED_UNTIL.fetch_max(unix_now() + wait, Ordering::SeqCst);
    wait
}

/// Seconds left before a new load may start (None: go ahead).
pub(crate) fn rate_limit_remaining() -> Option<u64> {
    let until = BLOCKED_UNTIL.load(Ordering::SeqCst);
    let now = unix_now();
    (until > now).then(|| until - now)
}

fn fmt_wait(s: u64) -> String {
    if s < 90 { format!("{s} seconds") } else { format!("{} minutes", s.div_ceil(60)) }
}

pub(crate) fn rate_limit_message(wait_s: u64) -> String {
    format!(
        "Cloudflare's speed-test server is limiting this connection (HTTP 429, too many requests). That happens after several tests or A/B rounds in a row. GridLock stopped straight away so the limit doesn't get longer. Try again in about {}.",
        fmt_wait(wait_s)
    )
}

pub(crate) fn rate_limit_refusal(remaining_s: u64) -> String {
    format!(
        "Cloudflare's speed-test server limited this connection a moment ago (HTTP 429). Starting more load now would only make that longer: try again in about {}.",
        fmt_wait(remaining_s)
    )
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

struct Ctx<'a> {
    app: &'a AppHandle,
    t0: Instant,
    deadline: Instant,
    inet: Samples,
    gw: Samples,
}

/// Most recent answered probe (by start time) for the live readout.
pub(crate) fn last_rtt(s: &Samples) -> Option<f64> {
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
pub(crate) struct CpuMeter {
    sys: sysinfo::System,
    last: Instant,
    readings: Vec<f32>,
}

impl CpuMeter {
    pub(crate) fn new() -> Self {
        let mut sys = sysinfo::System::new();
        sys.refresh_cpu_usage();
        CpuMeter { sys, last: Instant::now(), readings: Vec::new() }
    }
    pub(crate) fn tick(&mut self) {
        if self.last.elapsed() >= Duration::from_secs(1) {
            self.sys.refresh_cpu_usage();
            self.readings.push(self.sys.global_cpu_usage());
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
    let mut v: Vec<(u64, Probe)> =
        s.lock().map(|v| v.iter().filter(|(t, _)| *t >= from && *t < to).copied().collect()).unwrap_or_default();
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
fn gw_usable(s: &PhaseStats, min_answered: usize) -> bool {
    coverage_reasons("", s, min_answered).is_empty() && !s.at_least.p50
}

/// IPv4 first: the gateway probe is IPv4, and the route used for it and for the
/// interface counters must be the test address's own.
pub(crate) fn resolve_host() -> Result<SocketAddr, String> {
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

/// (t_ms, app bytes, errors, status errors, interface (in, out) octets) at one instant.
#[derive(Clone, Copy)]
struct Mark {
    t: u64,
    app: u64,
    errors: u32,
    status_errors: u32,
    iface: Option<(u64, u64)>,
}

struct LoadMarks {
    /// Start of the measured window (after ramp-up).
    measure: Option<Mark>,
    /// GridLock's byte count at each whole second after `measure`.
    seconds: Vec<(u64, u64)>,
    end: Mark,
}

/// Run a load phase; returns the window, stop reason, byte marks and the load's
/// shared counters (after its streams have stopped).
fn load_phase(ctx: &Ctx, name: &'static str, load: Load, cpu: &mut CpuMeter, cap: u64, if_index: Option<u32>) -> (PhaseMark, Stop, LoadMarks, Arc<LoadShared>) {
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
fn evidence(download: bool, stop: Stop, m: &LoadMarks, sh: &LoadShared) -> LoadEvidence {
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

fn run_test(app: &AppHandle) -> Result<LatencyResult, (bool, String)> {
    let addr = resolve_host().map_err(|e| (false, e))?;
    let mut r = LatencyResult { schema: SCHEMA, server: HOST.into(), server_ip: addr.ip().to_string(), ..Default::default() };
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

    // Idle (adapter counters around it: traffic during the baseline).
    let idle_if0 = if_index.and_then(if_octets);
    let s = run_phase(&ctx, "idle", IDLE, None, None, &mut cpu, |_| {});
    let idle_mark = PhaseMark { name: "idle", start_ms: 0, measure_ms: 0, end_ms: now_ms(&ctx) };
    let idle_if1 = if_index.and_then(if_octets);
    if s == Stop::Cancelled {
        return cancelled(probes);
    }

    // Download under load.
    let (down_mark, down_stop, dm, down_sh) =
        load_phase(&ctx, "download", start_download(addr.ip()), &mut cpu, DOWN_BYTES_CAP, if_index);
    if down_stop == Stop::Cancelled {
        return cancelled(probes);
    }
    if down_stop == Stop::RateLimited {
        stop_probes(probes);
        return Err((false, rate_limit_message(note_rate_limit(&down_sh))));
    }
    let mut cooldown_mark = None;
    let mut up: Option<(PhaseMark, Stop, LoadMarks, Arc<LoadShared>)> = None;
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

    // Internet probe stats per phase (by START time).
    let idle_seq = window(&ctx.inet, idle_mark.measure_ms, idle_mark.end_ms);
    let down_seq = window(&ctx.inet, down_mark.measure_ms, down_mark.end_ms);
    let up_seq = up.as_ref().map(|u| window(&ctx.inet, u.0.measure_ms, u.0.end_ms)).unwrap_or_default();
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

    // Load per direction, from GridLock's own transfer.
    r.down_load = assess_load("download", &evidence(true, down_stop, &dm, &down_sh), &r.download);
    r.bytes_down = r.down_load.app_bytes;
    r.down_mbps = r.down_load.mbps;
    r.up_load = match &up {
        Some((_, st, um, sh)) => assess_load("upload", &evidence(false, *st, um, sh), &r.upload),
        None => assess_load("upload", &LoadEvidence::default(), &r.upload),
    };
    r.bytes_up = r.up_load.app_bytes;
    r.up_mbps = r.up_load.mbps;
    if down_stop == Stop::Deadline || up.as_ref().is_some_and(|u| u.1 == Stop::Deadline) || up.is_none() {
        r.warnings.push("The test reached its 40-second limit and was cut short.".into());
    }
    let mut extra_doubts = Vec::new();
    let cpu_busy = cpu.mean().is_some_and(|c| c > 85.0);
    if let Some(c) = cpu.mean() {
        if c > 85.0 {
            extra_doubts.push(format!(
                "CPU averaged {c:.0}% during the load phases: the PC may have limited the load rather than the line, and busy-CPU scheduling adds delay to the probe timing itself."
            ));
        }
    }
    // Other traffic during the idle baseline would raise it and hide added delay.
    let idle_ms = idle_mark.end_ms.saturating_sub(idle_mark.start_ms);
    if let (Some(a), Some(b)) = (idle_if0, idle_if1) {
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
    r.assessment = assess(&r.idle, &r.download, &r.upload, &r.down_load, &r.up_load, extra_doubts);
    let (down_ok, up_ok) = (r.assessment.down_added_ms.is_some(), r.assessment.up_added_ms.is_some());

    // Gateway: per direction, matched to the same direction's internet figure,
    // and only from phases whose router record is complete enough.
    if gw.is_some() {
        let gi = phase_stats(&window(&ctx.gw, idle_mark.measure_ms, idle_mark.end_ms));
        if !gw_usable(&gi, MIN_IDLE_ANSWERED) {
            r.bottleneck_note = Some("Your router didn't answer enough pings at idle, so GridLock can't tell Wi-Fi/LAN delay from router delay.".into());
        } else {
            let gd = phase_stats(&window(&ctx.gw, down_mark.measure_ms, down_mark.end_ms));
            let gu = up.as_ref().map(|u| phase_stats(&window(&ctx.gw, u.0.measure_ms, u.0.end_ms)));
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
    let (verdict, dir) = worse_direction_bottleneck(
        (r.assessment.down_added_ms, r.gw_down_added_ms),
        (r.assessment.up_added_ms, r.gw_up_added_ms),
    );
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

    r.timeline = timeline_of(ctx.inet.lock().map(|v| v.clone()).unwrap_or_default());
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

pub(crate) struct RunGuard;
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
    if let Some(left) = rate_limit_remaining() {
        return json!({ "ok": false, "rate_limited": true, "retry_in_s": left, "error": rate_limit_refusal(left) });
    }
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
  autotuning_policy = if ($tcp) { [string]$tcp.AutoTuningLevelEffective -eq 'GroupPolicy' } else { $null }
  ecn = if ($tcp) { [string]$tcp.EcnCapability } else { $null }
  do_active = $do
  qos = $qos
} | ConvertTo-Json -Compress -Depth 4
"#;

fn netsh_wlan() -> Option<String> {
    use std::os::windows::process::CommandExt;
    let root = crate::watchdog::windows_dir();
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

pub(crate) fn wifi_power() -> Value {
    let ac = crate::powercore::read_index(WIFI_SUB, WIFI_PS, true);
    let dc = crate::powercore::read_index(WIFI_SUB, WIFI_PS, false);
    json!({ "ac": ac, "dc": dc })
}

pub(crate) fn do_state() -> Value {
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
        // The adapter Windows would route internet traffic through (the same
        // lookup the test uses, to a public address). Wi-Fi details are only
        // reported for the WLAN interface that IS that adapter: a PC on Ethernet
        // that is also associated to Wi-Fi is on Ethernet.
        let route = route_v4(Ipv4Addr::new(1, 1, 1, 1)).map(|(idx, _)| path_info(idx));
        let (wifi, other_wifi) = route_wifi(&wlan, route.as_ref());
        json!({
            "ok": true,
            "elevated": crate::regcore::is_elevated(),
            "route": route,
            "other_wifi_connected": other_wifi,
            "adapter": ps.get("adapter").cloned().unwrap_or(Value::Null),
            "gateway": default_gateway().map(|g| g.to_string()),
            "rx_bps": ps.get("rx_bps").cloned().unwrap_or(Value::Null),
            "tx_bps": ps.get("tx_bps").cloned().unwrap_or(Value::Null),
            "autotuning": ps.get("autotuning").cloned().unwrap_or(Value::Null),
            "autotuning_policy": ps.get("autotuning_policy").cloned().unwrap_or(Value::Null),
            "autotuning_capped": ps.get("autotuning").and_then(|v| v.as_str()).and_then(normalize_autotune).map(|l| AUTOTUNE_CAPPED.contains(&l)),
            "autotuning_backup": crate::restore::has_entry(AUTOTUNE_ID),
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

/// The connected WLAN interface that carries the route (matched by description
/// or alias), and whether some OTHER WLAN interface is connected. With the
/// route unknown, no Wi-Fi interface is attributed to it.
pub fn route_wifi(wlan: &[WlanIface], route: Option<&PathInfo>) -> (Option<WlanIface>, bool) {
    let connected: Vec<&WlanIface> = wlan.iter().filter(|w| w.connected).collect();
    let on_route = route.and_then(|r| {
        connected
            .iter()
            .find(|w| r.adapter_desc.as_deref() == Some(w.description.as_str()) || r.adapter.as_deref() == Some(w.name.as_str()))
            .map(|w| (*w).clone())
    });
    let other = connected.iter().any(|w| on_route.as_ref().is_none_or(|r| r.name != w.name));
    (on_route, other)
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
/// None when that rounds below 1 KB/s (0 would mean "unlimited" to Windows) —
/// never a cap above what was measured.
pub fn do_cap_kbps(down_mbps: f64) -> Option<u32> {
    if !down_mbps.is_finite() || down_mbps <= 0.0 {
        return None;
    }
    // Mbit/s → kB/s is ×125; DO's limits are in kilobytes per second.
    let k = (down_mbps.min(10_000.0) * 125.0 * 0.8).floor();
    (k >= 1.0).then_some(k as u32)
}

/// Per-app outbound throttle: ONE budget of 85% of the measured upload speed,
/// split evenly between the `apps` throttled bulk uploaders.
/// None when a share would fall below `QOS_MIN_BPS` — never a limit above the
/// measured speed.
pub fn qos_rate_bps(up_mbps: f64, apps: usize) -> Option<u64> {
    if !up_mbps.is_finite() || up_mbps <= 0.0 {
        return None;
    }
    let r = (up_mbps.min(10_000.0) * 0.85 * 1e6 / apps.max(1) as f64).floor();
    (r >= QOS_MIN_BPS as f64).then_some(r as u64)
}

/// Smallest per-app throttle GridLock will set (8 kbit/s): below this a
/// policy would starve the app rather than pace it.
pub const QOS_MIN_BPS: u64 = 8_000;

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
    let Some(kbps) = do_cap_kbps(m) else {
        return json!({ "ok": false, "error": format!("80% of {m:.2} Mbps is under 1 KB/s, the smallest limit Windows accepts (0 means unlimited). Nothing was changed.") });
    };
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

pub(crate) fn read_qos() -> Result<Vec<QosPolicy>, String> {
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
    let Some(rate) = qos_rate_bps(m, apps.len()) else {
        return json!({ "ok": false, "error": format!("85% of {m:.2} Mbps shared by {} app(s) is under {} kbit/s each, too little to pace rather than starve them. Nothing was changed.", apps.len(), QOS_MIN_BPS / 1000) });
    };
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

// ── TCP download cap (receive-window auto-tuning) ────────────
// The classic "low latency" tweak: `netsh int tcp set global
// autotuninglevel=disabled`. It does NOT lower ping by itself — game traffic is
// mostly UDP. What it does is pin each TCP connection's receive window at about
// 64 KB, so a single download can carry at most ~64 KB per round trip
// (≈ 21 Mbps at 25 ms). That stops one big TCP download (a game streaming
// textures, a launcher patching, Windows Update) from filling the router queue
// the game shares — at the price of slower downloads for everything on this PC.
// Apps that set their own socket buffers aren't capped. GridLock backs up the
// current level first and restores exactly that level when switched off.

const AUTOTUNE_ID: &str = "latency_tcp_autotune";
/// Levels netsh accepts, lowercase (also the only strings ever passed to it).
const AUTOTUNE_LEVELS: &[&str] = &["disabled", "highlyrestricted", "restricted", "normal", "experimental"];
/// Levels that count as "capped" for the switch.
const AUTOTUNE_CAPPED: &[&str] = &["disabled", "highlyrestricted", "restricted"];
/// What the switch applies — the same level as the well-known script.
const AUTOTUNE_CAP_LEVEL: &str = "disabled";

/// Map Windows' spelling ("HighlyRestricted", "Normal" …) to netsh's.
pub fn normalize_autotune(level: &str) -> Option<&'static str> {
    let l: String = level.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    AUTOTUNE_LEVELS.iter().copied().find(|x| *x == l)
}

const AUTOTUNE_READ_PS: &str = r#"
$t = Get-NetTCPSetting -SettingName Internet -ErrorAction Stop
[pscustomobject]@{ local = [string]$t.AutoTuningLevelLocal; policy = [string]$t.AutoTuningLevelGroupPolicy; effective = [string]$t.AutoTuningLevelEffective } | ConvertTo-Json -Compress
"#;

pub(crate) struct AutotuneState {
    pub(crate) level: &'static str,
    /// A Group Policy sets the effective level; netsh changes wouldn't apply.
    policy_controlled: bool,
}

pub(crate) fn read_autotune() -> Result<AutotuneState, String> {
    let (out, err, _) = crate::util::ps(AUTOTUNE_READ_PS);
    let v: Value = serde_json::from_str(out.trim())
        .map_err(|_| if err.trim().is_empty() { "Couldn't read the TCP auto-tuning level".to_string() } else { err.trim().to_string() })?;
    let level = v["local"].as_str().and_then(normalize_autotune).ok_or("Windows reported an unknown auto-tuning level")?;
    let policy_controlled = v["effective"].as_str().is_some_and(|e| e.eq_ignore_ascii_case("GroupPolicy"));
    Ok(AutotuneState { level, policy_controlled })
}

/// Set the global auto-tuning level (allowlisted values only) and read it back.
/// Also the revert of the restore manifest's TcpAutotuning entry.
pub fn set_autotuning(level: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let Some(level) = normalize_autotune(level) else {
        return Err(format!("'{level}' isn't a valid auto-tuning level"));
    };
    let root = crate::watchdog::windows_dir();
    let out = std::process::Command::new(format!("{root}\\System32\\netsh.exe"))
        .args(["interface", "tcp", "set", "global"])
        .arg(format!("autotuninglevel={level}"))
        .creation_flags(crate::util::NO_WINDOW)
        .output()
        .map_err(|e| format!("couldn't run netsh: {e}"))?;
    if !out.status.success() {
        // netsh reports errors on stdout, in the system's OEM code page.
        let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Err(if msg.is_empty() { format!("netsh failed (code {:?})", out.status.code()) } else { msg });
    }
    match read_autotune()?.level {
        l if l == level => Ok(()),
        l => Err(format!("Windows still reports '{l}' after setting '{level}'")),
    }
}

fn apply_autotune(on: bool) -> Value {
    if !crate::regcore::is_elevated() {
        return admin_err();
    }
    let cur = match read_autotune() {
        Ok(c) => c,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    if cur.policy_controlled {
        return json!({ "ok": false, "error": "A Windows Group Policy sets TCP auto-tuning on this PC, so it can't be changed here. Nothing was changed.", "state": cur.level });
    }
    if !on {
        let target = crate::restore::RestoreTarget::TcpAutotuning { original: String::new() };
        let r = crate::restore::restore_one_or_matching(AUTOTUNE_ID, &[target]);
        if r.get("restored").is_some() {
            let now = read_autotune().map(|s| s.level).unwrap_or("unknown");
            return json!({
                "ok": r["ok"], "error": r["error"],
                "msg": format!("TCP auto-tuning restored to '{now}'{}", fallback_note(&r)),
                "state": now,
            });
        }
        // No backup (set by another tool or by hand): go back to the Windows default.
        return match set_autotuning("normal") {
            Ok(()) => json!({ "ok": true, "msg": "No GridLock backup existed, so TCP auto-tuning was set to the Windows default ('normal').", "error": "", "state": "normal" }),
            Err(e) => json!({ "ok": false, "error": e, "state": cur.level }),
        };
    }
    if cur.level == AUTOTUNE_CAP_LEVEL {
        return json!({ "ok": true, "msg": "TCP auto-tuning was already disabled. Nothing changed.", "error": "", "state": cur.level });
    }
    // 1. Back up first; without a backup nothing changes.
    let backup = crate::restore::RestoreTarget::TcpAutotuning { original: cur.level.to_string() };
    if let Err(e) = crate::restore::capture(AUTOTUNE_ID, "TCP download cap (receive-window auto-tuning)", backup, false) {
        return json!({ "ok": false, "error": format!("Couldn't save a restore point, so nothing was changed: {e}") });
    }
    // 2. Apply and read back; on failure put the old level back.
    let previous = cur.level;
    match set_autotuning(AUTOTUNE_CAP_LEVEL) {
        Ok(()) => json!({
            "ok": true,
            "msg": format!("TCP auto-tuning disabled (was '{previous}'). Each TCP download connection now carries at most ~64 KB per round trip, so downloads on this PC are slower. Re-run the test, and play, to see if it helped; switch off to restore '{previous}'."),
            "error": "",
            "state": AUTOTUNE_CAP_LEVEL,
        }),
        Err(e) => {
            let rb = rollback(AUTOTUNE_ID, move || set_autotuning(previous));
            json!({ "ok": false, "error": format!("{e}. {rb}"), "state": read_autotune().map(|s| s.level).unwrap_or(previous) })
        }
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
        "tcp_autotune" => apply_autotune(on),
        _ => json!({ "ok": false, "error": "Unknown latency action" }),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autotune_levels_are_normalised_and_allowlisted() {
        assert_eq!(normalize_autotune("HighlyRestricted"), Some("highlyrestricted"));
        assert_eq!(normalize_autotune(" Normal "), Some("normal"));
        assert_eq!(normalize_autotune("Disabled"), Some("disabled"));
        assert_eq!(normalize_autotune("normal & calc"), None);
        assert_eq!(normalize_autotune(""), None);
        assert!(AUTOTUNE_CAPPED.contains(&AUTOTUNE_CAP_LEVEL));
        assert!(AUTOTUNE_CAPPED.iter().all(|l| AUTOTUNE_LEVELS.contains(l)));
    }

    #[test]
    fn rate_limits_are_honoured_not_retried() {
        assert_eq!(parse_retry_after(" 120 "), Some(120));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        // No Retry-After: the default wait; otherwise Cloudflare's, kept sane.
        assert_eq!(rate_limit_wait_s(0), RATE_LIMIT_DEFAULT_S);
        assert_eq!(rate_limit_wait_s(5), 30);
        assert_eq!(rate_limit_wait_s(600), 600);
        assert_eq!(rate_limit_wait_s(86_400), 3600);
        // A 429 blocks new load for that long.
        let sh = LoadShared::default();
        sh.retry_after_s.store(240, Ordering::Relaxed);
        assert_eq!(note_rate_limit(&sh), 240);
        let left = rate_limit_remaining().expect("blocked after a 429");
        assert!((230..=240).contains(&left), "{left}");
        assert!(rate_limit_message(240).contains("about 4 minutes"));
        assert!(rate_limit_refusal(45).contains("about 45 seconds"));
        BLOCKED_UNTIL.store(0, Ordering::SeqCst);
        assert_eq!(rate_limit_remaining(), None);
    }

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
    fn percentile_interpolates_without_censoring() {
        let v = [10.0, 20.0, 30.0, 40.0];
        let p = |q| percentile_censored(&v, 0, 0.0, q);
        assert_eq!(p(0.0), Some((10.0, false)));
        assert_eq!(p(1.0), Some((40.0, false)));
        assert_eq!(p(0.5), Some((25.0, false)));
        assert!((p(0.9).unwrap().0 - 37.0).abs() < 1e-9);
        assert_eq!(percentile_censored(&[7.0], 0, 0.0, 0.9), Some((7.0, false)));
        assert_eq!(percentile_censored(&[], 0, 0.0, 0.5), None);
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
        assert_eq!(classify_failure(false, Duration::from_millis(3)), Probe::Error);
        assert_eq!(classify_failure(true, Duration::from_millis(1004)), Probe::Timeout(1004.0));
        // A timeout is "at least the time actually waited" — never rounded up.
        assert_eq!(classify_failure(true, Duration::from_millis(990)), Probe::Timeout(990.0));
        // A late error that ISN'T a timeout stays an error, not a lost probe.
        assert_eq!(classify_failure(false, Duration::from_millis(950)), Probe::Error);
    }

    #[test]
    fn answers_above_the_lost_bound_are_not_overstated() {
        // Two answers, one lost probe known only as >= 990 ms, and an answer at
        // 1003 ms (scheduling overhead) that can't be ordered against it.
        let ok = [10.0, 1003.0];
        // Old behaviour placed the lost probe above 1003 and reported 1003 as an
        // exact max-rank value; the only safe statement is ">= 990".
        assert_eq!(percentile_censored(&ok, 1, 990.0, 1.0), Some((990.0, true)));
        assert_eq!(percentile_censored(&ok, 1, 990.0, 0.5), Some((990.0, true)));
        assert_eq!(percentile_censored(&ok, 1, 990.0, 0.0), Some((10.0, false)));
        // Without lost probes every answer is exact.
        assert_eq!(percentile_censored(&ok, 0, 0.0, 1.0), Some((1003.0, false)));
    }

    #[test]
    fn phase_stats_timeouts_vs_errors() {
        let s = phase_stats(&[Probe::Ok(10.0), Probe::Ok(20.0), Probe::Timeout(1200.0), Probe::Ok(30.0), Probe::Error, Probe::Error, Probe::Skipped]);
        assert_eq!(s.scheduled, 7);
        assert_eq!(s.samples, 4, "answered + lost; errors and skips excluded");
        assert_eq!(s.answered, 3);
        assert_eq!(s.lost, 1);
        assert_eq!(s.errors, 2);
        assert_eq!(s.skipped, 1);
        assert!((s.coverage - 4.0 / 7.0).abs() < 1e-9, "errors and skips are holes in the record");
        assert_eq!(s.loss_pct, 25.0, "errors are not loss");
        assert_eq!(s.min, Some(10.0));
        assert_eq!(s.mean, Some(20.0));
        // Median sits between two ANSWERED probes: exact.
        assert_eq!(s.p50, Some(25.0));
        assert!(!s.at_least.p50);
        // p90 reaches into the lost probe: a lower bound, not an RTT.
        assert!(s.at_least.p90 && s.p90.unwrap() > 30.0);
        assert_eq!(s.max, Some(1200.0));
        assert!(s.at_least.max);
        // Errors alone never invent latency.
        let e = phase_stats(&[Probe::Ok(10.0), Probe::Error, Probe::Error]);
        assert_eq!(e.p90, Some(10.0));
        assert!(!e.at_least.p90);
        assert_eq!(e.loss_pct, 0.0);
        let empty = phase_stats(&[]);
        assert_eq!(empty.p50, None);
        assert_eq!(empty.loss_pct, 0.0);
        assert_eq!(empty.coverage, 0.0);
        let all_lost = phase_stats(&[Probe::Timeout(1000.0), Probe::Timeout(1000.0)]);
        assert_eq!(all_lost.p50, None);
        assert_eq!(all_lost.loss_pct, 100.0);
    }

    // A timeout is "≥ the wait", never an exact RTT: whatever the real times of
    // the lost probes, the reported figure must not exceed the real percentile,
    // and it is flagged whenever it depends on them.
    #[test]
    fn censored_percentiles_are_true_lower_bounds() {
        let ok: Vec<f64> = (0..85).map(|i| 20.0 + i as f64).collect();
        let lost = 15;
        let mut seq: Vec<Probe> = ok.iter().map(|v| Probe::Ok(*v)).collect();
        seq.extend((0..lost).map(|_| Probe::Timeout(1000.0)));
        let s = phase_stats(&seq);
        assert!(!s.at_least.p50, "median among answers is exact");
        assert!(s.at_least.p90, "p90 falls among lost probes");
        for real_lost in [1000.0, 1500.0, 30_000.0] {
            let mut all: Vec<f64> = ok.clone();
            all.extend((0..lost).map(|_| real_lost));
            all.sort_by(|a, b| a.total_cmp(b));
            let pos = 0.9 * (all.len() - 1) as f64;
            let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
            let real = all[lo] + (all[hi] - all[lo]) * (pos - lo as f64);
            assert!(s.p90.unwrap() <= real + 1e-9, "bound {} > real {real}", s.p90.unwrap());
        }
        // Mean stays answered-only; the record says how many were lost.
        assert_eq!(s.mean, Some(ok.iter().sum::<f64>() / ok.len() as f64));
        assert_eq!(s.lost, 15);
    }

    // The sampling design and the statistics claimed must agree: every reported
    // figure must be reachable in a normal run, and nothing finer than p90 is
    // reported from ~100 probes.
    #[test]
    fn statistics_fit_the_sampling_design() {
        let loaded_slots = ((LOAD - RAMP).as_millis() / PROBE_EVERY.as_millis()) as f64;
        let idle_slots = (IDLE.as_millis() / PROBE_EVERY.as_millis()) as f64;
        assert_eq!(loaded_slots, 100.0);
        assert_eq!(idle_slots, 50.0);
        assert!(MIN_ANSWERED as f64 <= loaded_slots * MIN_COVERAGE);
        assert!(MIN_IDLE_ANSWERED as f64 <= idle_slots * MIN_COVERAGE);
        // A window truncated to the minimum length can still pass.
        let min_slots = (MIN_MEASURE_MS / PROBE_EVERY.as_millis() as u64) as f64;
        assert!(MIN_ANSWERED as f64 <= min_slots * MIN_COVERAGE);
        // p90 of the minimum answered set still has ≥3 samples above it.
        assert!((MIN_ANSWERED as f64 * 0.1).floor() >= 3.0);
        let s = phase_stats(&(0..100).map(|i| Probe::Ok(10.0 + i as f64 * 0.1)).collect::<Vec<_>>());
        assert!(s.p50.is_some() && s.p90.is_some() && s.at_least == AtLeast::default());
        assert_eq!(s.coverage, 1.0);
        // The serialized stats carry no p99 at all.
        assert!(serde_json::to_value(&s).unwrap().get("p99").is_none());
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

    // ── Fixtures for the validity/assessment pipeline ──

    /// `n` answered probes at `ms`, then `lost` timeouts, `err` errors, `skip` skipped.
    fn probes(n: usize, ms: f64, lost: usize, err: usize, skip: usize) -> Vec<Probe> {
        let mut v: Vec<Probe> = (0..n).map(|i| Probe::Ok(ms + (i % 3) as f64 * 0.5)).collect();
        v.extend((0..lost).map(|_| Probe::Timeout(1000.0)));
        v.extend((0..err).map(|_| Probe::Error));
        v.extend((0..skip).map(|_| Probe::Skipped));
        v
    }
    fn st(n: usize, ms: f64, lost: usize, err: usize, skip: usize) -> PhaseStats {
        phase_stats(&probes(n, ms, lost, err, skip))
    }
    /// A 10 s window where GridLock's counter moves `per_sec[i]` bytes in second i.
    fn ev_secs(per_sec: &[u64]) -> LoadEvidence {
        let mut app = vec![(2_000u64, 1_000_000u64)];
        for (i, b) in per_sec.iter().enumerate() {
            let (_, prev) = *app.last().unwrap();
            app.push((2_000 + 1_000 * (i as u64 + 1), prev + b));
        }
        let total = app.last().unwrap().1;
        LoadEvidence { ran: true, stop: "done", app, app_total: total, ..Default::default() }
    }
    fn ev_rate(mbps: f64) -> LoadEvidence {
        ev_secs(&[(mbps * 1e6 / 8.0) as u64; 10])
    }
    fn with_iface(mut e: LoadEvidence, bytes: u64) -> LoadEvidence {
        e.iface = Some((5_000_000, 5_000_000 + bytes));
        e
    }
    fn good_dir(dir: &str, s: &PhaseStats) -> DirLoad {
        assess_load(dir, &ev_rate(100.0), s)
    }

    // Finding 1: zero test bytes + 429 + unrelated adapter traffic must not
    // produce a valid direction.
    #[test]
    fn failed_generator_with_unrelated_adapter_traffic_is_invalid() {
        let mut ev = with_iface(ev_secs(&[0; 10]), 2_500_000);
        ev.errors = 20;
        ev.status_errors = 20;
        ev.http_status = Some(429);
        ev.last_error = Some("HTTP 429".into());
        let down = st(100, 10.0, 0, 0, 0);
        let d = assess_load("download", &ev, &down);
        assert!(!d.valid, "{d:?}");
        assert!(d.reasons.iter().any(|r| r.contains("moved no data")), "{:?}", d.reasons);
        assert_eq!(d.mbps, Some(0.0), "speed is the test's own goodput, not the adapter's");
        assert!(d.iface_mbps.is_some_and(|m| m > 1.9));
        let idle = st(50, 10.0, 0, 0, 0);
        let a = assess(&idle, &down, &down, &d, &good_dir("upload", &down), vec![]);
        assert_eq!(a.grade, None);
        assert_eq!(a.verdict, "incomplete");
    }

    // Finding 2: a small transfer is a usable measurement but NOT evidence of a
    // full line; a good grade at that load is "low at load", never a capacity claim,
    // and any doubt about the load makes it provisional.
    #[test]
    fn small_transfer_is_low_at_load_and_doubts_make_it_provisional() {
        let ev = ev_secs(&[200_000; 10]); // 2 MB in 10 s = 1.6 Mbps
        let s = st(100, 11.0, 0, 0, 0);
        let d = assess_load("download", &ev, &s);
        assert!(d.valid);
        assert!((d.mbps.unwrap() - 1.6).abs() < 0.01);
        let idle = st(50, 10.0, 0, 0, 0);
        let a = assess(&idle, &s, &s, &d, &d, vec![]);
        assert_eq!(a.grade.as_deref(), Some("A+"));
        assert_eq!(a.verdict, "low_at_load");
        // Same figures with the generator still ramping → provisional.
        let climbing = ev_secs(&[100_000, 100_000, 100_000, 100_000, 100_000, 300_000, 300_000, 300_000, 300_000, 300_000]);
        let dc = assess_load("download", &climbing, &s);
        assert!(dc.valid && dc.still_climbing);
        let a = assess(&idle, &s, &s, &dc, &d, vec![]);
        assert_eq!(a.verdict, "provisional");
        assert!(!a.load_doubts.is_empty());
    }

    // The opposite of finding 2: a genuinely slow line must not fail an absolute
    // MB/Mbps floor.
    #[test]
    fn legitimately_slow_link_is_measurable() {
        let s = st(95, 40.0, 0, 0, 0);
        let d = assess_load("upload", &with_iface(ev_rate(0.3), 400_000), &s);
        assert!(d.valid, "{:?}", d.reasons);
        assert!((d.mbps.unwrap() - 0.3).abs() < 0.01);
    }

    #[test]
    fn partial_generator_failure_and_rate_limiting() {
        let s = st(100, 12.0, 0, 0, 0);
        // A few transport errors, data kept flowing: valid but in doubt.
        let mut e = ev_rate(50.0);
        e.errors = 3;
        e.last_error = Some("ConnectionFailed".into());
        let d = assess_load("download", &e, &s);
        assert!(d.valid);
        assert!(d.doubts.iter().any(|x| x.contains("3 download request(s) failed")), "{:?}", d.doubts);
        // Partial 429s with data flowing: server-limited load, a doubt.
        let mut e = ev_rate(50.0);
        (e.errors, e.status_errors, e.http_status) = (5, 5, Some(429));
        let d = assess_load("download", &e, &s);
        assert!(d.valid && d.doubts.iter().any(|x| x.contains("429")), "{:?}", d.doubts);
        // 429s that stall the transfer for 4 of 10 seconds: invalid.
        let mut e = ev_secs(&[1_000_000, 1_000_000, 0, 0, 0, 0, 1_000_000, 1_000_000, 1_000_000, 1_000_000]);
        (e.errors, e.status_errors, e.http_status) = (12, 12, Some(429));
        let d = assess_load("download", &e, &s);
        assert!(!d.valid);
        assert!(d.reasons.iter().any(|x| x.contains("stalled") && x.contains("6 of 10")), "{:?}", d.reasons);
        // A good grade with a doubted load is provisional; a bad one stands.
        let idle = st(50, 10.0, 0, 0, 0);
        let mut e = ev_rate(50.0);
        (e.errors, e.status_errors, e.http_status) = (5, 5, Some(429));
        let doubted = assess_load("download", &e, &s);
        assert_eq!(assess(&idle, &s, &s, &doubted, &good_dir("upload", &s), vec![]).verdict, "provisional");
        let bloated = st(100, 250.0, 0, 0, 0);
        let a = assess(&idle, &bloated, &s, &assess_load("download", &e, &bloated), &good_dir("upload", &s), vec![]);
        assert_eq!((a.grade.as_deref(), a.verdict), (Some("D"), "delay"));
    }

    // Finding 3: an idle baseline dominated by timeouts can't anchor a grade.
    #[test]
    fn idle_timeouts_leave_no_grade() {
        let idle = st(20, 10.0, 30, 0, 0); // 20 answered, 30 lost
        assert!(!idle.at_least.p50 || idle.p50.unwrap() >= 1000.0);
        let loaded = st(100, 300.0, 0, 0, 0);
        let d = good_dir("download", &loaded);
        let a = assess(&idle, &loaded, &loaded, &d, &d, vec![]);
        assert_eq!(a.grade, None, "{a:?}");
        assert_eq!(a.down_added_ms, None);
        assert!(a.incomplete_reasons.iter().any(|r| r.contains("Idle baseline")), "{:?}", a.incomplete_reasons);
        // Coverage counts even when the answered COUNT is enough.
        let idle = st(25, 10.0, 0, 25, 0);
        let (bad, _) = baseline_check(&idle);
        assert!(!bad.is_empty());
    }

    #[test]
    fn contaminated_baseline_is_not_clamped_into_a_good_grade() {
        // Idle raised by another transfer (80 ms), loaded at 20 ms: the old
        // clamp turned this into +0 ms → A+.
        let idle = st(50, 80.0, 0, 0, 0);
        let loaded = st(100, 20.0, 0, 0, 0);
        let d = good_dir("download", &loaded);
        let a = assess(&idle, &loaded, &loaded, &d, &d, vec![]);
        assert_eq!(a.grade, None);
        assert!(a.incomplete_reasons.iter().any(|r| r.contains("LOWER")), "{:?}", a.incomplete_reasons);
        // Small noise below idle is fine.
        assert!(!baseline_undercut(20.0, 15.0));
        // An unsteady baseline makes a good grade provisional.
        let mut seq = probes(40, 10.0, 0, 0, 0);
        seq.extend((0..10).map(|_| Probe::Ok(90.0)));
        let idle = phase_stats(&seq);
        let loaded = st(100, 12.0, 0, 0, 0);
        let d = good_dir("download", &loaded);
        let a = assess(&idle, &loaded, &loaded, &d, &d, vec![]);
        assert_eq!(a.verdict, "provisional");
        assert!(a.load_doubts.iter().any(|x| x.contains("unsteady")));
    }

    // Finding 4: most probes failing immediately (or skipped) can't support a grade.
    #[test]
    fn high_error_or_skip_rates_invalidate_the_phase() {
        let idle = st(50, 10.0, 0, 0, 0);
        let errs = st(30, 10.0, 0, 70, 0);
        assert_eq!(errs.loss_pct, 0.0, "errors stay out of loss");
        let d = assess_load("download", &ev_rate(100.0), &errs);
        assert!(!d.valid);
        assert!(d.reasons.iter().any(|r| r.contains("70 of 100") && r.contains("70 failed immediately")), "{:?}", d.reasons);
        let skips = st(30, 10.0, 0, 0, 70);
        assert!(!assess_load("download", &ev_rate(100.0), &skips).valid);
        let a = assess(&idle, &errs, &errs, &d, &d, vec![]);
        assert_eq!(a.grade, None);
        // A few errors don't.
        assert!(assess_load("download", &ev_rate(100.0), &st(95, 10.0, 0, 5, 0)).valid);
    }

    #[test]
    fn lost_probes_under_load_give_a_bounded_or_capped_grade() {
        let idle = st(50, 10.0, 0, 0, 0);
        // 60% lost under load: the median is a lower bound ≥1 s → F.
        let heavy = st(40, 150.0, 60, 0, 0);
        assert!(heavy.at_least.p50);
        let d = good_dir("download", &heavy);
        assert!(d.valid, "lost probes are observations: {:?}", d.reasons);
        let a = assess(&idle, &heavy, &st(100, 12.0, 0, 0, 0), &d, &good_dir("upload", &idle), vec![]);
        assert_eq!(a.grade.as_deref(), Some("F"));
        assert!(!a.grade_is_bound, "F can't get worse");
        // 50 answered at 100 ms + 50 lost: the median interpolates into the lost
        // probes → a lower bound that is not F, flagged as "this or worse".
        let mid = st(50, 100.0, 50, 0, 0);
        assert!(mid.at_least.p50);
        let a = assess(&idle, &mid, &st(100, 12.0, 0, 0, 0), &good_dir("download", &mid), &good_dir("upload", &idle), vec![]);
        assert!(a.grade.is_some());
        assert_eq!(a.grade_is_bound, a.grade.as_deref() != Some("F"));
        // 3% loss caps a good median at C and is "delay", not reassurance.
        let lossy = st(97, 12.0, 3, 0, 0);
        let a = assess(&idle, &lossy, &lossy, &good_dir("download", &lossy), &good_dir("upload", &lossy), vec![]);
        assert_eq!((a.grade.as_deref(), a.grade_capped_by_loss, a.verdict), (Some("C"), true, "delay"));
    }

    #[test]
    fn missing_direction_and_truncation() {
        let idle = st(50, 10.0, 0, 0, 0);
        let s = st(100, 12.0, 0, 0, 0);
        // Upload never ran (deadline): incomplete, never "A+ on half a test".
        let none = assess_load("upload", &LoadEvidence::default(), &phase_stats(&[]));
        assert!(!none.ran && !none.valid && none.reasons[0].contains("didn't run"));
        let a = assess(&idle, &s, &phase_stats(&[]), &good_dir("download", &s), &none, vec![]);
        assert_eq!((a.grade, a.verdict), (None, "incomplete"));
        assert!(a.down_added_ms.is_some() && a.up_added_ms.is_none());
        // Byte cap after 3 s: too short, says why.
        let mut e = ev_secs(&[100_000_000; 3]);
        e.stop = "capped";
        let d = assess_load("download", &e, &st(30, 12.0, 0, 0, 0));
        assert!(!d.valid && d.reasons.iter().any(|r| r.contains("3.0 s") && r.contains("data cap")), "{:?}", d.reasons);
        // Byte cap after 7 s: usable, noted (a fast line, not a load doubt).
        let mut e = ev_secs(&[100_000_000; 7]);
        e.stop = "capped";
        let d = assess_load("download", &e, &st(70, 12.0, 0, 0, 0));
        assert!(d.valid && d.doubts.is_empty() && d.notes.iter().any(|n| n.contains("data cap")), "{d:?}");
        // Deadline: a load doubt.
        let mut e = ev_rate(50.0);
        e.stop = "deadline";
        assert!(assess_load("upload", &e, &s).doubts.iter().any(|x| x.contains("40-second")));
    }

    #[test]
    fn upload_bytes_are_corroborated_by_the_adapter() {
        let s = st(100, 12.0, 0, 0, 0);
        // Handed 12.5 MB, adapter sent 11 MB: the lower figure is the speed.
        let d = assess_load("upload", &with_iface(ev_rate(10.0), 11_000_000), &s);
        assert!(d.valid);
        assert_eq!(d.window_bytes, 11_000_000);
        assert_eq!(d.mbps_source, Some("app+adapter"));
        // Handed 12.5 MB, adapter sent 3 MB: not confirmed.
        assert!(!assess_load("upload", &with_iface(ev_rate(10.0), 3_000_000), &s).valid);
        // Extra adapter traffic is reported as other traffic, never as test load.
        let d = assess_load("download", &with_iface(ev_rate(10.0), 40_000_000), &s);
        assert!(d.valid && d.other_mbps.is_some_and(|m| m > 20.0) && (d.mbps.unwrap() - 10.0).abs() < 0.01);
    }

    #[test]
    fn run_wide_doubts_reach_the_verdict() {
        let idle = st(50, 10.0, 0, 0, 0);
        let s = st(100, 12.0, 0, 0, 0);
        let a = assess(&idle, &s, &s, &good_dir("download", &s), &good_dir("upload", &s), vec!["CPU averaged 97%".into()]);
        assert_eq!((a.grade.as_deref(), a.verdict), (Some("A+"), "provisional"));
    }

    // Finding 11: Wi-Fi details belong to the route's adapter only.
    #[test]
    fn multihomed_pc_is_identified_by_its_route() {
        let wlan = parse_netsh_wlan(NETSH_W11);
        let eth = PathInfo { adapter: Some("Ethernet".into()), adapter_desc: Some("Intel(R) Ethernet Controller I225-V".into()), medium: Some("ethernet"), ..Default::default() };
        let (w, other) = route_wifi(&wlan, Some(&eth));
        assert!(w.is_none(), "Ethernet route must not borrow the Wi-Fi link");
        assert!(other);
        let wifi = PathInfo { adapter: Some("Wi-Fi".into()), adapter_desc: Some("Intel(R) Wi-Fi 6E AX211 160MHz".into()), medium: Some("wifi"), ..Default::default() };
        let (w, other) = route_wifi(&wlan, Some(&wifi));
        assert_eq!(w.map(|w| w.band), Some(Some("5 GHz".into())));
        assert!(!other);
        let (w, other) = route_wifi(&wlan, None);
        assert!(w.is_none() && other, "unknown route: nothing attributed");
    }

    // Finding 10: the chart record keeps every slot, including errors and skips.
    #[test]
    fn timeline_keeps_every_slot_in_order() {
        let mut v: Vec<(u64, Probe)> = (0..900u64).map(|i| (i * 50, Probe::Ok(10.0))).collect();
        v.push((25, Probe::Error));
        v.push((75, Probe::Skipped));
        v.push((125, Probe::Timeout(1000.0)));
        v.push((10, Probe::Ok(2000.0)));
        let t = timeline_of(v);
        assert_eq!(t.len(), 904, "nothing thinned out");
        assert!(t.windows(2).all(|w| w[0].0 <= w[1].0));
        assert!(t.contains(&(25, None, "error")) && t.contains(&(75, None, "skipped")) && t.contains(&(125, None, "lost")));
        assert!(t.contains(&(10, Some(2000.0), "ok")), "extreme spikes survive");
    }

    #[test]
    fn result_serializes_schema_and_assessment_flat() {
        let r = LatencyResult { schema: SCHEMA, ..Default::default() };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["schema"], json!(SCHEMA));
        assert!(v.get("grade").is_some() && v.get("verdict").is_some() && v.get("load_doubts").is_some());
        assert!(v.get("assessment").is_none());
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
        assert_eq!(do_cap_kbps(100.0), Some(10_000)); // 100 Mbps = 12 500 kB/s, ×0.8
        // Below 1 Mbps the cap stays BELOW the measured speed (no 1 Mbps floor).
        assert_eq!(do_cap_kbps(0.5), Some(50)); // 0.5 Mbps = 62.5 kB/s, ×0.8
        assert_eq!(do_cap_kbps(0.005), None); // < 1 KB/s: refused, 0 would mean unlimited
        assert_eq!(do_cap_kbps(0.0), None);
        // One 85% budget shared by the throttled apps.
        assert_eq!(qos_rate_bps(20.0, 1), Some(17_000_000));
        assert_eq!(qos_rate_bps(20.0, 4), Some(4_250_000));
        assert_eq!(qos_rate_bps(20.0, 0), Some(17_000_000));
        assert_eq!(qos_rate_bps(0.5, 1), Some(425_000)); // not 850 000
        assert_eq!(qos_rate_bps(0.02, 4), None); // 4.25 kbit/s each: refused
        assert_eq!(qos_rate_bps(f64::INFINITY, 1), None);
        assert_eq!(qos_rate_bps(f64::NAN, 1), None);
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
