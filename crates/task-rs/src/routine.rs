use serde::{Deserialize, Serialize};

pub type RoutineId = u64;

/// Run triggers for `routine_runs.trigger`.
pub const ROUTINE_TRIGGER_MANUAL: &str = "manual";
pub const ROUTINE_TRIGGER_CRON: &str = "cron";
/// A run started by a reply from the run's HTML page (inbox / routine view).
pub const ROUTINE_TRIGGER_REPLY: &str = "reply";

/// Who may see/handle routines: the owner role only (API enforces).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRow {
    pub id: i64,
    pub name: String,
    /// 5-field UTC cron expression.
    pub cron: String,
    /// Agent whose persona/model runs the routine; empty = default engine.
    pub agent: String,
    /// What the routine does each run.
    pub instruction: String,
    /// Disabled routines stay listed but never schedule.
    pub enabled: bool,
    /// Post the finish to the Discord alert webhook.
    pub discord_notify: bool,
    /// Who to ping on finish: see [`parse_discord_mentions`].
    pub discord_mention: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRunRow {
    pub id: i64,
    pub routine_id: i64,
    /// "manual" | "cron".
    pub trigger: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub ok: bool,
    /// Short preview of `output` ([`ROUTINE_SUMMARY_CHARS`]).
    pub summary: String,
    /// The run's full reply (or failure note).
    pub output: String,
}

/// Opening fence of an HTML block in model output.
const HTML_FENCE: &str = "```html";
const FENCE: &str = "```";

/// The HTML page in a run's output, if any: the first ```html fenced block,
/// or the whole output when it is itself a document (`<!doctype` / `<html`).
pub fn extract_html(output: &str) -> Option<String> {
    let lower = output.to_ascii_lowercase();
    if let Some(start) = lower.find(HTML_FENCE) {
        let body = &output[start + HTML_FENCE.len()..];
        let end = body.find(FENCE).unwrap_or(body.len());
        let html = body[..end].trim();
        return (!html.is_empty()).then(|| html.to_owned());
    }
    let trimmed = lower.trim_start();
    (trimmed.starts_with("<!doctype html") || trimmed.starts_with("<html"))
        .then(|| output.trim().to_owned())
}

/// The output with its HTML block removed — the prose around the page.
pub fn text_without_html(output: &str) -> String {
    let lower = output.to_ascii_lowercase();
    let Some(start) = lower.find(HTML_FENCE) else {
        return if extract_html(output).is_some() { String::new() } else { output.trim().to_owned() };
    };
    let after = &output[start + HTML_FENCE.len()..];
    let rest = after.find(FENCE).map(|e| &after[e + FENCE.len()..]).unwrap_or("");
    format!("{}\n{}", output[..start].trim(), rest.trim()).trim().to_owned()
}

/// Length of a routine run's stored preview, in characters.
pub const ROUTINE_SUMMARY_CHARS: usize = 400;

/// Preview of a run's output: its first [`ROUTINE_SUMMARY_CHARS`] characters.
pub fn routine_summary(output: &str) -> String {
    output.chars().take(ROUTINE_SUMMARY_CHARS).collect()
}

/// Body of a create/update routine request (backend API reuses this shape).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct RoutineDraft {
    pub name: String,
    pub cron: String,
    pub agent: String,
    pub instruction: String,
    pub enabled: bool,
    pub discord_notify: bool,
    pub discord_mention: String,
}

// ---- Discord finish alerts: mention parsing + message text (pure) ----

/// Longest mention string a routine may store.
pub const DISCORD_MENTION_MAX_CHARS: usize = 300;
/// Discord rejects webhook `content` longer than this.
pub const DISCORD_CONTENT_MAX_CHARS: usize = 2000;
/// Characters of the run summary quoted in the alert.
pub const DISCORD_SUMMARY_CHARS: usize = 1200;
/// Prefix that marks a bare id as a role (`role:123`).
pub const DISCORD_ROLE_PREFIX: &str = "role:";

/// One ping target. Discord webhooks cannot resolve `@username`, so
/// users and roles are given by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscordMention {
    Everyone,
    Here,
    User(String),
    Role(String),
}

impl DiscordMention {
    /// The token Discord turns into a ping inside `content`.
    pub fn render(&self) -> String {
        match self {
            Self::Everyone => "@everyone".to_owned(),
            Self::Here => "@here".to_owned(),
            Self::User(id) => format!("<@{id}>"),
            Self::Role(id) => format!("<@&{id}>"),
        }
    }

    fn parse(token: &str) -> Result<Self, String> {
        let snowflake = |s: &str| -> Option<String> {
            (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit())).then(|| s.to_owned())
        };
        let inner = token
            .strip_prefix("<@")
            .and_then(|t| t.strip_suffix('>'));
        let parsed = match (token, inner) {
            ("@everyone", _) => Some(Self::Everyone),
            ("@here", _) => Some(Self::Here),
            (_, Some(i)) => match i.strip_prefix('&') {
                Some(role) => snowflake(role).map(Self::Role),
                None => snowflake(i.trim_start_matches('!')).map(Self::User),
            },
            (t, None) => match t.strip_prefix(DISCORD_ROLE_PREFIX) {
                Some(role) => snowflake(role).map(Self::Role),
                None => snowflake(t).map(Self::User),
            },
        };
        parsed.ok_or_else(|| {
            format!(
                "unknown mention `{token}`: use @everyone, @here, a user id, <@id>, <@&id> or role:id"
            )
        })
    }
}

/// Parse a routine's mention field: tokens separated by spaces or commas.
/// Empty = no ping. Duplicates are dropped, order kept.
pub fn parse_discord_mentions(raw: &str) -> Result<Vec<DiscordMention>, String> {
    if raw.chars().count() > DISCORD_MENTION_MAX_CHARS {
        return Err(format!(
            "mention is longer than {DISCORD_MENTION_MAX_CHARS} characters"
        ));
    }
    let mut out: Vec<DiscordMention> = Vec::new();
    for token in raw.split([' ', ',', '\n', '\t']).filter(|t| !t.is_empty()) {
        let m = DiscordMention::parse(token)?;
        if !out.contains(&m) {
            out.push(m);
        }
    }
    Ok(out)
}

/// Webhook `content` for a finished routine run, kept under Discord's limit.
pub fn routine_finish_message(
    name: &str,
    ok: bool,
    summary: &str,
    mentions: &[DiscordMention],
) -> String {
    let pings: Vec<String> = mentions.iter().map(DiscordMention::render).collect();
    let status = if ok { "✅ finished" } else { "❌ failed" };
    let mut head = format!("routine **{name}** {status}");
    if !pings.is_empty() {
        head = format!("{} {head}", pings.join(" "));
    }
    let summary = summary.trim();
    let body = if summary.is_empty() {
        head
    } else {
        let quoted: String = summary.chars().take(DISCORD_SUMMARY_CHARS).collect();
        let quoted = quoted
            .lines()
            .map(|l| format!("> {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{head}\n{quoted}")
    };
    body.chars().take(DISCORD_CONTENT_MAX_CHARS).collect()
}
