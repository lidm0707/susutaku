//! Agent sessions: one record per sandbox an agent works in, whoever owns
//! it (manager slots for card runs / AGENT_RUN, thread environments for
//! chat). Owners report lifecycle events to a [`SessionObserver`]; the
//! backend persists them, so one table answers "how many agents are
//! running, doing what" and keeps each session's `context.md`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where finished sessions' `context.md` files are archived.
pub const HISTORY_ROOT: &str = "work/history";

/// What kind of owner a session has; each variant knows its wire name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// A chat thread's environment (kept across turns).
    Chat,
    /// A chat turn without a thread (deleted at turn end).
    OneTurn,
    /// A card run's manager task slot (`agent#task`).
    Card,
    /// A bare manager slot (`AGENT_RUN`, manager API).
    AgentRun,
}

impl SessionKind {
    pub const ALL: [SessionKind; 4] = [Self::Chat, Self::OneTurn, Self::Card, Self::AgentRun];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::OneTurn => "one_turn",
            Self::Card => "card",
            Self::AgentRun => "agent_run",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// A session that just started.
#[derive(Debug, Clone)]
pub struct SessionStart {
    pub kind: SessionKind,
    /// Owner-unique key (slot key or thread key).
    pub key: String,
    pub agent: String,
    pub work_tree: PathBuf,
    /// Live `context.md`.
    pub context: PathBuf,
}

/// Receives session lifecycle events. Called from blocking threads; an
/// implementation must not block (queue the write).
pub trait SessionObserver: Send + Sync {
    fn started(&self, start: SessionStart);
    /// One command ran in the session `key`.
    fn ran(&self, key: &str, cmd: &str);
    /// The session ended; `archived` is where its context now lives.
    fn finished(&self, key: &str, archived: Option<PathBuf>);
}

/// Dir-name-safe form of a session key.
pub fn safe_key(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Archive path for session `key` ending now: `work/history/<key>-<unix>.md`.
pub fn history_path(key: &str) -> PathBuf {
    history_path_in(Path::new(HISTORY_ROOT), key)
}

/// [`history_path`] under an explicit root (tests).
pub fn history_path_in(root: &Path, key: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    root.join(format!("{}-{now}.md", safe_key(key)))
}
