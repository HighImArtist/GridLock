//! Network & Latency — a bufferbloat test plus evidence-based suggestions.
//! Ported from the legacy `latency.rs`; the method notes below are the
//! original ones. Windows keeps the IP Helper route/ICMP code; Linux reads
//! the route from `ip route get`, counters from /sys/class/net and pings the
//! router with an unprivileged ICMP datagram socket. Progress that Tauri
//! streamed as events is published in `progress()` for the UI to poll.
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
use serde_json::{Value, json};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod win;
#[cfg(not(windows))]
use linux::icmp_probe;
#[cfg(not(windows))]
pub(crate) use linux::{if_octets, path_info, route_v4};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(windows)]
use win::icmp_probe;
#[cfg(windows)]
pub(crate) use win::{default_gateway, if_octets, path_info, route_v4};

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

mod limit;
mod load;
mod probes;
mod run;
mod stats;
mod wlan;

pub use limit::*;
pub(crate) use load::*;
pub use probes::*;
pub use run::*;
pub use stats::*;
pub use wlan::*;

pub mod abtest;
pub mod detect;
pub mod gamedetect;
pub mod gamepath;
pub mod model;
pub mod saved;

#[cfg(test)]
mod tests {
    use super::detect::*;
    use super::*;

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
        let s = phase_stats(&[
            Probe::Ok(10.0),
            Probe::Ok(20.0),
            Probe::Timeout(1200.0),
            Probe::Ok(30.0),
            Probe::Error,
            Probe::Error,
            Probe::Skipped,
        ]);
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
            Probe::Ok(20.0),
            Probe::Ok(150.0),
            Probe::Ok(21.0), // isolated 1-run
            Probe::Ok(20.0),
            Probe::Ok(200.0),
            Probe::Timeout(1000.0),
            Probe::Ok(19.0), // isolated 2-run
            Probe::Ok(80.0),
            Probe::Ok(90.0),
            Probe::Ok(95.0),
            Probe::Ok(99.0),
            Probe::Ok(20.0),  // 4-run: sustained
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

    // Fixtures for the validity/assessment pipeline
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
        let eth = PathInfo {
            adapter: Some("Ethernet".into()),
            adapter_desc: Some("Intel(R) Ethernet Controller I225-V".into()),
            medium: Some("ethernet"),
            ..Default::default()
        };
        let (w, other) = route_wifi(&wlan, Some(&eth));
        assert!(w.is_none(), "Ethernet route must not borrow the Wi-Fi link");
        assert!(other);
        let wifi = PathInfo {
            adapter: Some("Wi-Fi".into()),
            adapter_desc: Some("Intel(R) Wi-Fi 6E AX211 160MHz".into()),
            medium: Some("wifi"),
            ..Default::default()
        };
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
}
