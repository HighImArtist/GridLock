//! Staying within what the speed test server allows.
use super::*;

// speed.cloudflare.com answers 429 after a lot of test traffic from one
// connection (several tests or A/B rounds in a row). Retrying makes the block
// longer, so the first 429 ends the test, and no new load starts until the wait
// Cloudflare asked for (or a default, when it doesn't say) has passed.

/// When Cloudflare gives no Retry-After.
pub(super) const RATE_LIMIT_DEFAULT_S: u64 = 180;
/// Unix seconds before which no new GridLock load is started.
pub(super) static BLOCKED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Retry-After as delay-seconds. (The HTTP-date form isn't used by Cloudflare's
/// speed-test endpoints; it falls back to the default wait.)
pub fn parse_retry_after(v: &str) -> Option<u64> {
    v.trim().parse::<u64>().ok()
}

pub(super) fn unix_now() -> u64 {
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

pub(super) fn fmt_wait(s: u64) -> String {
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
