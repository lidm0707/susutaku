//! Approval requests: every tool call that asked a human, from chat, a card
//! run or a routine run — waiting ones and the history of answered ones.
//! Pure data; SQL lives in the backend.

use serde::{Deserialize, Serialize};

/// Default and largest page of `GET /api/approvals/requests`.
pub const APPROVAL_LIST_DEFAULT: i64 = 50;
pub const APPROVAL_LIST_MAX: i64 = 200;
/// A waiting routine request older than this is closed as timed out.
pub const APPROVAL_TTL_HOURS: i32 = 24;

/// What asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalSource {
    Chat,
    Card,
    Routine,
}

impl ApprovalSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Card => "card",
            Self::Routine => "routine",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "chat" => Some(Self::Chat),
            "card" => Some(Self::Card),
            "routine" => Some(Self::Routine),
            _ => None,
        }
    }
}

/// Where the request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Allowed,
    Denied,
    TimedOut,
}

impl ApprovalStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "allowed" => Some(Self::Allowed),
            "denied" => Some(Self::Denied),
            "timed_out" => Some(Self::TimedOut),
            _ => None,
        }
    }
}

/// A request to store. `card_id` is set for card runs, `routine_id` for
/// routine runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalNew {
    pub source: ApprovalSource,
    pub card_id: Option<i64>,
    pub routine_id: Option<i64>,
    pub agent: Option<String>,
    pub tool: String,
    pub subject: String,
    pub why: String,
    pub reason: String,
    pub suggested_rule: Option<String>,
}

impl ApprovalNew {
    /// The request of one card run waiting on `call`.
    pub fn card(card_id: i64, agent: Option<&str>, call: &ApprovalCall<'_>) -> Self {
        Self {
            source: ApprovalSource::Card,
            card_id: Some(card_id),
            routine_id: None,
            agent: agent.map(str::to_owned),
            tool: call.tool.to_owned(),
            subject: call.subject.to_owned(),
            why: call.why.to_owned(),
            reason: call.reason.to_owned(),
            suggested_rule: call.suggested_rule.map(str::to_owned),
        }
    }

    /// The request of one routine run waiting on `call`.
    pub fn routine(routine_id: i64, agent: Option<&str>, call: &ApprovalCall<'_>) -> Self {
        Self {
            source: ApprovalSource::Routine,
            card_id: None,
            routine_id: Some(routine_id),
            agent: agent.map(str::to_owned),
            tool: call.tool.to_owned(),
            subject: call.subject.to_owned(),
            why: call.why.to_owned(),
            reason: call.reason.to_owned(),
            suggested_rule: call.suggested_rule.map(str::to_owned),
        }
    }
}

/// The call a request is about, borrowed.
#[derive(Debug, Clone, Copy)]
pub struct ApprovalCall<'a> {
    pub tool: &'a str,
    pub subject: &'a str,
    pub why: &'a str,
    pub reason: &'a str,
    pub suggested_rule: Option<&'a str>,
}

/// A stored request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRow {
    pub id: i64,
    pub source: ApprovalSource,
    pub card_id: Option<i64>,
    pub routine_id: Option<i64>,
    pub agent: Option<String>,
    pub tool: String,
    pub subject: String,
    pub why: String,
    pub reason: String,
    pub suggested_rule: Option<String>,
    pub status: ApprovalStatus,
    /// Routine only: the prompt the run continues from once allowed.
    pub resume: Option<String>,
    pub created_at: String,
    pub answered_at: Option<String>,
}
