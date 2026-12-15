//! Chat through the claude CLI (`claude -p --output-format stream-json`)
//! using the shared login.

use std::io::{BufRead, BufReader};

use serde_json::Value;

use crate::infra::claude::auth::claude_home;
use crate::infra::cli_child::ChildSlot;

const RESULT_EVENT: &str = "result";
const ASSISTANT_EVENT: &str = "assistant";
const RESULT_TEXT: &str = "result";
const IS_ERROR: &str = "is_error";
/// The turn was abandoned by its caller and the CLI killed.
pub const NOTE_KILLED: &str = "claude turn stopped: the caller gave up on it";
/// `is_error` result with no text of its own.
pub const NOTE_CLI_ERROR: &str = "claude reported an error with no message";

/// Run one prompt through the claude CLI, return the final result text.
/// `model`: CLI alias or id; `None` = the CLI default.
pub fn chat(prompt: &str, model: Option<&str>) -> Result<String, String> {
    chat_in(prompt, model, &ChildSlot::default())
}

/// [`chat`] with the CLI child held in `slot`, so a caller that gives up on
/// the turn can kill it (a rate-limited CLI keeps retrying on its own).
pub fn chat_in(prompt: &str, model: Option<&str>, slot: &ChildSlot) -> Result<String, String> {
    claude_cli::check_available().map_err(|e| format!("claude CLI unavailable: {e}"))?;
    let mut child = claude_cli::exec_json(prompt, &claude_home(), model)
        .map_err(|e| format!("claude spawn failed: {e}"))?;
    let stdout = child.stdout.take();
    if !slot.hold(child) {
        return Err(NOTE_KILLED.to_owned());
    }
    let mut text = String::new();
    let mut err = String::new();
    if let Some(stdout) = stdout {
        for line in BufReader::new(stdout).lines() {
            let line = match line {
                Ok(line) => line,
                Err(e) => {
                    slot.kill();
                    return Err(format!("claude stream failed: {e}"));
                }
            };
            extract(&line, &mut text, &mut err);
        }
    }
    match slot.take() {
        Some(mut child) => {
            child.wait().map_err(|e| format!("claude stream failed: {e}"))?;
        }
        None => return Err(NOTE_KILLED.to_owned()),
    }
    if text.is_empty() {
        return Err(if err.is_empty() {
            "claude returned no reply".to_string()
        } else {
            err
        });
    }
    Ok(text)
}

/// Prefer the final `result` payload; fall back to the last assistant text.
/// A `result` with `is_error: true` (usage limit, API error) is an error,
/// never a reply: it clears any text so far — the CLI also emits the limit
/// note as a synthetic assistant message — and lands in `err`.
pub fn extract(line: &str, text: &mut String, err: &mut String) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    match v.get("type").and_then(Value::as_str) {
        Some(RESULT_EVENT) if v.get(IS_ERROR).and_then(Value::as_bool) == Some(true) => {
            text.clear();
            let note = v
                .get(RESULT_TEXT)
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .unwrap_or(NOTE_CLI_ERROR);
            err.clear();
            err.push_str(note);
        }
        Some(RESULT_EVENT) => {
            if let Some(r) = v.get(RESULT_TEXT).and_then(Value::as_str) {
                text.clear();
                text.push_str(r);
            } else if let Some(e) = v.get("error").and_then(Value::as_str) {
                err.push_str(e);
            }
        }
        Some(ASSISTANT_EVENT) => {
            if let Some(t) = assistant_text(&v) {
                text.clear();
                text.push_str(&t);
            }
        }
        _ => {}
    }
}

/// Concatenate the text blocks of an assistant event message.
fn assistant_text(v: &Value) -> Option<String> {
    let content = v.get("message")?.get("content")?.as_array()?;
    let mut out = String::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) == Some("text")
            && let Some(t) = block.get("text").and_then(Value::as_str)
        {
            out.push_str(t);
        }
    }
    (!out.is_empty()).then_some(out)
}
