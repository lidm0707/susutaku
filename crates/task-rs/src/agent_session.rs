//! Agent sessions: one row per sandbox an agent works in (chat thread,
//! one-turn chat, card run slot, AGENT_RUN slot). Lets the UI answer "how
//! many agents are running, doing what" and find each session's
//! `context.md`. Pure model — the SQL lives in the backend's postgres adapter.

use std::collections::BTreeMap;

use serde::Serialize;

/// Default and maximum page size for listing.
pub const SESSION_LIST_DEFAULT: i64 = 50;
pub const SESSION_LIST_MAX: i64 = 500;

/// Where a session is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Running,
    Finished,
    /// Still marked running when the backend restarted: its owner is gone.
    Interrupted,
}

impl SessionStatus {
    pub const ALL: [SessionStatus; 3] = [Self::Running, Self::Finished, Self::Interrupted];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// New session as reported by its owner.
#[derive(Debug, Clone)]
pub struct AgentSessionNew {
    pub kind: String,
    pub key: String,
    pub agent: String,
    pub work_tree: String,
    pub context_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSessionRow {
    pub id: i64,
    pub kind: String,
    pub key: String,
    pub agent: String,
    pub work_tree: String,
    pub status: String,
    pub runs: i64,
    pub last_cmd: Option<String>,
    /// Live `context.md` while running, the archived copy once finished.
    pub context_path: String,
    pub started_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
}

/// List filter; `None` status = every status.
#[derive(Debug, Clone, Default)]
pub struct AgentSessionFilter {
    pub status: Option<SessionStatus>,
    pub limit: Option<i64>,
}

impl AgentSessionFilter {
    pub fn page_size(&self) -> i64 {
        self.limit
            .unwrap_or(SESSION_LIST_DEFAULT)
            .clamp(1, SESSION_LIST_MAX)
    }
}

/// Running sessions in total and per kind.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SessionCounts {
    pub running: i64,
    pub by_kind: BTreeMap<String, i64>,
}

impl SessionCounts {
    /// Fold `(kind, count)` pairs of running sessions.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, i64)>) -> Self {
        let mut c = Self::default();
        for (kind, n) in pairs {
            c.running += n;
            *c.by_kind.entry(kind).or_default() += n;
        }
        c
    }
}

/// Longest `last_cmd` kept (chars).
pub const LAST_CMD_MAX_CHARS: usize = 300;

/// `cmd` trimmed to its first line and [`LAST_CMD_MAX_CHARS`].
pub fn last_cmd_summary(cmd: &str) -> String {
    cmd.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(LAST_CMD_MAX_CHARS)
        .collect()
}
