#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Rate limits are told apart from ordinary failures: a throttle waits and
//! tries again, a used-up quota stops the run with its reset time.

use std::time::Duration;

use backend::domain::valueobject::rate_limit::{
    RATE_LIMIT_BACKOFF_BASE_SECS, RATE_LIMIT_BACKOFF_MAX_SECS, RATE_LIMIT_RESET_SLACK_SECS,
    RATE_LIMIT_WAIT_BUDGET_SECS, RateLimit, backoff,
};

const NOW: u64 = 1_800_000_000;
const BUDGET: Duration = Duration::from_secs(RATE_LIMIT_WAIT_BUDGET_SECS);

#[test]
fn ordinary_errors_are_not_rate_limits() {
    assert_eq!(RateLimit::detect("http 500: internal error"), None);
    assert_eq!(RateLimit::detect("claude returned no reply"), None);
    assert_eq!(RateLimit::detect("inference: engine dropped or rejected the job"), None);
}

#[test]
fn http_429_is_a_throttle() {
    let limit = RateLimit::detect(r#"http 429: {"error":{"code":"1302","message":"slow down"}}"#);
    assert_eq!(limit, Some(RateLimit::Throttled { retry_after: None }));
    assert!(RateLimit::detect("Too Many Requests").is_some());
    assert!(RateLimit::detect("API Error: 529 Overloaded").is_some());
}

#[test]
fn a_retry_after_hint_sets_the_wait() {
    let limit = RateLimit::detect("rate limit exceeded, try again in 30 seconds").unwrap();
    assert_eq!(limit, RateLimit::Throttled { retry_after: Some(Duration::from_secs(30)) });
    assert_eq!(limit.wait(0, NOW, BUDGET), Some(Duration::from_secs(30)));
}

#[test]
fn throttles_back_off_exponentially_up_to_the_cap() {
    assert_eq!(backoff(0), Duration::from_secs(RATE_LIMIT_BACKOFF_BASE_SECS));
    assert_eq!(backoff(1), Duration::from_secs(RATE_LIMIT_BACKOFF_BASE_SECS * 2));
    assert_eq!(backoff(40), Duration::from_secs(RATE_LIMIT_BACKOFF_MAX_SECS));
}

#[test]
fn a_throttle_past_the_budget_stops() {
    let limit = RateLimit::Throttled { retry_after: None };
    assert_eq!(limit.wait(0, NOW, Duration::from_secs(1)), None);
}

#[test]
fn claude_usage_limit_with_epoch_waits_until_reset_when_close() {
    let reset = NOW + 60;
    let limit = RateLimit::detect(&format!("Claude AI usage limit reached|{reset}")).unwrap();
    assert_eq!(limit, RateLimit::QuotaReached { reset_at: Some(reset) });
    assert_eq!(
        limit.wait(0, NOW, BUDGET),
        Some(Duration::from_secs(60 + RATE_LIMIT_RESET_SLACK_SECS))
    );
}

#[test]
fn a_far_reset_or_unknown_reset_stops_now() {
    let far = RateLimit::QuotaReached { reset_at: Some(NOW + 3 * 3600) };
    assert_eq!(far.wait(0, NOW, BUDGET), None);
    let limit = RateLimit::detect("5-hour limit reached ∙ resets 3pm").unwrap();
    assert_eq!(limit, RateLimit::QuotaReached { reset_at: None });
    assert_eq!(limit.wait(0, NOW, BUDGET), None);
}

#[test]
fn describe_names_the_reset_time() {
    let note = RateLimit::QuotaReached { reset_at: Some(NOW) }.describe();
    assert!(note.contains("resets 2027-01-15"), "{note}");
}
