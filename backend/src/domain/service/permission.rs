//! The single permission gate every agent tool call passes before it runs —
//! chat turns and card runs alike. Built-in hard denies come first (no rule
//! can override them), then the agent's Claude Code-style policy
//! (`task_rs::Permissions`: deny wins, then ask, then allow, then the mode).

use core_agent::toolcall::net_guard;
use task_rs::permission::{OP_ROUTINE_DELETE, REASON_SKIPPED, explain, suggest_rule, url_host};
use task_rs::{Decision, PermRequest, PermTool, Permissions, Verdict};

use crate::domain::valueobject::MemScope;
use crate::domain::{ApprovalAnswer, PendingCall, ToolCall, ToolKind, ToolSet};

const HTTP_SCHEME: &str = "http://";
const HTTPS_SCHEME: &str = "https://";
const PARENT_DIR: &str = "..";
const PATH_SEP: char = '/';

pub const REASON_SSRF: &str = "hard:internal-address";
pub const REASON_SCHEME: &str = "hard:non-http-url";
pub const REASON_PATH_ESCAPE: &str = "hard:path-escape";

/// Board op names used as the rule subject, e.g. `Card(CARD_RUN)`.
const OP_BOARD_LIST: &str = "BOARD_LIST";
const OP_CARD_FIND: &str = "CARD_FIND";
const OP_CARD_CREATE: &str = "CARD_CREATE";
const OP_CARD_AGENT: &str = "CARD_AGENT";
const OP_CARD_IMAGE: &str = "CARD_IMAGE";
const OP_CARD_RUN: &str = "CARD_RUN";
const OP_ROUTINE_CREATE: &str = "ROUTINE_CREATE";
const OP_ROUTINE_CRON: &str = "ROUTINE_CRON";
const OP_ROUTINE_AGENT: &str = "ROUTINE_AGENT";
const OP_ROUTINE_SHOW: &str = "ROUTINE_SHOW";
const OP_ROUTINE_RUN: &str = "ROUTINE_RUN";
const OP_ROUTINE_EDIT: &str = "ROUTINE_EDIT";

/// Fed back to the model when a call is not run.
pub const NOTE_DENIED: &str = "tool denied by the agent's permission rules";
pub const NOTE_SKIPPED: &str = "this call was SKIPPED: you work without a person who could approve it. Do not retry or work around it; finish everything else and name what was skipped in your summary";
pub const NOTE_NEEDS_APPROVAL: &str = "tool needs approval and was NOT run — no one approved it. Tell the user which call needs permission (they can add an allow rule for this agent), or continue without it";
pub const NOTE_USER_DENIED: &str = "the user denied this tool call — do not retry it; continue without it or explain what you needed";
pub const NOTE_APPROVAL_TIMEOUT: &str =
    "nobody approved this tool call in time, so it was NOT run — continue without it";
pub const REASON_USER_DENIED: &str = "user:denied";
pub const REASON_TIMED_OUT: &str = "user:timeout";
pub const REASON_USER_ALLOWED: &str = "user:allowed";

pub struct PermissionGate;

impl PermissionGate {
    /// Judge one call. `unattended` = no human is watching (card runs), so
    /// bypass mode never applies.
    pub fn check(policy: &Permissions, call: &ToolCall, unattended: bool) -> Verdict {
        let (tool, subject) = Self::request(call);
        Self::check_raw(policy, tool, &subject, unattended)
    }

    /// Same as [`check`](Self::check) for a bare tool + subject — the policy
    /// editor's "test a command" box uses it.
    pub fn check_raw(
        policy: &Permissions,
        tool: PermTool,
        subject: &str,
        unattended: bool,
    ) -> Verdict {
        if let Some(reason) = Self::hard_deny(tool, subject) {
            return Verdict {
                decision: Decision::Deny,
                reason: reason.to_owned(),
            };
        }
        policy.decide(&PermRequest {
            tool,
            subject,
            unattended,
        })
    }

    /// The verdict in plain words.
    pub fn why(verdict: &Verdict, tool: PermTool) -> String {
        explain(verdict.decision, &verdict.reason, tool)
    }

    /// Shorthand: may this call run without asking?
    pub fn allows(policy: &Permissions, call: &ToolCall, unattended: bool) -> bool {
        Self::check(policy, call, unattended).decision == Decision::Allow
    }

    /// The model-facing note for a call that was not run.
    pub fn note(verdict: &Verdict) -> String {
        let base = match (verdict.decision, verdict.reason.as_str()) {
            (_, REASON_USER_DENIED) => NOTE_USER_DENIED,
            (_, REASON_TIMED_OUT) => NOTE_APPROVAL_TIMEOUT,
            (_, REASON_SKIPPED) => NOTE_SKIPPED,
            (Decision::Ask, _) => NOTE_NEEDS_APPROVAL,
            (Decision::Deny | Decision::Allow, _) => NOTE_DENIED,
        };
        format!("{base} ({})", verdict.reason)
    }

    /// The approval request for a call the policy asked about.
    pub fn pending(call: &ToolCall, verdict: &Verdict, agent: Option<&str>) -> PendingCall {
        let (tool, subject) = Self::request(call);
        PendingCall {
            tool: tool.as_str().to_owned(),
            suggested_rule: suggest_rule(tool, &subject).map(|r| r.text()),
            why: explain(verdict.decision, &verdict.reason, tool),
            subject,
            reason: verdict.reason.clone(),
            agent: agent
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map(str::to_owned),
        }
    }

