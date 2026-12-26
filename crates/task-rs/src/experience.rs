//! What card runs leave behind: how each run ended and the numbers per
//! agent that are read back from them. Pure data; SQL lives in the backend.

use serde::{Deserialize, Serialize};

/// Days of runs the Experience page looks at.
pub const EXPERIENCE_DAYS_DEFAULT: i32 = 30;
pub const EXPERIENCE_DAYS_MAX: i32 = 365;
/// Newest runs read to work out what to expect of the agents.
pub const OUTCOMES_MAX: i64 = 2000;
/// A rule is suggested once a person allowed it once this often.
pub const RULE_SUGGEST_MIN: i64 = 3;
/// Approvals looked at for rule suggestions.
pub const RULE_SUGGEST_DAYS: i32 = 90;
/// A model is compared only after this much evidence (see `Belief`).
pub const MODEL_SUGGEST_MIN_EVIDENCE: f32 = 5.0;
/// ... and suggested only when it is better with at least this chance.
pub const MODEL_SUGGEST_CHANCE: f32 = 0.9;
/// Autopilot waits once this many of its newest runs in a row failed by
/// the agent's own doing ...
pub const AUTOPILOT_FAILS_MAX: usize = 2;
/// ... for this long after the last of them. One run that failed because
/// the model or the sandbox was not there pauses it at once.
pub const AUTOPILOT_PAUSE_MINS: i64 = 60;
/// Cards the "next" list shows.
pub const NEXT_LIST_DEFAULT: usize = 10;
pub const NEXT_LIST_MAX: usize = 50;

/// `end_kind` of a failed run recorded before the column existed: nothing
/// says why it failed, so it counts against the agent.
pub const RUN_END_UNKNOWN: &str = "unknown";

/// How a card run ended (`run_records.end_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunEnd {
    /// The agent gave its final answer.
    Final,
    /// Stopped on a call that waits for a person.
    Approval,
    /// A person refused the call the run waited on.
    Denied,
    Cancelled,
    /// The model could not be reached (rate limit, provider down).
    Infer,
    RoundsOut,
    /// The same call with the same result over and over.
    Stuck,
    /// Only tool calls that could not be read.
    Malformed,
    /// Only empty replies.
    NoAnswer,
    /// Never got to work: no agent, no engine, no sandbox, no repository.
    #[default]
    Setup,
    /// The run's task died.
    Aborted,
}

impl RunEnd {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Final => "final",
            Self::Approval => "approval",
            Self::Denied => "denied",
            Self::Cancelled => "cancelled",
            Self::Infer => "infer",
            Self::RoundsOut => "rounds_out",
            Self::Stuck => "stuck",
            Self::Malformed => "malformed",
            Self::NoAnswer => "no_answer",
            Self::Setup => "setup",
            Self::Aborted => "aborted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|end| end.as_str() == s)
    }

    pub const ALL: [RunEnd; 11] = [
        Self::Final,
        Self::Approval,
        Self::Denied,
        Self::Cancelled,
        Self::Infer,
        Self::RoundsOut,
        Self::Stuck,
        Self::Malformed,
        Self::NoAnswer,
        Self::Setup,
        Self::Aborted,
    ];

    /// The `end_kind` values that count against the agent.
    pub fn fault_kinds() -> Vec<String> {
        let own = Self::ALL.into_iter().filter(|end| end.own_fault());
        own.map(|end| end.as_str().to_owned())
            .chain([RUN_END_UNKNOWN.to_owned()])
            .collect()
    }

    /// The model or the sandbox was not there: the next card would fail
    /// the same way, whoever runs it.
    pub const fn outage(self) -> bool {
        matches!(self, Self::Infer | Self::Setup | Self::Aborted)
    }

    /// The agent went wrong by itself: counts against it and is worth a
    /// lesson. A provider outage or a cancelled run is not.
    pub const fn own_fault(self) -> bool {
        matches!(
            self,
            Self::RoundsOut | Self::Stuck | Self::Malformed | Self::NoAnswer
        )
    }
}

/// What a finished run adds to its `run_records` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunFacts {
    pub end: RunEnd,
    /// Model turns the run took.
    pub rounds: i32,
    /// The agent's model at the time (`provider:model`).
    pub model: String,
}

/// One agent with one model over the days asked for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentStatRow {
    pub agent: String,
    pub model: String,
    pub runs: i64,
    pub ok: i64,
    /// Failed by the agent's own doing (or for a reason old rows do not say).
    pub failed: i64,
    /// Stopped to wait for an approval.
    pub parked: i64,
    pub cancelled: i64,
    /// Model unreachable, setup failed or the run died: nobody's skill.
    pub other: i64,
    pub avg_rounds: Option<f64>,
    pub avg_secs: Option<f64>,
    pub last_run: Option<chrono::DateTime<chrono::Utc>>,
}

/// One run that says something about its agent, for the belief.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcomeRow {
    pub agent: String,
    pub model: String,
    pub ok: bool,
}

/// Approval rounds of an agent's card runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalCountRow {
    pub agent: String,
    pub asked: i64,
    pub denied: i64,
}

/// A rule a person keeps allowing once for one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleUseRow {
    pub agent: String,
    pub rule: String,
    pub times: i64,
    /// The newest call it was allowed for.
    pub tool: String,
    pub subject: String,
}

/// How one run ended and when; lists are newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTailRow {
    pub end_kind: String,
    pub ended_at: chrono::DateTime<chrono::Utc>,
}

/// Until when autopilot starts no card, from its own newest runs (newest
/// first): the newest hit an outage, or the newest `AUTOPILOT_FAILS_MAX`
/// all failed by the agent's doing. Runs up to `since` (the owner saved the
/// setting then) are forgiven. `None` = no pause; the time may be past.
pub fn autopilot_resumes(
    newest_first: &[RunTailRow],
    since: Option<chrono::DateTime<chrono::Utc>>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let ends: Vec<(RunEnd, chrono::DateTime<chrono::Utc>)> = newest_first
        .iter()
        .take(AUTOPILOT_FAILS_MAX)
        .take_while(|run| since.is_none_or(|since| run.ended_at > since))
        .filter_map(|run| Some((RunEnd::parse(&run.end_kind)?, run.ended_at)))
        .collect();
    let (newest, ended_at) = *ends.first()?;
    let stuck = ends.len() == AUTOPILOT_FAILS_MAX && ends.iter().all(|(end, _)| end.own_fault());
    (newest.outage() || stuck).then(|| ended_at + chrono::Duration::minutes(AUTOPILOT_PAUSE_MINS))
}
