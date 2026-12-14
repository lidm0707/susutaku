//! Finish notifications: one row per finished card run or routine run,
//! shown in the inbox until read. Pure data; SQL lives in the backend.

use serde::{Deserialize, Serialize};

/// Longest summary kept on a notification.
pub const NOTIFICATION_SUMMARY_MAX_CHARS: usize = 280;
/// Default and largest page of `GET /api/notifications`.
pub const NOTIFICATION_LIST_DEFAULT: i64 = 50;
pub const NOTIFICATION_LIST_MAX: i64 = 200;

/// What finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    CardRun,
    RoutineRun,
    /// An agent asks to sign with its wallet (Wallet page).
    WalletRequest,
}

impl NotificationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CardRun => "card_run",
            Self::RoutineRun => "routine_run",
            Self::WalletRequest => "wallet_request",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "card_run" => Some(Self::CardRun),
            "routine_run" => Some(Self::RoutineRun),
            "wallet_request" => Some(Self::WalletRequest),
            _ => None,
        }
    }
}

/// How it finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationStatus {
    Ok,
    Failed,
}

impl NotificationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ok" => Some(Self::Ok),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn from_ok(ok: bool) -> Self {
        if ok { Self::Ok } else { Self::Failed }
    }
}

/// A notification to store. `card_id` is set for card runs, `routine_id`
/// for routine runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationNew {
    pub kind: NotificationKind,
    pub card_id: Option<i64>,
    pub routine_id: Option<i64>,
    pub title: String,
    pub status: NotificationStatus,
    pub summary: String,
}

impl NotificationNew {
    pub fn card_run(card_id: i64, title: &str, ok: bool, summary: &str) -> Self {
        Self {
            kind: NotificationKind::CardRun,
            card_id: Some(card_id),
            routine_id: None,
            title: title.to_owned(),
            status: NotificationStatus::from_ok(ok),
            summary: clip_summary(summary),
        }
    }

    pub fn routine_run(routine_id: i64, name: &str, ok: bool, summary: &str) -> Self {
        Self {
            kind: NotificationKind::RoutineRun,
            card_id: None,
            routine_id: Some(routine_id),
            title: name.to_owned(),
            status: NotificationStatus::from_ok(ok),
            summary: clip_summary(summary),
        }
    }

    /// An agent's wallet request waits for the owner (status `ok` = it was
    /// filed; the answer lives on the Wallet page).
    pub fn wallet_request(card_id: Option<i64>, agent: &str, summary: &str) -> Self {
        Self {
            kind: NotificationKind::WalletRequest,
            card_id,
            routine_id: None,
            title: format!("{agent} asks to sign"),
            status: NotificationStatus::Ok,
            summary: clip_summary(summary),
        }
    }
}

/// Clip a summary to `NOTIFICATION_SUMMARY_MAX_CHARS` characters.
pub fn clip_summary(s: &str) -> String {
    s.trim()
        .chars()
        .take(NOTIFICATION_SUMMARY_MAX_CHARS)
        .collect()
}

/// A stored notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationRow {
    pub id: i64,
    pub kind: NotificationKind,
    pub card_id: Option<i64>,
    pub routine_id: Option<i64>,
    pub title: String,
    pub status: NotificationStatus,
    pub summary: String,
    pub read: bool,
    pub created_at: String,
}
