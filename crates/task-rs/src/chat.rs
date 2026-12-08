//! Chat transcript model: threads + messages rows and role consts.
//! Pure model — the SQL lives in the backend's postgres adapter.

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct ChatThreadRow {
    pub id: i64,
    pub agent: String,
    pub title: String,
    pub project_id: Option<i64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct ChatMessageRow {
    pub id: i64,
    pub thread_id: i64,
    pub role: String,
    pub text: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub const ROLE_USER: &str = "user";
pub const ROLE_ASSISTANT: &str = "assistant";

/// Characters of one earlier message kept in the history block.
pub const HISTORY_MSG_MAX_CHARS: usize = 4_000;
/// Characters of the whole history block (newest turns win).
pub const HISTORY_MAX_CHARS: usize = 16_000;
/// Marks a message cut to [`HISTORY_MSG_MAX_CHARS`].
pub const HISTORY_CUT_MARK: &str = " …[cut]";
/// Head of the history block inside a chat prompt.
pub const HISTORY_HEADER: &str = "CONVERSATION SO FAR (this chat thread only, oldest first — continue it; the new message follows):\n";

/// A thread's earlier turns as a prompt block, so a one-shot model call
/// continues the conversation. Keeps the newest turns that fit `budget`
/// characters (oldest dropped first), each cut to
/// [`HISTORY_MSG_MAX_CHARS`]; empty when there is nothing to carry.
pub fn history_block(msgs: &[ChatMessageRow], budget: usize) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut used = 0usize;
    for m in msgs.iter().rev() {
        let text = m.text.trim();
        if text.is_empty() {
            continue;
        }
        let mut line: String = text.chars().take(HISTORY_MSG_MAX_CHARS).collect();
        if text.chars().count() > HISTORY_MSG_MAX_CHARS {
            line.push_str(HISTORY_CUT_MARK);
        }
        let line = format!("{}: {line}\n", m.role);
        let size = line.chars().count();
        if used + size > budget {
            break;
        }
        used += size;
        kept.push(line);
    }
    if kept.is_empty() {
        return String::new();
    }
    kept.reverse();
    format!("{HISTORY_HEADER}{}", kept.concat())
}
