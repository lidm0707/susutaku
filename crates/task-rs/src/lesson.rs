//! Lessons: what an agent says it should do differently after a run it
//! failed by itself. A lesson changes nothing until a person accepts it;
//! accepted ones open the agent's later card prompts. Pure data.

use serde::{Deserialize, Serialize};

/// Longest lesson kept, and how many lines of the reply are read.
pub const LESSON_MAX_CHARS: usize = 400;
pub const LESSON_MAX_LINES: usize = 3;
/// Accepted lessons shown in a prompt (the newest).
pub const LESSONS_IN_PROMPT: i64 = 8;
/// No new lesson is asked for while this many wait for an answer.
pub const LESSONS_PENDING_MAX: i64 = 10;
/// Default and largest page of `GET /api/lessons`.
pub const LESSON_LIST_DEFAULT: i64 = 50;
pub const LESSON_LIST_MAX: i64 = 200;
/// What the agent replies when a failure teaches nothing.
pub const LESSON_NONE: &str = "NONE";
pub const LESSON_PROMPT: &str = "\n\nThe run above FAILED. Do not continue the task. Reply with ONE lesson for your future runs of OTHER tasks: what to do differently, as an instruction to yourself that starts with a verb, at most 3 short lines, no tool line. Name the general mistake, not this task's details, and never repeat a password, token or key. If the failure teaches nothing general, reply with exactly NONE.";
pub const LESSONS_HEADING: &str = "LESSONS from your earlier runs (a person accepted each one; follow them):\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonStatus {
    Proposed,
    Accepted,
    Rejected,
}

impl LessonStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "proposed" => Some(Self::Proposed),
            "accepted" => Some(Self::Accepted),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LessonRow {
    pub id: i64,
    pub agent: String,
    /// The card whose run it came from; gone when that card is deleted.
    pub card_id: Option<i64>,
    pub text: String,
    pub status: LessonStatus,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub answered_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The lesson in a model reply: its first lines, capped. `None` when the
/// reply says there is none or holds a tool call instead of a lesson.
pub fn clean_lesson(reply: &str) -> Option<String> {
    const TOOL_MARKS: [&str; 2] = ["TOOL:", "<invoke"];
    let lines: Vec<&str> = reply
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(LESSON_MAX_LINES)
        .collect();
    let text = lines.join("\n");
    let none = text.trim_end_matches('.').eq_ignore_ascii_case(LESSON_NONE);
    if text.is_empty() || none || TOOL_MARKS.iter().any(|m| text.contains(m)) {
        return None;
    }
    Some(text.chars().take(LESSON_MAX_CHARS).collect())
}

/// The block that opens a prompt with the agent's accepted lessons; empty
/// without any.
pub fn lessons_block(lessons: &[LessonRow]) -> String {
    if lessons.is_empty() {
        return String::new();
    }
    let mut block = String::from(LESSONS_HEADING);
    for lesson in lessons {
        block.push_str("- ");
        block.push_str(&lesson.text.replace('\n', " "));
        block.push('\n');
    }
    block.push('\n');
    block
}
