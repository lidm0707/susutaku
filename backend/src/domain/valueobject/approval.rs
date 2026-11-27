//! A tool call waiting for a human yes/no (Claude Code-style "ask").

use serde::{Deserialize, Serialize};

/// What the user is asked to approve: the tool, the exact input, why it
/// needs approval, and the rule "Always allow" would save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCall {
    /// Policy tool name (`Shell`, `Fetch`, `Coding`, …).
    pub tool: String,
    /// The exact command / URL / path / op the call would act on.
    pub subject: String,
    /// The rule or mode that asked (`mode:default`, `Shell(git *)`).
    pub reason: String,
    /// The same, in plain words for the person answering.
    #[serde(default)]
    pub why: String,
    /// Rule text "Always allow" saves; `None` = only "Allow once" is safe.
    pub suggested_rule: Option<String>,
    /// Agent whose policy asked; the rule is saved on it.
    pub agent: Option<String>,
}

/// The human's answer to a [`PendingCall`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalAnswer {
    AllowOnce,
    /// Allowed, and a rule was saved so the next such call runs unasked.
    Always,
    Deny,
    /// Nobody answered in time — treated as a deny.
    TimedOut,
}

impl ApprovalAnswer {
    pub const fn allows(&self) -> bool {
        matches!(self, Self::AllowOnce | Self::Always)
    }
}
