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

/// Embed colours: Discord's own green / red.
const COLOR_OK: u32 = 0x3BA55D;
const COLOR_FAILED: u32 = 0xED4245;
/// Discord caps an embed description at 4096 characters.
const EMBED_DESCRIPTION_MAX: usize = 4000;
const PREVIEW_FILE: &str = "preview.png";
const PAGE_FILE: &str = "page.html";
const FOOTER: &str = "susutaku";

/// Fire-and-forget POST of the run result to the configured webhook, as an
/// embed. Failures are swallowed — alerts must never break the run path.
pub fn notify_agent_finished(settings: &SettingsState, agent: &str, status: &str) {
    let Some(url) = settings.alert_webhook() else {
        return;
    };
    let ok = status.eq_ignore_ascii_case("ok") || status.eq_ignore_ascii_case("done");
    let payload = serde_json::json!({
        "embeds": [{
            "title": format!("🤖 agent {agent}"),
            "description": format!("{} {status}", status_icon(ok)),
            "color": if ok { COLOR_OK } else { COLOR_FAILED },
            "footer": { "text": FOOTER },
            "timestamp": chrono::Utc::now().to_rfc3339(),
        }],
        "allowed_mentions": { "parse": [] },
    });
    if let Err(e) = send(&url, &payload, &[]) {
        tracing::warn!("discord alert delivery failed: {e}");
    }
}

/// A finished routine run, ready to post.
pub struct RoutinePost {
    pub name: String,
    pub agent: String,
    pub trigger: String,
    pub ok: bool,
    pub output: String,
    pub mentions: Vec<task_rs::DiscordMention>,
}

/// Post a finished routine run to the webhook as a rich embed. When the
/// output carries an HTML page, it is rendered to a PNG (embed image) and
/// attached as `page.html` too. Mentions ping only the routine's own targets
/// (`allowed_mentions`), so text in the output can never ping anyone else.
/// Blocking: call from `spawn_blocking`. Errors are logged, never returned.
pub fn notify_routine_finished(url: &str, post: &RoutinePost) {
    use task_rs::DiscordMention as M;
    let mentions = &post.mentions;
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
    let pings: Vec<String> = mentions.iter().map(M::render).collect();

    let html = task_rs::extract_html(&post.output);
    let png = html.as_deref().and_then(super::screenshot::render_png);
    let mut text = task_rs::text_without_html(&post.output);
    if text.is_empty() && html.is_some() {
        text = "📄 the page is attached below".to_owned();
    }
    let description: String = text.chars().take(EMBED_DESCRIPTION_MAX).collect();
    let agent = if post.agent.is_empty() { "default engine" } else { &post.agent };
    let mut embed = serde_json::json!({
        "title": format!("🗓️ {}", post.name),
        "description": description,
        "color": if post.ok { COLOR_OK } else { COLOR_FAILED },
        "fields": [
            { "name": "status", "value": format!("{} {}", status_icon(post.ok), if post.ok { "finished" } else { "failed" }), "inline": true },
            { "name": "agent", "value": agent, "inline": true },
            { "name": "trigger", "value": post.trigger, "inline": true },
        ],
        "footer": { "text": format!("{FOOTER} · routine") },
        "timestamp": chrono::Utc::now().to_rfc3339(),
    });
    let mut files: Vec<Attachment> = Vec::new();
    if let Some(png) = png {
        embed["image"] = serde_json::json!({ "url": format!("attachment://{PREVIEW_FILE}") });
        files.push(Attachment { name: PREVIEW_FILE, mime: "image/png", bytes: png });
    }
    if let Some(html) = html {
        files.push(Attachment { name: PAGE_FILE, mime: "text/html", bytes: html.into_bytes() });
    }
    let payload = serde_json::json!({
        "content": pings.join(" "),
        "embeds": [embed],
        "allowed_mentions": { "parse": parse, "users": users, "roles": roles },
    });
    if let Err(code) = send(url, &payload, &files) {
        tracing::warn!("discord routine alert for \"{}\" failed: {code}", post.name);
    }
}

fn status_icon(ok: bool) -> &'static str {
    if ok { "✅" } else { "❌" }
}

struct Attachment {
    name: &'static str,
    mime: &'static str,
    bytes: Vec<u8>,
}

/// JSON post, or multipart (`payload_json` + `files[n]`) when there are
/// attachments. Errors carry only a status — ureq's text can echo the URL.
fn send(url: &str, payload: &serde_json::Value, files: &[Attachment]) -> Result<(), String> {
    let req = ureq::post(url).timeout(Duration::from_secs(WEBHOOK_TIMEOUT_SECS));
    let res = if files.is_empty() {
        req.set("Content-Type", "application/json").send_string(&payload.to_string())
    } else {
        let boundary = format!(
            "susutaku-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        );
        let body = multipart(&boundary, payload, files);
        req.set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send_bytes(&body)
    };
    res.map(|_| ()).map_err(|e| match e {
        ureq::Error::Status(code, _) => code.to_string(),
        ureq::Error::Transport(_) => "transport".to_owned(),
    })
}

fn multipart(boundary: &str, payload: &serde_json::Value, files: &[Attachment]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n"
        )
        .as_bytes(),
    );
    for (i, f) in files.iter().enumerate() {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files[{i}]\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                f.name, f.mime
            )
            .as_bytes(),
        );
        body.extend_from_slice(&f.bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}
