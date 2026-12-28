//! What the measurements mean: percentiles, jitter, grades and which side is the bottleneck.
use super::*;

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
    if timed_out { Probe::Timeout(elapsed.as_secs_f64() * 1000.0) } else { Probe::Error }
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
        at_least: AtLeast { p50: p50.is_some_and(|x| x.1), p90: p90.is_some_and(|x| x.1), max: max.is_some_and(|x| x.1) },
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

pub(super) const GRADE_ORDER: [&str; 6] = ["A+", "A", "B", "C", "D", "F"];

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

pub(super) fn sentence_case(s: String) -> String {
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
    let mut bad: Vec<String> =
        coverage_reasons("idle", idle, MIN_IDLE_ANSWERED).into_iter().map(|r| sentence_case(format!("idle baseline: {r}."))).collect();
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
    if let (Some(p90), Some(min)) = (idle.p90, idle.min)
        && p90 - min >= SPIKE_MS
        && bad.is_empty()
    {
        doubts.push(format!(
                "The idle baseline was unsteady ({min:.0} to {p90:.0} ms at the 90th percentile): something was probably already using the line, which would hide added delay."
            ));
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

pub(super) fn mbps_over(bytes: u64, ms: u64) -> Option<f64> {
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

    // Validity (measurement usable)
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

    // Load doubts (may not have filled the line)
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
        if let (Some(f), Some(s)) =
            (mbps_over(mid.1.saturating_sub(b0), mid.0.saturating_sub(t0)), mbps_over(b1.saturating_sub(mid.1), t1.saturating_sub(mid.0)))
        {
            d.still_climbing = still_climbing(f, s);
        }
    }
    if d.still_climbing {
        d.doubts
            .push(format!("{} speed was still climbing at the end, so the line may not have been full.", sentence_case(dir.to_string())));
    }
    match ev.stop {
        "capped" => {
            d.notes.push(format!("The {dir} phase hit GridLock's data cap and stopped early (the line is fast; the window was shorter)."))
        }
        "deadline" => d.doubts.push(format!("The {dir} phase was stopped by the 40-second test limit.")),
        _ => {}
    }

    // Context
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
        None if upload => d.notes.push(
            "Upload speed is GridLock's own count of data handed to Windows (the adapter's counters weren't readable to confirm it left)."
                .into(),
        ),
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
            if let Some(l) = s.p50.filter(|_| d.valid && !s.at_least.p50)
                && baseline_undercut(i, l)
            {
                bad.push(format!(
                        "Idle baseline: latency during {label} load ({l:.0} ms) was clearly LOWER than at idle ({i:.0} ms), so the baseline was raised by something else and can't be compared."
                    ));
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
    let loaded_loss = [(down_ok, down.loss_pct), (up_ok, up.loss_pct)].iter().filter(|(ok, _)| *ok).map(|(_, l)| *l).fold(0.0, f64::max);
    // The worse direction decides; its figure is a bound if it rests on lost probes.
    let worse_is_bound = |d: Option<f64>, u: Option<f64>, db: bool, ub: bool| match (d, u) {
        (Some(d), Some(u)) => {
            if u > d {
                ub
            } else if d > u {
                db
            } else {
                db || ub
            }
        }
        _ => false,
    };
    match overall_grade(a.down_added_ms, a.up_added_ms, loaded_loss) {
        Some((g, capped)) => {
            a.grade = Some(g.into());
            a.grade_capped_by_loss = capped;
            a.grade_is_bound = g != "F" && worse_is_bound(a.down_added_ms, a.up_added_ms, down.at_least.p50, up.at_least.p50);
            let g90 = overall_grade(a.down_added_p90_ms, a.up_added_p90_ms, loaded_loss).map(|(g, _)| g);
            a.grade_p90 = g90.map(String::from);
            a.grade_p90_is_bound =
                g90.is_some_and(|g| g != "F") && worse_is_bound(a.down_added_p90_ms, a.up_added_p90_ms, down.at_least.p90, up.at_least.p90);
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
    if pick_up { (locate_bottleneck(up.0, up.1), Some("upload")) } else { (locate_bottleneck(down.0, down.1), Some("download")) }
}

/// `colo=` from Cloudflare's /cdn-cgi/trace (the edge PoP the test ran against).
pub fn parse_trace_colo(body: &str) -> Option<String> {
    body.lines()
        .find_map(|l| l.trim().strip_prefix("colo="))
        .map(|v| v.trim().chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>())
        .filter(|v| !v.is_empty())
}

// IF_TYPE_* values (ipifcons.h).
pub(super) const IF_TYPE_ETHERNET: u32 = 6;
pub(super) const IF_TYPE_PPP: u32 = 23;
pub(super) const IF_TYPE_PROP_VIRTUAL: u32 = 53;
pub(super) const IF_TYPE_WIFI: u32 = 71;
pub(super) const IF_TYPE_TUNNEL: u32 = 131;

/// The adapter carrying the route looks like a VPN / overlay tunnel: a tunnel,
/// PPP or virtual interface type, or a description/alias naming a VPN client.
pub fn is_vpn_like(if_type: u32, desc: &str, alias: &str) -> bool {
    if matches!(if_type, IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL) {
        return true;
    }
    let text = format!("{desc} {alias}").to_ascii_lowercase();
    const PHRASES: &[&str] = &[
        "wireguard",
        "tailscale",
        "zerotier",
        "openvpn",
        "wintun",
        "nordlynx",
        "mullvad",
        "protonvpn",
        "expressvpn",
        "anyconnect",
        "globalprotect",
        "pangp",
        "fortinet",
        "forticlient",
        "juniper",
        "hamachi",
        "radmin",
        "softether",
        "cloudflare warp",
        "surfshark",
        "pulse secure",
        "sonicwall",
        "netextender",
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
