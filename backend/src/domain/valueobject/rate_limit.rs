//! Value object: a provider said "slow down" or "you are out of quota".
//!
//! Engines report failures as plain text (`http 429: …`, the claude CLI's
//! `usage limit reached|<epoch>`, …). A rate limit is not an ordinary
//! failure: retrying every 2 s burns the retries while the limit is still on,
//! and a CLI that backs off by itself makes the run look stuck. This turns
//! the error text into what to do next: wait (how long) or stop now.

use std::time::Duration;

/// First wait after a throttle with no hint; doubles per throttle.
pub const RATE_LIMIT_BACKOFF_BASE_SECS: u64 = 10;
/// Longest single wait after a throttle.
pub const RATE_LIMIT_BACKOFF_MAX_SECS: u64 = 120;
/// Total time one inference turn may spend waiting on rate limits before
/// the run fails with the limit as its reason.
pub const RATE_LIMIT_WAIT_BUDGET_SECS: u64 = 900;
/// Added to a known reset time so the next try lands after it.
pub const RATE_LIMIT_RESET_SLACK_SECS: u64 = 5;
/// Highest doubling step (2^6 × base already exceeds the max wait).
const BACKOFF_SHIFT_MAX: u32 = 6;
/// Epoch seconds below this are not a reset time (claude CLI's
/// `limit reached|<epoch>`): 2001-09-09, before any plausible reset.
const EPOCH_MIN_SECS: u64 = 1_000_000_000;
/// The claude CLI separates its usage-limit note and the reset epoch.
const RESET_EPOCH_SEPARATOR: char = '|';

/// Text that marks a short-lived throttle: wait and try again.
const THROTTLE_MARKERS: &[&str] = &[
    "http 429",
    "status 429",
    "429 too many",
    "too many requests",
    "rate limit",
    "rate_limit",
    "ratelimit",
    "overloaded",
    "http 529",
    "high concurrency",
];
/// Text that marks a used-up plan or balance: it resets in hours, if ever.
const QUOTA_MARKERS: &[&str] = &[
    "usage limit",
    "hit your limit",
    "limit reached",
    "limit will reset",
    "quota exceeded",
    "exceeded your current quota",
    "insufficient_quota",
    "insufficient balance",
];
/// Phrases followed by a wait in seconds (`retry after 30`, `try again in 12s`).
const RETRY_AFTER_MARKERS: &[&str] = &["retry-after:", "retry after", "try again in"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimit {
    /// Too many requests right now: back off and try again.
    Throttled { retry_after: Option<Duration> },
    /// The plan or balance is used up; `reset_at` (unix seconds) when known.
    QuotaReached { reset_at: Option<u64> },
}

impl RateLimit {
    /// Classify an engine error; `None` = an ordinary failure.
    pub fn detect(error: &str) -> Option<Self> {
        let lower = error.to_lowercase();
        let has = |markers: &[&str]| markers.iter().any(|m| lower.contains(m));
        match (has(QUOTA_MARKERS), has(THROTTLE_MARKERS)) {
            (true, _) => Some(Self::QuotaReached {
                reset_at: reset_epoch(error),
            }),
            (false, true) => Some(Self::Throttled {
                retry_after: retry_after(&lower),
            }),
            (false, false) => None,
        }
    }

    /// How long to wait before the next try, or `None` to stop now.
    /// `throttles` = throttles already waited out in this turn, `now` =
    /// unix seconds, `budget_left` = wait time this turn still has.
    pub fn wait(&self, throttles: u32, now: u64, budget_left: Duration) -> Option<Duration> {
        let wait = match self {
            Self::Throttled { retry_after } => retry_after.unwrap_or_else(|| backoff(throttles)),
            Self::QuotaReached { reset_at: None } => return None,
            Self::QuotaReached {
                reset_at: Some(at),
            } => Duration::from_secs(at.saturating_sub(now) + RATE_LIMIT_RESET_SLACK_SECS),
        };
        (wait <= budget_left).then_some(wait)
    }

    /// Short human note for the card progress and the failed run.
    pub fn describe(&self) -> String {
        match self {
            Self::Throttled { .. } => "rate limited".to_owned(),
            Self::QuotaReached { reset_at: None } => "usage limit reached".to_owned(),
            Self::QuotaReached {
                reset_at: Some(at),
            } => match chrono::DateTime::from_timestamp(*at as i64, 0) {
                Some(t) => format!("usage limit reached — resets {}", t.format("%Y-%m-%d %H:%M UTC")),
                None => "usage limit reached".to_owned(),
            },
        }
    }
}

/// Exponential backoff: base × 2^throttles, capped.
pub fn backoff(throttles: u32) -> Duration {
    let secs = RATE_LIMIT_BACKOFF_BASE_SECS << throttles.min(BACKOFF_SHIFT_MAX);
    Duration::from_secs(secs.min(RATE_LIMIT_BACKOFF_MAX_SECS))
}

/// `…limit reached|1750000000` → the epoch after the separator.
fn reset_epoch(error: &str) -> Option<u64> {
    let (_, tail) = error.rsplit_once(RESET_EPOCH_SEPARATOR)?;
    let digits: String = tail.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|&s| s >= EPOCH_MIN_SECS)
}

/// Seconds named after a retry-after phrase, if any.
fn retry_after(lower: &str) -> Option<Duration> {
    RETRY_AFTER_MARKERS.iter().find_map(|marker| {
        let (_, tail) = lower.split_once(marker)?;
        let digits: String = tail
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok().map(Duration::from_secs)
    })
}
