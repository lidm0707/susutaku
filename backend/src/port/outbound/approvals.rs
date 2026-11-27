//! Port: ask a human to approve a tool call the agent's policy marked "ask".

use async_trait::async_trait;

use crate::domain::{ApprovalAnswer, PendingCall};

#[async_trait]
pub trait Approvals: Send + Sync + 'static {
    /// Show `call` to the user and wait for their answer (or a timeout).
    async fn ask(&self, call: PendingCall) -> ApprovalAnswer;
}