    /// The verdict after a human answered an "ask".
    pub fn answered(answer: ApprovalAnswer) -> Verdict {
        let (decision, reason) = match answer {
            ApprovalAnswer::AllowOnce | ApprovalAnswer::Always => {
                (Decision::Allow, REASON_USER_ALLOWED)
            }
            ApprovalAnswer::Deny => (Decision::Deny, REASON_USER_DENIED),
            ApprovalAnswer::TimedOut => (Decision::Deny, REASON_TIMED_OUT),
        };
        Verdict {
            decision,
            reason: reason.to_owned(),
        }
    }

    /// Tools offered to the model: the agent's tool list minus whatever its
    /// policy removes outright (bare deny rule, plan mode).
    pub fn offered(tools: &ToolSet, policy: &Permissions) -> ToolSet {
        let mut out = ToolSet::default();
        for kind in ToolKind::ALL {
            if tools.allows(kind) && policy.offers(Self::perm_tool(kind)) {
                out.grant(kind);
            }
        }
        out
    }

    pub const fn tool_kind(tool: PermTool) -> ToolKind {
        match tool {
            PermTool::Search => ToolKind::Search,
            PermTool::Fetch => ToolKind::Fetch,
            PermTool::Shell => ToolKind::Shell,
            PermTool::Board => ToolKind::Board,
            PermTool::Card => ToolKind::Card,
            PermTool::Routine => ToolKind::Routine,
            PermTool::Coding => ToolKind::Coding,
            PermTool::Agent => ToolKind::Agent,
            PermTool::Mcp => ToolKind::Mcp,
            PermTool::Memory | PermTool::MemoryShare => ToolKind::Memory,
            // never a model tool call: it gates the sandbox, which runs shell
            PermTool::Network => ToolKind::Shell,
        }
    }

    pub const fn perm_tool(kind: ToolKind) -> PermTool {
        match kind {
            ToolKind::Search => PermTool::Search,
            ToolKind::Fetch => PermTool::Fetch,
            ToolKind::Shell => PermTool::Shell,
            ToolKind::Board => PermTool::Board,
            ToolKind::Card => PermTool::Card,
            ToolKind::Routine => PermTool::Routine,
            ToolKind::Coding => PermTool::Coding,
            ToolKind::Agent => PermTool::Agent,
            ToolKind::Mcp => PermTool::Mcp,
            ToolKind::Memory => PermTool::Memory,
        }
    }

    /// Rule tool for a memory scope: own notes stay in the work tree,
    /// shared notes outlive it.
    pub const fn memory_tool(scope: MemScope) -> PermTool {
        match scope {
            MemScope::Own => PermTool::Memory,
            MemScope::Share => PermTool::MemoryShare,
        }
    }

    /// Tool + the text its rule patterns match against.
    pub fn request(call: &ToolCall) -> (PermTool, String) {
        match call {
            ToolCall::Search(q) => (PermTool::Search, q.clone()),
            ToolCall::Fetch(url) => (PermTool::Fetch, url.clone()),
            ToolCall::Shell(cmd) => (PermTool::Shell, cmd.clone()),
            ToolCall::Coding { path, .. } => (PermTool::Coding, path.clone()),
            ToolCall::AgentRun { agent, .. } => (PermTool::Agent, agent.clone()),
            ToolCall::Mcp { server, tool, .. } => (PermTool::Mcp, format!("{server}:{tool}")),
            ToolCall::Memory { scope, name, .. } => {
                (Self::memory_tool(*scope), name.as_str().to_owned())
            }
            ToolCall::BoardList => (PermTool::Board, OP_BOARD_LIST.to_owned()),
            ToolCall::CardFind { .. } => (PermTool::Board, OP_CARD_FIND.to_owned()),
            ToolCall::CardCreate { .. } => (PermTool::Card, OP_CARD_CREATE.to_owned()),
            ToolCall::CardAgent { .. } => (PermTool::Card, OP_CARD_AGENT.to_owned()),
            ToolCall::CardImage { .. } => (PermTool::Card, OP_CARD_IMAGE.to_owned()),
            ToolCall::CardRun { .. } => (PermTool::Card, OP_CARD_RUN.to_owned()),
            ToolCall::RoutineCreate { .. } => (PermTool::Routine, OP_ROUTINE_CREATE.to_owned()),
            ToolCall::RoutineCron { .. } => (PermTool::Routine, OP_ROUTINE_CRON.to_owned()),
            ToolCall::RoutineAgent { .. } => (PermTool::Routine, OP_ROUTINE_AGENT.to_owned()),
            ToolCall::RoutineDelete { .. } => (PermTool::Routine, OP_ROUTINE_DELETE.to_owned()),
            ToolCall::RoutineShow { .. } => (PermTool::Board, OP_ROUTINE_SHOW.to_owned()),
            ToolCall::RoutineRun { .. } => (PermTool::Routine, OP_ROUTINE_RUN.to_owned()),
            ToolCall::RoutineEdit { .. } => (PermTool::Routine, OP_ROUTINE_EDIT.to_owned()),
        }
    }

    /// Denies no rule or mode can lift.
    fn hard_deny(tool: PermTool, subject: &str) -> Option<&'static str> {
        match tool {
            PermTool::Fetch => {
                let url = subject.trim();
                if !url.starts_with(HTTP_SCHEME) && !url.starts_with(HTTPS_SCHEME) {
                    return Some(REASON_SCHEME);
                }
                url_host(url)
                    .is_none_or(|h| net_guard::host_blocked(&h))
                    .then_some(REASON_SSRF)
            }
            PermTool::Coding => {
                let path = subject.trim();
                let escapes =
                    path.starts_with(PATH_SEP) || path.split(PATH_SEP).any(|seg| seg == PARENT_DIR);
                escapes.then_some(REASON_PATH_ESCAPE)
            }
            _ => None,
        }
    }
}
