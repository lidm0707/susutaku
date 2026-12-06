//! `context.md`: the sandbox transcript as Markdown people and agents can
//! read. Written next to the workspace (never inside it), mounted read-only
//! at `/context.md` in the container, archived when the session ends.

use crate::sandbox_abstract_layer::{HistoryEntry, Role, SandboxState};

/// File name beside the workspace dir.
pub const CONTEXT_FILE: &str = "context.md";
/// Where the container sees it (read-only).
pub const CONTEXT_MOUNT: &str = "/context.md";
/// Shortest Markdown code fence.
const MIN_FENCE: usize = 3;

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Agent => "agent",
        Role::Tool => "tool",
    }
}

/// A backtick fence longer than any backtick run in `text`, so command
/// output can never close it early.
fn fence_for(text: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(MIN_FENCE))
}

/// Render the sandbox state as Markdown: a header, then one fenced block
/// per transcript entry (oldest first; the transcript is already
/// token-budgeted, so this stays bounded).
pub fn render(sandbox_id: &str, state: &SandboxState, updated_unix: u64) -> String {
    let mut md = format!(
        "# Agent context\n\n- sandbox: `{sandbox_id}`\n- cwd: `{}`\n- updated (unix): {updated_unix}\n- entries: {}\n",
        if state.cwd.is_empty() { "." } else { &state.cwd },
        state.history.len()
    );
    for (i, HistoryEntry { role, content }) in state.history.iter().enumerate() {
        let fence = fence_for(content);
        md.push_str(&format!(
            "\n## {} · {}\n\n{fence}text\n{}\n{fence}\n",
            i + 1,
            role_label(*role),
            content.trim_end()
        ));
    }
    md
}
