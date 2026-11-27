//! In-memory registry of tool calls waiting for a human answer. A chat turn
//! registers its pending call and waits; a streamed turn also pushes it to
//! the browser as an SSE `approval` event, a plain request turn is found by
//! the UI polling `GET /api/approvals`. `POST /api/approvals/{id}` answers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};

use crate::domain::{ApprovalAnswer, PendingCall};
use crate::port::outbound::Approvals;

/// How long a chat turn waits for an answer before treating it as a deny.
pub const APPROVAL_TIMEOUT_SECS: u64 = 300;
const ID_PREFIX: &str = "apr-";

struct Entry {
    call: PendingCall,
    tx: oneshot::Sender<ApprovalAnswer>,
}

#[derive(Default)]
pub struct ApprovalRegistry {
    next: AtomicU64,
    pending: Mutex<HashMap<String, Entry>>,
}

/// One pending call as listed / streamed to the UI.
#[derive(Debug, Clone, Serialize)]
pub struct ApprovalEvent {
    pub id: String,
    #[serde(flatten)]
    pub call: PendingCall,
}

static REGISTRY: OnceLock<Arc<ApprovalRegistry>> = OnceLock::new();

/// The process-wide registry shared by chat streams and the answer route.
pub fn global() -> Arc<ApprovalRegistry> {
    REGISTRY
        .get_or_init(|| Arc::new(ApprovalRegistry::default()))
        .clone()
}

impl ApprovalRegistry {
    pub fn register(&self, call: PendingCall) -> (String, oneshot::Receiver<ApprovalAnswer>) {
        let id = format!(
            "{ID_PREFIX}{}",
            self.next.fetch_add(1, Ordering::Relaxed) + 1
        );
        let (tx, rx) = oneshot::channel();
        self.lock().insert(id.clone(), Entry { call, tx });
        (id, rx)
    }

    /// The call behind `id`, if it is still waiting.
    pub fn get(&self, id: &str) -> Option<PendingCall> {
        self.lock().get(id).map(|e| e.call.clone())
    }

    /// Resolve `id`; the waiting turn wakes with `answer`.
    pub fn answer(&self, id: &str, answer: ApprovalAnswer) -> Result<PendingCall, String> {
        let entry = self
            .lock()
            .remove(id)
            .ok_or_else(|| format!("no pending approval {id} (answered or timed out)"))?;
        let _ = entry.tx.send(answer);
        Ok(entry.call)
    }

    pub fn forget(&self, id: &str) {
        self.lock().remove(id);
    }

    pub fn list(&self) -> Vec<ApprovalEvent> {
        let mut out: Vec<ApprovalEvent> = self
            .lock()
            .iter()
            .map(|(id, e)| ApprovalEvent {
                id: id.clone(),
                call: e.call.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// [`Approvals`] for chat turns: registers the call, streams it to the
/// browser when an event channel is attached, and waits for the answer
/// (timeout → [`ApprovalAnswer::TimedOut`]).
pub struct StreamApprovals {
    registry: Arc<ApprovalRegistry>,
    events: Option<mpsc::Sender<ApprovalEvent>>,
    timeout: Duration,
}

impl StreamApprovals {
    /// Streamed turn: the call is pushed to `events` (an SSE stream).
    pub fn new(registry: Arc<ApprovalRegistry>, events: mpsc::Sender<ApprovalEvent>) -> Self {
        Self {
            registry,
            events: Some(events),
            timeout: Duration::from_secs(APPROVAL_TIMEOUT_SECS),
        }
    }

    /// Plain request turn: the client polls `GET /api/approvals` instead.
    pub fn polled(registry: Arc<ApprovalRegistry>) -> Self {
        Self {
            registry,
            events: None,
            timeout: Duration::from_secs(APPROVAL_TIMEOUT_SECS),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

#[async_trait]
impl Approvals for StreamApprovals {
    async fn ask(&self, call: PendingCall) -> ApprovalAnswer {
        let (id, rx) = self.registry.register(call.clone());
        let event = ApprovalEvent {
            id: id.clone(),
            call,
        };
        if let Some(events) = &self.events
            && events.send(event).await.is_err()
        {
            // nobody is listening: there is no one to ask
            self.registry.forget(&id);
            return ApprovalAnswer::TimedOut;
        }
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(answer)) => answer,
            _ => {
                self.registry.forget(&id);
                ApprovalAnswer::TimedOut
            }
        }
    }
}

/// How the user answered, as sent by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    Always,
    Deny,
}

impl ApprovalDecision {
    pub const fn answer(&self) -> ApprovalAnswer {
        match self {
            Self::AllowOnce => ApprovalAnswer::AllowOnce,
            Self::Always => ApprovalAnswer::Always,
            Self::Deny => ApprovalAnswer::Deny,
        }
    }
}

/// "Always allow": validate `rule_text` against the call it approves and
/// add it to the agent's allow rules (no duplicates). The rule must really
/// cover the call — the UI cannot use an approval to widen a policy beyond
/// what was asked.
pub async fn save_allow_rule(
    agents: &crate::domain::AgentConfigService,
    call: &PendingCall,
    rule_text: &str,
) -> Result<(), String> {
    let agent = call
        .agent
        .as_deref()
        .ok_or("this chat has no agent to save a rule on — use allow once")?;
    let rule = task_rs::Rule::parse(rule_text)?;
    let tool = task_rs::PermTool::parse(&call.tool).ok_or("unknown tool")?;
    if !rule.allows(tool, &call.subject) {
        return Err(format!(
            "rule {} does not cover {} {}",
            rule.text(),
            call.tool,
            call.subject
        ));
    }
    let row = agents
        .by_name(agent)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("agent {agent} not found"))?;
    let mut policy = row.permissions();
    if !policy.allow.contains(&rule) {
        policy.allow.push(rule);
    }
    agents
        .update(
            row.id,
            crate::domain::AgentConfigDraft {
                name: row.name,
                model: row.model,
                persona: row.persona,
                prompt: row.prompt,
                output: row.output,
                allowed_tools: row.allowed_tools,
                receive_images: row.receive_images,
                thinking: row.thinking,
                ctx_limit: row.ctx_limit,
                ctx_policy: row.ctx_policy,
                permissions: policy.to_json(),
            },
        )
        .await
        .map_err(|e| e.to_string())
}
