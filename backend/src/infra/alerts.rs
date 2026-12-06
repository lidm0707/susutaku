//! Discord webhook alerts on agent run finish. The webhook URL is
//! write-only: stored in `setting.json`, never logged or returned.

use std::time::Duration;

use super::zai::settings::{SettingsState, read_doc};

pub const FIELD_WEBHOOK_URL: &str = "alert_discord_webhook_url";
pub const WEBHOOK_TIMEOUT_SECS: u64 = 5;

pub fn read_webhook() -> Option<String> {
    read_doc()
        .get(FIELD_WEBHOOK_URL)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
}

/// Fire-and-forget POST of the run result to the configured webhook.
/// Failures are swallowed — alerts must never break the run path.
pub fn notify_agent_finished(settings: &SettingsState, agent: &str, status: &str) {
    let Some(url) = settings.alert_webhook() else {
        return;
    };
    let body =
        serde_json::json!({ "content": format!("agent {agent} finished: {status}") }).to_string();
    let res = ureq::post(&url)
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(WEBHOOK_TIMEOUT_SECS))
        .send_string(&body);
    if res.is_err() {
        tracing::warn!("discord alert delivery failed");
    }
}

/// Post a finished routine run to the webhook, pinging the routine's
/// mentions. `allowed_mentions` lists exactly those targets, so text in the
/// run summary can never ping anyone else. Blocking: call from
/// `spawn_blocking`. Errors are logged, never returned.
pub fn notify_routine_finished(
    url: &str,
    name: &str,
    ok: bool,
    summary: &str,
    mentions: &[task_rs::DiscordMention],
) {
    use task_rs::DiscordMention as M;
    let pick = |want: fn(&M) -> Option<&String>| -> Vec<&String> {
        mentions.iter().filter_map(want).collect()
    };
    let users = pick(|m| match m {
        M::User(id) => Some(id),
        _ => None,
    });
    let roles = pick(|m| match m {
        M::Role(id) => Some(id),
        _ => None,
    });
    // @everyone and @here are both governed by the "everyone" parse type.
    let parse: Vec<&str> = mentions
        .iter()
        .any(|m| matches!(m, M::Everyone | M::Here))
        .then_some("everyone")
        .into_iter()
        .collect();
    let body = serde_json::json!({
        "content": task_rs::routine_finish_message(name, ok, summary, mentions),
        "allowed_mentions": { "parse": parse, "users": users, "roles": roles },
    })
    .to_string();
    let res = ureq::post(url)
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(WEBHOOK_TIMEOUT_SECS))
        .send_string(&body);
    if let Err(e) = res {
        // ureq's error text can echo the URL; log only the status.
        let code = match e {
            ureq::Error::Status(code, _) => code.to_string(),
            ureq::Error::Transport(_) => "transport".to_owned(),
        };
        tracing::warn!("discord routine alert for \"{name}\" failed: {code}");
    }
}
