//! Compound service: the chat use case. Depends on ports (traits) and the
//! domain, never on concrete infrastructure.

use std::sync::Arc;

use crate::app::routine_run::{CALLED_HEAD, FINAL_NOW, call_line};
use crate::app::work_loop::NOTE_ONE_CALL;
use crate::domain::valueobject::{MemName, MemScope};
use crate::domain::{
    ArtifactKind, BareBoard, BoardOp, BoardRequest, ChatCmd, ChatOutcome, GenReply, GenStats,
    INTERRUPTED_NOTE, PermissionGate, Prompt, ResourceService, SearchMode, SearchResult,
    SkillService, TOOL_DENIED, TOOL_RESULT_HEADER, TOOL_ROUNDS_MAX, TOOL_SUMMARY_MAX, ToolCall,
    ToolEvent, ToolKind, ToolSet, ToolUse,
};
use crate::port::inbound::ChatHandling;
use crate::port::outbound::ModelEngines;
use crate::port::outbound::{
    AgentConfigRepo, AgentRun, Approvals, ArtifactRepo, BoardOps, Fetcher, Inference, MemNoteStore,
    ModelSwitch, Runner, Searcher, ThreadEnvs,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use task_rs::resource::UpsertResource;
use task_rs::{Decision, Permissions, ThinkLevel};

const PROJECT_SKILLS_HEADER: &str =
    "PROJECT SKILLS (how to work in this project; follow when relevant):\n";
const THINK_HINT_LOW: &str = "THINKING: think briefly before answering; keep reasoning short.\n";
const THINK_HINT_MEDIUM: &str =
    "THINKING: reason through the problem step by step before answering.\n";
const THINK_HINT_HIGH: &str =
    "THINKING: reason deeply — consider alternatives and edge cases, then answer.\n";

/// Context hint expressing the agent's custom thinking depth; off = none.
fn think_hint(level: ThinkLevel) -> Option<&'static str> {
    match level {
        ThinkLevel::Off => None,
        ThinkLevel::Low => Some(THINK_HINT_LOW),
        ThinkLevel::Medium => Some(THINK_HINT_MEDIUM),
        ThinkLevel::High => Some(THINK_HINT_HIGH),
    }
}
const TOOL_ERROR: &str = "tool failed: ";
const TOOL_FALLBACK_NOTE: &str = "(the model could not finish this run; try again)";
const TOOL_MALFORMED: &str = "malformed tool line: nothing was run. The format is exactly `TOOL: KIND arg` — e.g. `TOOL: CARD_CREATE <numeric project_id> <short title> | <description>`. Ids are numbers: call BOARD_LIST (or CARD_FIND) first when you don't know them, then repeat the tool line.";

/// Fed back when the model repeats a call that already succeeded in this
/// turn (the board call it just made, a URL it fetched, the shell command
/// it just ran): the call is
/// not run a second time (no double edit, run or Discord post).
pub const TOOL_REPEATED: &str = "that exact call already ran in this turn and succeeded (its result is above); it was NOT run again. Do the NEXT step of the user's request with a different tool line, or answer.";
/// Closes every prompt once a tool was called: the request stands above the
/// results, so say what is left to do.
const CHAT_NEXT_STEP: &str = "\n\nThe results above are real; a call that succeeded is done, do not send it again. If a step of the user's request has no result yet, do it now with one tool call. Otherwise answer from the results above; never write a tool result yourself.";
/// Fed back when a board command without its `TOOL:` marker cannot be run.
const NOTE_BARE_BOARD: &str = "nothing was run: a board command only runs as one line that starts with `TOOL: `, e.g. `TOOL: CARD_CREATE <numeric project_id> <short title> | <description>`. To run it, send exactly that line and nothing after it. If you were only explaining the command, answer again without it.";
/// Added to `FINAL_NOW` for the answer forced by the tool limit.
const FINAL_HONEST: &str =
    " Say plainly which steps were not done; never make up the result of a call that did not run.";
/// Fed back when a reply holds a results block the model wrote itself.
const NOTE_MADE_UP: &str = "your reply had a `Tool results:` block, but only the server writes those: nothing in that reply was run. Send the real tool call now, or answer without results you did not get.";
/// Times a turn is sent back for that or for `NOTE_BARE_BOARD`; after it the answer is only marked.
const MADE_UP_MAX: usize = 1;
/// Closes an answer that may claim more than was run.
const REALLY_RAN: &str = "\n\n_Really run in this turn: ";
const NOT_RUN: &str = " · Not run (tool limit reached): ";
const RAN_NOTHING: &str = "nothing";
const RAN_BADLY: &str = " (did not succeed)";
/// Of each call named in that line.
const RAN_CHARS: usize = 80;

/// The model wrote the server's own results header, so it is playing the
/// tool's part.
fn makes_up_results(reply: &str) -> bool {
    ToolCall::visible(reply)
        .lines()
        .any(|l| l.trim_matches(['*', '#', ' ']) == TOOL_RESULT_HEADER.trim())
}

/// Keep the newest content per file or note only: going back to an older one
/// is a real change.
fn note_written(written: &mut Vec<ToolCall>, done: ToolCall) {
    let target = PermissionGate::request(&done);
    written.retain(|w| PermissionGate::request(w) != target);
    written.push(done);
}

/// A call as the model reads it back, with what tells it apart from another.
fn called(call: &ToolCall) -> String {
    match call {
        ToolCall::AgentRun { cmd, .. } => format!("{}: {cmd}", call_line(call)),
        ToolCall::Mcp { args, .. } => format!("{} {args}", call_line(call)),
        _ => call_line(call),
    }
}

/// The line under an answer that may claim more than was run.
fn really_ran(trace: &[ToolUse], pending: Option<&ToolCall>) -> String {
    let named = |line: &str| -> String {
        let line = line.lines().next().unwrap_or_default().replace('`', "'");
        format!("`{}`", line.chars().take(RAN_CHARS).collect::<String>())
    };
    let mut ran: Vec<(String, usize)> = Vec::new();
    for u in trace {
        let call = named(&format!("{:?} {}", u.kind, u.input));
        let line = format!("{call}{}", if u.ok { "" } else { RAN_BADLY });
        match ran.iter_mut().find(|(l, _)| *l == line) {
            Some((_, times)) => *times += 1,
            None => ran.push((line, 1)),
        }
    }
    let ran: Vec<String> = ran
        .into_iter()
        .map(|(line, times)| if times > 1 { format!("{line} ×{times}") } else { line })
        .collect();
    let ran = match ran.is_empty() {
        true => RAN_NOTHING.to_owned(),
        false => ran.join(", "),
    };
    let missed = pending.map(|c| format!("{NOT_RUN}{}", named(&called(c))));
    format!("{REALLY_RAN}{ran}{}_", missed.unwrap_or_default())
}

/// Repeated calls that cost no tool round; later repeats eat the budget so
/// a model stuck on one line still ends the turn.
pub const REPEAT_FREE_MAX: usize = 3;

pub const AUTO_TITLE_MAX_CHARS: usize = 60;
pub const AUTO_DESC_MAX_CHARS: usize = 2000;
pub const CLASSIFY_MAX_TOKENS: usize = 8;
pub const CLASSIFY_YES: &str = "YES";
pub const CLASSIFY_PROMPT: &str = "You are a strict YES/NO classifier. USER MESSAGE:\n";
pub const CLASSIFY_QUESTION: &str = "\n\nDoes the user ask to do, build, change, fix, or create work (an action for the agent), or only ask a question / discuss? Answer with exactly one word: YES (action) or NO (question).";
/// First-line openings of a pasted system/persona prompt (lowercased). A
/// message like that is a prompt, not a task, so it never becomes an auto card.
const SYSTEM_PROMPT_MARKERS: [&str; 6] =
    ["# system", "## system", "system:", "<system", "[system", "you are a helpful"];
const CARD_ID_PREFIX: &str = "card ";
const AUTO_TITLE_FALLBACK: &str = "task";
const AUTO_REPLY_OPEN: &str = "opened ";
const AUTO_RUN_NOTE: &str = "run: ";
const BOARD_ERROR_PREFIX: &str = "error:";
/// At most this many files are picked up from one shell output.
const ARTIFACT_SCAN_MAX: usize = 8;
/// Images larger than this are linked by path, not inlined as a data URL.
const RESOURCE_IMAGE_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Text resources are truncated to this many characters.
const RESOURCE_TEXT_MAX_CHARS: usize = 64 * 1024;

/// Base64 data-URL mime for an image extension.
fn image_mime(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

fn use_base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Prefix of the work tree a chat turn without a thread id gets.
pub const ONE_TURN_PREFIX: &str = "turn-";
/// Fed back when a file tool runs but no isolated work tree exists.
pub const NOTE_NO_WORK_TREE: &str =
    "no isolated work tree could be created for this chat, so file tools are off this turn: ";
/// Fed back when MEMORY runs but no note store is wired.
/// Chat prompt line when the agent's `Network` rule opens the sandbox.
pub const CHAT_NETWORK_ON: &str = "NETWORK: SHELL commands in this chat's sandbox have internet access (allowed by the agent's `Network` rule).\n";
/// Chat prompt line when the sandbox is offline: says why and how it is
/// turned on, so the model never calls the limit permanent.
pub const CHAT_NETWORK_OFF: &str = "NETWORK: SHELL commands in this chat's sandbox have NO internet access, because this chat's agent has no `Network` allow rule. This is a per-agent setting, not a fixed limit: an owner can add `Network` to the agent's allow rules (Agent settings, permissions); sandbox card runs follow the same rule and a script routine has its own `network` switch. Until then get web data with SEARCH / FETCH, which run outside the sandbox.\n";
pub const NOTE_NO_MEM_STORE: &str = "memory notes are not enabled on this server";

/// Where one chat turn's file tools (shell, coding, own memory) run. Every
/// turn gets its own work tree; the shared global sandbox is used only when
/// no thread environments are wired at all (tests, minimal setups).
enum TurnEnv {
    /// The thread's own work tree, kept between turns (idle sweep removes it).
    Thread(Arc<dyn Runner>),
    /// A work tree for this turn only; released when the turn ends.
    OneTurn {
        key: String,
        runner: Arc<dyn Runner>,
    },
    /// No thread environments are wired.
    Shared(Arc<dyn Runner>),
    /// Environments are wired but this one could not be created: file
    /// tools fail instead of silently falling back to a shared folder.
    Unavailable(String),
}

impl TurnEnv {
    fn runner(&self) -> Arc<dyn Runner> {
        match self {
            Self::Thread(r) | Self::OneTurn { runner: r, .. } | Self::Shared(r) => Arc::clone(r),
            Self::Unavailable(why) => Arc::new(NoWorkTree(why.clone())),
        }
    }

    /// Host path of the work tree (own memory lives in its `.mem`).
    fn work_tree(&self) -> Option<PathBuf> {
        match self {
            Self::Thread(r) | Self::OneTurn { runner: r, .. } | Self::Shared(r) => {
                Some(r.workspace_root())
            }
            Self::Unavailable(_) => None,
        }
    }

    /// Key of this turn's chat for per-chat agent sandboxes (`AGENT_RUN`):
    /// the thread id, else a one-turn key (the work tree's when there is one).
    fn chat_key(&self, thread_id: Option<&str>) -> String {
        match (thread_id.map(str::trim).filter(|t| !t.is_empty()), self) {
            (Some(thread), _) => thread.to_owned(),
            (None, Self::OneTurn { key, .. }) => key.clone(),
            (None, _) => one_turn_key(),
        }
    }

    /// Ends the turn: a one-turn work tree (and its own memory) is deleted.
    fn release(&self, envs: Option<&Arc<dyn ThreadEnvs>>) {
        if let (Self::OneTurn { key, .. }, Some(envs)) = (self, envs) {
            envs.release(key);
        }
    }
}

/// Runner for a turn whose work tree could not be created: every file
/// tool fails with the reason.
struct NoWorkTree(String);

impl Runner for NoWorkTree {
    fn run(&self, _cmd: &str) -> Result<String, String> {
        Err(format!("{NOTE_NO_WORK_TREE}{}", self.0))
    }

    fn write_file(&self, _path: &str, _content: &str) -> Result<(), String> {
        Err(format!("{NOTE_NO_WORK_TREE}{}", self.0))
    }

    fn workspace_root(&self) -> PathBuf {
        PathBuf::new()
    }
}

/// Unique key for a one-turn work tree.
fn one_turn_key() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{ONE_TURN_PREFIX}{nanos}-{}",
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

pub struct ChatUseCase {
    searcher: Arc<dyn Searcher>,
    fetcher: Arc<dyn Fetcher>,
    runner: Arc<dyn Runner>,
    engine: Arc<dyn Inference>,
    models: Arc<dyn ModelSwitch>,
    board: Arc<dyn BoardOps>,
    agents: Arc<dyn AgentConfigRepo>,
    /// Card-resource store; when present (with a card id on the turn),
    /// artifacts produced by tools are attached to the target card.
    resources: Option<Arc<ResourceService>>,
    /// Artifact store: image/HTML tool outputs are kept here (with or
    /// without a card) so the UI can show them inline and on the Artifacts page.
    artifacts: Option<Arc<dyn ArtifactRepo>>,
    /// Runs commands inside a named agent's own sandbox; `None` disables
    /// the AGENT_RUN tool.
    agent_run: Option<Arc<dyn AgentRun>>,
    /// Per-thread sandbox environments; `None` keeps every thread on the
    /// shared work tree.
    thread_envs: Option<Arc<dyn ThreadEnvs>>,
    /// Per-agent skill sheets embedded into the prompt; `None` embeds none.
    skills: Option<Arc<SkillService>>,
    /// Live tool-progress sink for streamed turns; `None` emits nothing.
    tools_tx: Option<tokio::sync::broadcast::Sender<ToolEvent>>,
    /// Asks a human about calls the policy marks "ask"; `None` (no live
    /// client to ask) means such calls are not run.
    approvals: Option<Arc<dyn Approvals>>,
    /// Routes a mentioned agent's configured cloud model to its engine;
    /// `None` (or an unknown model) keeps every turn on the shared engine.
    engines: Option<Arc<dyn ModelEngines>>,
    /// Markdown memory notes (MEMORY tool + prompt); `None` disables both.
    mem_notes: Option<Arc<dyn MemNoteStore>>,
    /// Nobody is typing: see [`Self::unattended`].
    unattended: bool,
}

impl ChatUseCase {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        searcher: Arc<dyn Searcher>,
        fetcher: Arc<dyn Fetcher>,
        runner: Arc<dyn Runner>,
        engine: Arc<dyn Inference>,
        models: Arc<dyn ModelSwitch>,
        board: Arc<dyn BoardOps>,
        agents: Arc<dyn AgentConfigRepo>,
    ) -> Self {
        Self {
            searcher,
            fetcher,
            runner,
            engine,
            models,
            board,
            agents,
            resources: None,
            artifacts: None,
            agent_run: None,
            thread_envs: None,
            skills: None,
            tools_tx: None,
            approvals: None,
            engines: None,
            mem_notes: None,
            unattended: false,
        }
    }

    /// Turns nobody is typing in (the dot's own): the gate treats every call
    /// as unattended.
    pub fn unattended(mut self) -> Self {
        self.unattended = true;
        self
    }

    /// Enable per-agent model routing (Z.ai cloud engines).
    pub fn with_engines(mut self, engines: Arc<dyn ModelEngines>) -> Self {
        self.engines = Some(engines);
        self
    }

    /// The engine serving a mentioned agent: its configured model when the
    /// router knows it, else the shared engine. Card-comment mentions must
    /// reach the same cloud model the card run would use — without this they
    /// land on the shared engine (the e2e mock in the deploy stack) and the
    /// agent answers in canned mock lines.
    async fn agent_engine(&self, agent: Option<&str>, model: Option<&str>) -> Arc<dyn Inference> {
        if let (Some(engines), Some(m)) = (self.engines.as_ref(), model.map(str::trim))
            && !m.is_empty()
            && let Some(engine) = engines.engine_for(m)
        {
            return engine;
        }
        let routed = match (self.engines.as_ref(), agent) {
            (Some(engines), Some(name)) => {
                let cfg = self.agents.by_name(name.trim()).await.ok().flatten();
                match cfg {
                    Some(cfg) if !cfg.model.trim().is_empty() => {
                        engines.engine_for(cfg.model.trim())
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        routed.unwrap_or_else(|| self.engine.clone())
    }

    /// Stream one event per completed tool call to the UI while the loop runs.
    /// Lets "ask" verdicts wait for a human answer instead of refusing.
    pub fn with_approvals(mut self, approvals: Arc<dyn Approvals>) -> Self {
        self.approvals = Some(approvals);
        self
    }

    pub fn with_tool_events(mut self, tx: tokio::sync::broadcast::Sender<ToolEvent>) -> Self {
        self.tools_tx = Some(tx);
        self
    }

    /// Enable artifact persistence: tool-produced files land as resources on
    /// the card named by the turn's `card_id`.
    pub fn with_resources(mut self, resources: Arc<ResourceService>) -> Self {
        self.resources = Some(resources);
        self
    }

    /// Keep image/HTML tool outputs as artifacts (see `app::artifact`).
    pub fn with_artifacts(mut self, artifacts: Arc<dyn ArtifactRepo>) -> Self {
        self.artifacts = Some(artifacts);
        self
    }

    /// Lets AGENT_RUN drive a named agent's own sandbox via the manager.
    pub fn with_agent_run(mut self, agent_run: Arc<dyn AgentRun>) -> Self {
        self.agent_run = Some(agent_run);
        self
    }

    /// Routes a coding thread's shell/coding tools into its own sandbox.
    pub fn with_thread_envs(mut self, thread_envs: Arc<dyn ThreadEnvs>) -> Self {
        self.thread_envs = Some(thread_envs);
        self
    }

    /// Saves MEMORY notes and puts saved notes into every prompt.
    pub fn with_mem_notes(mut self, mem_notes: Arc<dyn MemNoteStore>) -> Self {
        self.mem_notes = Some(mem_notes);
        self
    }

    /// This turn's work tree: the thread's own, or a one-turn one when the
    /// chat has no thread id. Never the shared sandbox while thread
    /// environments are wired.
    fn turn_env(&self, thread_id: Option<&str>, agent: Option<&str>) -> TurnEnv {
        let Some(envs) = self.thread_envs.as_ref() else {
            return TurnEnv::Shared(Arc::clone(&self.runner));
        };
        let thread = thread_id.map(str::trim).filter(|t| !t.is_empty());
        let key = thread.map_or_else(one_turn_key, str::to_owned);
        match (envs.runner_for(&key, agent), thread) {
            (Ok(runner), Some(_)) => TurnEnv::Thread(runner),
            (Ok(runner), None) => TurnEnv::OneTurn { key, runner },
            (Err(e), _) => {
                tracing::warn!(error = %e, "chat work tree unavailable");
                TurnEnv::Unavailable(e)
            }
        }
    }

    /// Embeds the skill sheets attached to the named agent into every prompt.
    pub fn with_skills(mut self, skills: Arc<SkillService>) -> Self {
        self.skills = Some(skills);
        self
    }

    /// Skill sheets attached to the named agent, formatted for the prompt.
    /// Unknown agent / no repo / store errors degrade to empty (fail open).
    async fn agent_skills(&self, agent: Option<&str>) -> String {
        let Some(skills) = self.skills.as_ref() else {
            return String::new();
        };
        let named = agent.map(str::trim).filter(|n| !n.is_empty());
        let agent = match named {
            Some(name) => self.agents.by_name(name).await.ok().flatten(),
            None => None,
        };
        let Some(cfg) = agent else {
            return String::new();
        };
        match skills.list_for_agent(cfg.id).await {
            Ok(rows) => rows
                .iter()
                .map(|s| format!("### {}\n{}\n", s.name, s.body))
                .collect(),
            Err(_) => String::new(),
        }
    }

    /// The named agent's tools and permission policy. The tool list keeps
    /// its old meaning (empty = every tool available); WHETHER a call may
    /// run is decided by the policy. Unnamed chats and store errors get the
    /// default policy — read-only tools run, everything else needs approval
    /// (fail closed).
    async fn agent_policy(&self, agent: Option<&str>) -> (ToolSet, Permissions) {
        let Some(name) = agent.map(str::trim).filter(|n| !n.is_empty()) else {
            return (ToolSet::all(), Permissions::default());
        };
        match self.agents.by_name(name).await {
            Ok(Some(cfg)) => {
                // stale/unknown names in the stored tool list must not mute
                // the agent; the policy still gates every call
                let tools =
                    ToolSet::from_names(&cfg.allowed_tools).unwrap_or_else(|_| ToolSet::all());
                (tools, cfg.permissions())
            }
            _ => (ToolSet::all(), Permissions::default()),
        }
    }

    /// The named agent's sandbox env vars; unnamed/unknown = none.
    async fn agent_env(&self, agent: Option<&str>) -> task_rs::AgentEnv {
        let Some(name) = agent.map(str::trim).filter(|n| !n.is_empty()) else {
            return task_rs::AgentEnv::default();
        };
        match self.agents.by_name(name).await {
            Ok(Some(cfg)) => cfg.env(),
            _ => task_rs::AgentEnv::default(),
        }
    }

    /// Custom reasoning depth configured on the named agent; off/unknown = Off.
    async fn agent_think_level(&self, agent: Option<&str>) -> ThinkLevel {
        let Some(name) = agent.map(str::trim).filter(|n| !n.is_empty()) else {
            return ThinkLevel::default();
        };
        match self.agents.by_name(name).await {
            Ok(Some(cfg)) => cfg.think_level(),
            _ => ThinkLevel::default(),
        }
    }

    /// The call to run now, and whether the reply held another one.
    fn next_call(&self, reply: &GenReply, allow_tools: bool, rounds: usize) -> Option<(ToolCall, bool)> {
        if !allow_tools || rounds >= TOOL_ROUNDS_MAX {
            return None;
        }
        // an interrupted partial reply never acts on tools
        if reply.text.contains(INTERRUPTED_NOTE) {
            return None;
        }
        let Some(found) = ToolCall::find(&reply.text) else {
            return match ToolCall::bare_board(&reply.text)? {
                BareBoard::Call { call, more } => Some((call, more)),
                BareBoard::Unreadable => None,
            };
        };
        let more = ToolCall::parse(found.rest).is_some_and(|next| next != found.call);
        Some((found.call, more))
    }

    /// A tool line was offered but does not parse: one corrective turn while
    /// budget remains, instead of dead-ending on the raw line.
    fn malformed_tool(&self, reply: &GenReply, allow_tools: bool, rounds: usize) -> bool {
        allow_tools && rounds < TOOL_ROUNDS_MAX && ToolCall::offers(&reply.text)
    }

    /// Why a finished reply without a call is sent back: a board command that
    /// cannot run as written, or a results block of its own.
    fn sent_back(&self, reply: &GenReply, allow_tools: bool, rounds: usize) -> Option<&'static str> {
        if !allow_tools || rounds >= TOOL_ROUNDS_MAX || reply.text.contains(INTERRUPTED_NOTE) {
            return None;
        }
        match ToolCall::bare_board(&reply.text) {
            Some(_) => Some(NOTE_BARE_BOARD),
            None => makes_up_results(&reply.text).then_some(NOTE_MADE_UP),
        }
    }

    /// Deterministic work-request fallback (user option 2): the chat's agent
    /// is bound, the model answered without any tool call — classify the
    /// message once and, for a do/build/change request, open a card in the
    /// chat's project, assign the agent and run it. Pure questions keep the
    /// model's normal answer.
    async fn auto_card(
        &self,
        cmd: &ChatCmd,
        allow_tools: bool,
        rounds: usize,
        reply: &GenReply,
        policy: &Permissions,
    ) -> Option<String> {
        let agent = cmd
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())?;
        let token = cmd.board_token.clone()?;
        let project_id = cmd.project_id.filter(|id| *id > 0)?;
        // nobody asked for work in a turn that started by itself
        if self.unattended || !allow_tools || rounds > 0 || ToolCall::offers(&reply.text) {
            return None;
        }
        // an interrupted partial is not a finished answer: keep it as-is
        if reply.text.contains(INTERRUPTED_NOTE) {
            return None;
        }
        // a pasted system/persona prompt is not a task
        if looks_like_system_prompt(&cmd.message) {
            return None;
        }
        // The fallback acts for the agent (create, assign, run): it only
        // happens when the agent's policy lets every step run unasked.
        let steps = [
            ToolCall::CardCreate {
                project_id,
                title: String::new(),
                description: None,
            },
            ToolCall::CardAgent {
                card_id: 0,
                agent: agent.to_owned(),
            },
            ToolCall::CardRun { card_id: 0 },
        ];
        if !steps
            .iter()
            .all(|s| PermissionGate::allows(policy, s, false))
        {
            return None;
        }
        if !self.is_work_request(&cmd.message).await {
            return None;
        }
        let create = BoardOp::CreateCard {
            project_id,
            title: short_title(&cmd.message),
            description: Some(cmd.message.chars().take(AUTO_DESC_MAX_CHARS).collect()),
        };
        let created = self.board_blocking(cmd, Some(token.clone()), create).await;
        let card_id = parse_card_id(&created)?;
        self.board_blocking(
            cmd,
            Some(token.clone()),
            BoardOp::AssignAgent {
                card_id,
                agent: agent.to_owned(),
            },
        )
        .await;
        let run = self
            .board_blocking(cmd, Some(token), BoardOp::RunCard { card_id })
            .await;
        Some(format!(
            "{AUTO_REPLY_OPEN}card {card_id} for agent {agent} and ran it:\n{run}"
        ))
    }

    /// One tiny YES/NO inference: does the message ask for work?
    async fn is_work_request(&self, message: &str) -> bool {
        let prompt = format!("{CLASSIFY_PROMPT}{message}{CLASSIFY_QUESTION}");
        match self
            .infer(&self.engine, prompt, None, CLASSIFY_MAX_TOKENS, false)
            .await
        {
            Ok(r) => r.text.trim().to_uppercase().starts_with(CLASSIFY_YES),
            Err(_) => false,
        }
    }

    async fn infer(
        &self,
        engine: &Arc<dyn Inference>,
        prompt: String,
        image: Option<String>,
        max_tokens: usize,
        think: bool,
    ) -> Result<GenReply, String> {
        let rx = engine.submit_with_image(prompt, image, max_tokens, think)?;
        rx.await
            .map_err(|_| "inference dropped the job".to_string())?
    }

    async fn search_blocking(&self, query: &str) -> Result<Vec<SearchResult>, String> {
        let searcher = Arc::clone(&self.searcher);
        let owned = query.to_string();
        tokio::task::spawn_blocking(move || searcher.search(&owned))
            .await
            .map_err(|_| "search task panicked".to_string())?
    }

    async fn fetch_blocking(&self, url: &str) -> Result<String, String> {
        let fetcher = Arc::clone(&self.fetcher);
        let owned = url.to_string();
        tokio::task::spawn_blocking(move || fetcher.fetch(&owned))
            .await
            .map_err(|_| "fetch task panicked".to_string())?
    }

    /// Runs one shell command; `network` = outbound internet (only when
    /// the agent's policy has a `Network` allow rule).
    async fn shell_blocking_on(
        &self,
        runner: Arc<dyn Runner>,
        cmd: &str,
        network: bool,
    ) -> Result<String, String> {
        let owned = cmd.to_string();
        tokio::task::spawn_blocking(move || {
            if network {
                runner.run_online(&owned)
            } else {
                runner.run(&owned)
            }
        })
            .await
            .map_err(|_| "shell task panicked".to_string())?
    }

    /// Build the turn outcome, first attaching any produced artifacts to the
    /// target card (no-op without card id or resource store).
    async fn finish(
        &self,
        runner: &Arc<dyn Runner>,
        cmd: &ChatCmd,
        last_good: (String, String, GenStats),
        searched: bool,
        mut tools: Vec<ToolUse>,
    ) -> ChatOutcome {
        if let Some(card_id) = cmd.card_id {
            self.persist_artifacts(runner, card_id, &tools).await;
        }
        self.keep_artifacts(runner, cmd, &mut tools).await;
        self.outcome(last_good, searched, tools)
    }

    /// Store every image/HTML tool output as an artifact and stamp its id on
    /// the trace, so the reply can show it inline. Best effort.
    async fn keep_artifacts(&self, runner: &Arc<dyn Runner>, cmd: &ChatCmd, tools: &mut [ToolUse]) {
        let Some(store) = self.artifacts.as_ref() else {
            return;
        };
        let root = runner.workspace_root();
        let origin = crate::app::artifact::ArtifactOrigin {
            agent: cmd.agent.clone().unwrap_or_default(),
            thread_id: cmd.thread_id.clone(),
            card_id: cmd.card_id,
            project_id: cmd.project_id,
        };
        let mut kept = 0usize;
        // One row per path per turn: later mentions reuse the stored id.
        let mut by_path: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        for artifact in tools.iter_mut().flat_map(|t| t.artifacts.iter_mut()) {
            if let Some(&id) = by_path.get(&artifact.path) {
                artifact.stored_id = Some(id);
                continue;
            }
            if kept >= task_rs::ARTIFACT_MAX_PER_RUN {
                break;
            }
            let Some(new) = crate::app::artifact::read_artifact(
                &root,
                &artifact.path,
                task_rs::ArtifactSource::Chat,
                &origin,
            ) else {
                continue;
            };
            match store.add(new).await {
                Ok(id) => {
                    artifact.stored_id = Some(id);
                    by_path.insert(artifact.path.clone(), id);
                    kept += 1;
                }
                Err(e) => tracing::warn!("artifact {} not kept: {e}", artifact.path),
            }
        }
        if kept > 0 {
            crate::app::events::publish(crate::app::events::EventKind::Artifact);
        }
    }

    /// Files a successful shell call left behind: tokens in its output that
    /// exist under the workspace root with a known image/text extension.
    fn scan_artifacts(&self, runner: &Arc<dyn Runner>, output: &str) -> Vec<String> {
        let root = runner.workspace_root();
        let mut found: Vec<String> = Vec::new();
        for token in output.split(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
            if token.is_empty()
                || found.contains(&token.to_string())
                || ArtifactKind::from_path(token) == ArtifactKind::File
            {
                continue;
            }
            if root.join(token).is_file() {
                found.push(token.to_string());
                if found.len() >= ARTIFACT_SCAN_MAX {
                    break;
                }
            }
        }
        found
    }

    /// Upsert every tool artifact as a card resource: images inline as data
    /// URLs (size-capped), text truncated, other files stored by path.
    async fn persist_artifacts(&self, runner: &Arc<dyn Runner>, card_id: i64, tools: &[ToolUse]) {
        let Some(resources) = self.resources.as_ref() else {
            return;
        };
        let root = runner.workspace_root();
        for artifact in tools.iter().flat_map(|t| &t.artifacts) {
            let full = root.join(&artifact.path);
            let Some(name) = full.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let content = match artifact.kind {
                ArtifactKind::Image => {
                    let Ok(meta) = std::fs::metadata(&full) else {
                        continue;
                    };
                    if meta.len() > RESOURCE_IMAGE_MAX_BYTES {
                        artifact.path.clone()
                    } else if let Ok(bytes) = std::fs::read(&full) {
                        let ext = full
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or_default();
                        format!("data:{};base64,{}", image_mime(ext), use_base64(&bytes))
                    } else {
                        continue;
                    }
                }
                ArtifactKind::Text => std::fs::read_to_string(&full)
                    .map(|s| s.chars().take(RESOURCE_TEXT_MAX_CHARS).collect())
                    .unwrap_or_else(|_| artifact.path.clone()),
                ArtifactKind::File => artifact.path.clone(),
            };
            if let Err(e) = resources
                .upsert(UpsertResource {
                    card_id,
                    name,
                    content: &content,
                })
                .await
            {
                tracing::warn!("artifact {name} not attached to card {card_id}: {e}");
            }
        }
    }

    fn outcome(
        &self,
        last_good: (String, String, GenStats),
        searched: bool,
        tools: Vec<ToolUse>,
    ) -> ChatOutcome {
        let (text, model, stats) = last_good;
        let text = if ToolCall::offers(&text) {
            TOOL_FALLBACK_NOTE.to_string()
        } else {
            text
        };
        ChatOutcome {
            model: Some(model),
            text,
            searched,
            tools,
            stats,
        }
    }

    fn board_op(call: &ToolCall) -> Option<BoardOp> {
        match call {
            ToolCall::CardCreate {
                project_id,
                title,
                description,
            } => Some(BoardOp::CreateCard {
                project_id: *project_id,
                title: title.clone(),
                description: description.clone(),
            }),
            ToolCall::CardAgent { card_id, agent } => Some(BoardOp::AssignAgent {
                card_id: *card_id,
                agent: agent.clone(),
            }),
            ToolCall::CardImage { card_id, image } => Some(BoardOp::SetImage {
                card_id: *card_id,
                image: image.clone(),
            }),
            ToolCall::RoutineCreate {
                cron,
                agent,
                name,
                instruction,
            } => Some(BoardOp::CreateRoutine {
                name: name.clone(),
                cron: cron.clone(),
                agent: agent.clone(),
                instruction: instruction.clone(),
            }),
            ToolCall::RoutineCron { routine_id, cron } => Some(BoardOp::SetRoutineCron {
                routine_id: *routine_id,
                cron: cron.clone(),
            }),
            ToolCall::RoutineAgent { routine_id, agent } => Some(BoardOp::SetRoutineAgent {
                routine_id: *routine_id,
                agent: agent.clone(),
            }),
            ToolCall::RoutineDelete { routine_id } => Some(BoardOp::DeleteRoutine {
                routine_id: *routine_id,
            }),
            ToolCall::RoutineShow { routine_id } => Some(BoardOp::ShowRoutine {
                routine_id: *routine_id,
            }),
            ToolCall::RoutineRun { routine_id } => Some(BoardOp::RunRoutine {
                routine_id: *routine_id,
            }),
            ToolCall::RoutineEdit {
                routine_id,
                instruction,
            } => Some(BoardOp::SetRoutineInstruction {
                routine_id: *routine_id,
                instruction: instruction.clone(),
            }),
            ToolCall::CardRun { card_id } => Some(BoardOp::RunCard { card_id: *card_id }),
            ToolCall::BoardList => Some(BoardOp::Summary),
            ToolCall::CardFind { query } => Some(BoardOp::FindCards {
                query: query.clone(),
            }),
            _ => None,
        }
    }

    /// Which permission kind this board toolcall needs.
    fn board_kind(call: &ToolCall) -> Option<ToolKind> {
        match call {
            ToolCall::BoardList | ToolCall::CardFind { .. } | ToolCall::RoutineShow { .. } => {
                Some(ToolKind::Board)
            }
            ToolCall::CardCreate { .. }
            | ToolCall::CardAgent { .. }
            | ToolCall::CardImage { .. }
            | ToolCall::CardRun { .. } => Some(ToolKind::Card),
            ToolCall::RoutineCreate { .. }
            | ToolCall::RoutineCron { .. }
            | ToolCall::RoutineAgent { .. }
            | ToolCall::RoutineDelete { .. }
            | ToolCall::RoutineRun { .. }
            | ToolCall::RoutineEdit { .. } => Some(ToolKind::Routine),
            _ => None,
        }
    }

    async fn board_blocking(
        &self,
        cmd: &ChatCmd,
        token: Option<String>,
        op: BoardOp,
    ) -> String {
        let thread_id = thread_of(cmd);
        match self.board.exec(BoardRequest { token, op, thread_id }).await {
            Ok(out) => out,
            Err(e) => format!("error: {e}"),
        }
    }
}

/// The turn's chat thread as a stored thread id (`None` for a thread-less
/// turn or a non-numeric key).
fn thread_of(cmd: &ChatCmd) -> Option<i64> {
    cmd.thread_id.as_deref().and_then(|t| t.trim().parse().ok())
}

/// True when the message opens like a pasted system prompt (`# System …`,
/// `System: …`, `<system>` …) rather than a request.
pub fn looks_like_system_prompt(message: &str) -> bool {
    let Some(first) = message.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return false;
    };
    let first = first.to_lowercase();
    SYSTEM_PROMPT_MARKERS.iter().any(|m| first.starts_with(m))
}

/// First words of the message, capped — the auto-card title.
fn short_title(message: &str) -> String {
    let mut title = String::new();
    for word in message.split_whitespace() {
        if title.chars().count() + word.chars().count() + 1 > AUTO_TITLE_MAX_CHARS {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    if title.is_empty() {
        AUTO_TITLE_FALLBACK.to_owned()
    } else {
        title
    }
}

/// `card 12 created …` → 12 (the board's CreateCard reply format).
fn parse_card_id(created: &str) -> Option<i64> {
    created
        .strip_prefix(CARD_ID_PREFIX)
        .and_then(|rest| rest.split_once(' '))
        .and_then(|(id, _)| id.parse().ok())
}

impl ChatHandling for ChatUseCase {
    fn inference(&self) -> Option<Arc<dyn Inference>> {
        Some(self.engine.clone())
    }

    /// One chat turn in its own work tree; a one-turn work tree is removed
    /// when the turn ends, whatever the outcome.
    async fn execute(&self, mut cmd: ChatCmd) -> Result<ChatOutcome, String> {
        // No agent picked for the turn → the saved default agent.
        cmd.agent = crate::infra::settings::default_agent::or_default(cmd.agent.as_deref());
        let env = self.turn_env(cmd.thread_id.as_deref(), cmd.agent.as_deref());
        let chat = env.chat_key(cmd.thread_id.as_deref());
        // A chat without a thread ends with this turn: so do its agent sandboxes.
        let one_turn = cmd.thread_id.as_deref().is_none_or(|t| t.trim().is_empty());
        let outcome = self.run_turn(cmd, &env, &chat).await;
        env.release(self.thread_envs.as_ref());
        if let (true, Some(run)) = (one_turn, self.agent_run.as_ref()) {
            let run = Arc::clone(run);
            let _ = tokio::task::spawn_blocking(move || run.end_chat(&chat)).await;
        }
        outcome
    }
}

impl ChatUseCase {
    /// Save one MEMORY note: share → the project's `mem_share` folder, own →
    /// this turn's work tree. Returns the model-facing result line.
    async fn save_memory(
        &self,
        env: &TurnEnv,
        project: Option<i64>,
        scope: MemScope,
        name: MemName,
        text: String,
    ) -> Result<String, String> {
        let Some(store) = self.mem_notes.as_ref().map(Arc::clone) else {
            return Err(NOTE_NO_MEM_STORE.to_owned());
        };
        let work_tree = env.work_tree();
        tokio::task::spawn_blocking(move || {
            store
                .save(scope, project, work_tree.as_deref(), &name, &text)
                .map(|_| format!("saved {} memory note {}", scope.as_str(), name.file_name()))
        })
        .await
        .map_err(|_| "memory task panicked".to_string())?
    }

    /// Saved notes (shared for the project, then this work tree's own) for
    /// the top of the prompt; empty without a store or notes.
    async fn memory_context(&self, env: &TurnEnv, project: Option<i64>) -> String {
        let Some(store) = self.mem_notes.as_ref().map(Arc::clone) else {
            return String::new();
        };
        let work_tree = env.work_tree();
        tokio::task::spawn_blocking(move || store.prompt_context(project, work_tree.as_deref()))
            .await
            .unwrap_or_default()
    }

    /// Zed-style agentic loop: the model may call tools before answering.
    async fn run_turn(
        &self,
        cmd: ChatCmd,
        env: &TurnEnv,
        chat: &str,
    ) -> Result<ChatOutcome, String> {
        let allow_tools = cmd.mode == SearchMode::Auto;
        let think_level = self.agent_think_level(cmd.agent.as_deref()).await;
        // Agent-configured thinking joins the per-request toggle: either one
        // turns the reasoning block on.
        let think = cmd.think || think_level.on();
        let (available, policy) = self.agent_policy(cmd.agent.as_deref()).await;
        let tools = PermissionGate::offered(&available, &policy);
        // Sandbox internet follows the agent's `Network` rule, as card runs do.
        let network = policy.network_allowed();
        // This turn's own work tree (thread or one-turn), never a shared one.
        let base_runner = env.runner();
        // The turn's agent variables reach every SHELL command; an agent
        // without any clears what an earlier turn left on a shared runner.
        let agent_env = self.agent_env(cmd.agent.as_deref()).await;
        base_runner.set_env(agent_env.pairs());

        let mut context = self.memory_context(env, cmd.project_id).await;
        let agent_skills = self.agent_skills(cmd.agent.as_deref()).await;
        // The bound agent's name must reach the model: CARD_AGENT needs it and
        // otherwise the model stalls asking "which agent?".
        if let Some(name) = cmd
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            context.push_str(&format!(
                "CHAT AGENT: {name} is bound to this chat — assign it to new cards with CARD_AGENT unless the user names another agent.\n"
            ));
        }
        if allow_tools && tools.allows(ToolKind::Shell) {
            context.push_str(if network {
                CHAT_NETWORK_ON
            } else {
                CHAT_NETWORK_OFF
            });
            context.push_str(&crate::app::card_run::env_hint(&agent_env));
        }
        if !agent_skills.is_empty() {
            context.push_str(PROJECT_SKILLS_HEADER);
            context.push_str(&agent_skills);
        }
        // Task snapshot: ground the turn on the card's state + comment
        // thread, so a mention reply continues where the last one left off.
        if let Some(card_id) = cmd.card_id {
            if let Some(snap) = self.board.card_context(card_id).await {
                context.push_str(&snap);
                context.push('\n');
            }
        }
        if let Some(hint) = think_hint(think_level) {
            context.push_str(hint);
            context.push('\n');
        }
        // Earlier turns of this thread: every model call is one-shot, so the
        // conversation only continues when it travels in the prompt.
        if !cmd.history.is_empty() {
            context.push_str(&cmd.history);
            context.push('\n');
        }
        let mut trace: Vec<ToolUse> = Vec::new();
        // card-flow progress across this turn's board tools
        let mut created_card: Option<i64> = None;
        let mut card_assigned = false;
        let mut card_ran = false;
        let mut routine_made = false;
        // stream every finished tool call to the UI as it happens
        let emit_tool = |u: &ToolUse| {
            if let Some(tx) = &self.tools_tx {
                let _ = tx.send(ToolEvent::from(u));
            }
        };
        let mut searched = false;
        if cmd.mode == SearchMode::Force {
            let results = self.search_blocking(&cmd.message).await?;
            searched = true;
            trace.push(ToolUse::new(
                ToolKind::Search,
                &cmd.message,
                &Ok(Prompt::format_results(&cmd.message, &results)),
            ));
            emit_tool(trace.last().expect("just pushed"));
            context.push_str(&Prompt::format_results(&cmd.message, &results));
        }

        let mut prompt = Prompt::build(
            &cmd.message,
            &context,
            allow_tools,
            cmd.board_token.is_some(),
            &tools,
        );
        let engine = self
            .agent_engine(cmd.agent.as_deref(), cmd.model.as_deref())
            .await;
        let mut reply = self
            .infer(&engine, prompt, cmd.image.clone(), cmd.max_tokens, think)
            .await?;
        let mut last_good = (reply.text.clone(), reply.model.clone(), reply.stats);

        let mut rounds = 0usize;
        // What this turn did so far, shown after the user's message: a round
        // is one-shot, and a request that comes last reads as not started.
        let mut log = String::new();
        let mut made_up = 0usize;
        // The last board call that succeeded: the same call again is skipped.
        let mut done_board: Option<ToolCall> = None;
        // URLs already fetched in this turn, and the shell command that just
        // succeeded: asking again is answered with TOOL_REPEATED, not re-run.
        let mut fetched: Vec<String> = Vec::new();
        let mut last_shell: Option<String> = None;
        // Files and notes as last written since a command ran: writing the
        // same content again changes nothing.
        let mut written: Vec<ToolCall> = Vec::new();
        let mut repeats = 0usize;
        loop {
            let (call, more) = match self.next_call(&reply, allow_tools, rounds) {
                Some(call) => call,
                None => {
                    let note = if self.malformed_tool(&reply, allow_tools, rounds) {
                        TOOL_MALFORMED
                    } else if made_up < MADE_UP_MAX
                        && let Some(note) = self.sent_back(&reply, allow_tools, rounds)
                    {
                        made_up += 1;
                        note
                    } else {
                        break;
                    };
                    rounds += 1;
                    log.push_str(TOOL_RESULT_HEADER);
                    log.push_str(note);
                    prompt = Prompt::build(
                        &format!("{}{log}{CHAT_NEXT_STEP}", cmd.message),
                        &context,
                        allow_tools,
                        cmd.board_token.is_some(),
                        &tools,
                    );
                    reply = match self
                        .infer(&engine, prompt, None, cmd.max_tokens, think)
                        .await
                    {
                        Ok(r) => {
                            last_good = (r.text.clone(), r.model.clone(), r.stats);
                            r
                        }
                        Err(e) => {
                            tracing::warn!("chat malformed-tool retry inference failed: {e}");
                            return Ok(self
                                .finish(&base_runner, &cmd, last_good, searched, trace)
                                .await);
                        }
                    };
                    continue;
                }
            };
            rounds += 1;
            log.push_str(CALLED_HEAD);
            log.push_str(&called(&call));
            let runner = base_runner.clone();
            // Every call passes the permission gate before it runs.
            let repeated = done_board.as_ref() == Some(&call)
                || match &call {
                    ToolCall::Fetch(url) => fetched.contains(url),
                    ToolCall::Shell(c) => last_shell.as_deref() == Some(c.as_str()),
                    ToolCall::Coding { .. } | ToolCall::Memory { .. } => written.contains(&call),
                    _ => false,
                };
            let mut verdict = PermissionGate::check(&policy, &call, self.unattended);
            if !repeated
                && verdict.decision == Decision::Ask
                && let Some(approvals) = self.approvals.as_ref()
            {
                let pending = PermissionGate::pending(&call, &verdict, cmd.agent.as_deref());
                verdict = PermissionGate::answered(approvals.ask(pending).await);
            }
            if repeated {
                if repeats < REPEAT_FREE_MAX {
                    rounds -= 1;
                }
                repeats += 1;
                log.push_str(TOOL_RESULT_HEADER);
                log.push_str(TOOL_REPEATED);
            } else if verdict.decision != Decision::Allow {
                let (tool, subject) = PermissionGate::request(&call);
                let note = PermissionGate::note(&verdict);
                trace.push(ToolUse::refused(
                    PermissionGate::tool_kind(tool),
                    &subject,
                    &note,
                ));
                emit_tool(trace.last().expect("just pushed"));
                log.push_str(TOOL_RESULT_HEADER);
                log.push_str(&note);
            } else {
                // only an unbroken run of the same command counts as a repeat
                last_shell = None;
                let done = call.clone();
                match call {
                    ToolCall::Search(query) if tools.allows(ToolKind::Search) => {
                        searched = true;
                        let result = self
                            .search_blocking(&query)
                            .await
                            .map(|results| Prompt::format_results(&cmd.message, &results));
                        trace.push(ToolUse::new(ToolKind::Search, &query, &result));
                        emit_tool(trace.last().expect("just pushed"));
                        let note = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&note);
                    }
                    ToolCall::Fetch(url) if tools.allows(ToolKind::Fetch) => {
                        let result = self.fetch_blocking(&url).await;
                        if result.is_ok() {
                            fetched.push(url.clone());
                        }
                        trace.push(ToolUse::new(ToolKind::Fetch, &url, &result));
                        emit_tool(trace.last().expect("just pushed"));
                        let page = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&page);
                    }
                    ToolCall::Shell(shell_cmd) if tools.allows(ToolKind::Shell) => {
                        written.clear();
                        let result = self
                            .shell_blocking_on(Arc::clone(&runner), &shell_cmd, network)
                            .await;
                        if result.is_ok() {
                            last_shell = Some(shell_cmd.clone());
                        }
                        let mut use_ = ToolUse::new(ToolKind::Shell, &shell_cmd, &result);
                        if result.is_ok() {
                            for path in
                                self.scan_artifacts(&runner, result.as_deref().unwrap_or_default())
                            {
                                use_ = use_.with_artifact(&path);
                            }
                        }
                        trace.push(use_);
                        emit_tool(trace.last().expect("just pushed"));
                        let out = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&out);
                    }
                    ToolCall::Coding { path, code } if tools.allows(ToolKind::Coding) => {
                        let bytes = code.len();
                        let label = format!("write {path} ({bytes} bytes)");
                        let label_path = path.clone();
                        let result =
                            tokio::task::spawn_blocking(move || runner.write_file(&path, &code))
                                .await
                                .map_err(|_| "coding task panicked".to_string())
                                .and_then(|inner| inner)
                                .map(|_| "file written".to_string());
                        let mut use_ = ToolUse::new(ToolKind::Coding, &label, &result);
                        if result.is_ok() {
                            use_ = use_.with_artifact(&label_path);
                            note_written(&mut written, done);
                        }
                        trace.push(use_);
                        emit_tool(trace.last().expect("just pushed"));
                        let out = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&out);
                    }
                    ToolCall::AgentRun { agent, cmd } if tools.allows(ToolKind::Agent) => {
                        let label = format!("run {agent}: {cmd}");
                        let result = match self.agent_run.as_ref() {
                            Some(run) => {
                                let (run, chat) = (Arc::clone(run), chat.to_owned());
                                // The sandbox belongs to the named agent: its env, not the chat's.
                                let env = self.agent_env(Some(&agent)).await.pairs();
                                tokio::task::spawn_blocking(move || run.run_for(&agent, &chat, &cmd, env))
                                    .await
                                    .map_err(|_| "agent run task panicked".to_string())
                                    .and_then(|inner| inner)
                            }
                            None => Err("no agent runner is configured".to_string()),
                        };
                        trace.push(ToolUse::new(ToolKind::Agent, &label, &result));
                        emit_tool(trace.last().expect("just pushed"));
                        let out = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&out);
                    }
                    ToolCall::Mcp { server, tool, args } if tools.allows(ToolKind::Mcp) => {
                        let label = format!("{server}.{tool} {args}");
                        let result = mcp_call_blocking(server, tool, args).await;
                        trace.push(ToolUse::new(ToolKind::Mcp, &label, &result));
                        emit_tool(trace.last().expect("just pushed"));
                        let out = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&out);
                    }
                    ToolCall::Memory { scope, name, text } if tools.allows(ToolKind::Memory) => {
                        let label = format!("{} {}", scope.as_str(), name.file_name());
                        let result = self
                            .save_memory(env, cmd.project_id, scope, name, text)
                            .await;
                        if result.is_ok() {
                            note_written(&mut written, done);
                        }
                        trace.push(ToolUse::new(ToolKind::Memory, &label, &result));
                        emit_tool(trace.last().expect("just pushed"));
                        let out = result.unwrap_or_else(|e| format!("{TOOL_ERROR}{e}"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&out);
                    }
                    call if Self::board_kind(&call).is_some_and(|k| tools.allows(k)) => {
                        let token = cmd.board_token.clone();
                        let kind = Self::board_kind(&call).expect("matched guard");
                        let op = Self::board_op(&call).expect("matched guard");
                        let out = self.board_blocking(&cmd, token, op).await;
                        // Track card-flow progress: a created card with an agent
                        // but no run gets auto-run after the loop (see below).
                        match &call {
                            ToolCall::CardCreate { .. } => {
                                created_card = parse_card_id(&out);
                                card_ran = false;
                            }
                            ToolCall::CardAgent { .. } => card_assigned = true,
                            ToolCall::CardRun { .. } => {
                                card_ran = true;
                                created_card = None;
                            }
                            ToolCall::RoutineCreate { .. } => routine_made = true,
                            _ => {}
                        }
                        let ok = !out.starts_with(BOARD_ERROR_PREFIX);
                        // name the call beside its result: the model's rounds
                        // are one-shot, it cannot see what it asked for
                        let (_, op_name) = PermissionGate::request(&call);
                        done_board = ok.then_some(call);
                        trace.push(ToolUse {
                            kind,
                            input: String::new(),
                            ok,
                            summary: out.chars().take(TOOL_SUMMARY_MAX).collect(),
                            artifacts: Vec::new(),
                        });
                        emit_tool(trace.last().expect("just pushed"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(&format!("{op_name}: {out}"));
                    }
                    _ => {
                        trace.push(ToolUse::denied(ToolKind::Search, ""));
                        emit_tool(trace.last().expect("just pushed"));
                        log.push_str(TOOL_RESULT_HEADER);
                        log.push_str(TOOL_DENIED);
                    }
                }
            }
            if more {
                log.push('\n');
                log.push_str(NOTE_ONE_CALL);
            }
            prompt = Prompt::build(
                &format!("{}{log}{CHAT_NEXT_STEP}", cmd.message),
                &context,
                allow_tools,
                cmd.board_token.is_some(),
                &tools,
            );
            reply = match self
                .infer(&engine, prompt, None, cmd.max_tokens, think)
                .await
            {
                Ok(r) => {
                    last_good = (r.text.clone(), r.model.clone(), r.stats);
                    r
                }
                Err(e) => {
                    tracing::warn!("chat tool round {rounds} inference failed: {e}");
                    return Ok(self
                        .finish(&base_runner, &cmd, last_good, searched, trace)
                        .await);
                }
            };
        }

        // Option-2 fallback: agent bound, no tool ran, plain answer — for a
        // work request open a card and run it instead of chat-back.
        if let Some(text) = self
            .auto_card(&cmd, allow_tools, rounds, &reply, &policy)
            .await
        {
            last_good.0 = text.clone();
            reply.text = text;
        }

        // The model created + assigned a card but dropped CARD_RUN: run it
        // here so a work turn always ends in an executed card. Skipped when
        // the turn set up a routine instead (recurring work runs when due).
        if let (Some(card_id), true, false, false) =
            (created_card, card_assigned, card_ran, routine_made)
            && PermissionGate::allows(&policy, &ToolCall::CardRun { card_id }, self.unattended)
        {
            let run = self
                .board_blocking(&cmd, cmd.board_token.clone(), BoardOp::RunCard { card_id })
                .await;
            let note = format!("\n\n{AUTO_RUN_NOTE}{run}");
            last_good.0.push_str(&note);
            reply.text.push_str(&note);
        }

        // Tool budget exhausted while the model still wants a tool: force a
        // final answer on the gathered context, without the tool offer.
        let bare = match ToolCall::bare_board(&reply.text) {
            Some(BareBoard::Call { call, .. }) => Some(call),
            _ => None,
        };
        if allow_tools && rounds > 0 && (bare.is_some() || ToolCall::offers(&reply.text)) {
            let pending = bare.or_else(|| ToolCall::parse(&reply.text));
            reply = match self
                .infer(
                    &engine,
                    Prompt::build(
                        &format!("{}{log}{FINAL_NOW}{FINAL_HONEST}", cmd.message),
                        &context,
                        false,
                        false,
                        &tools,
                    ),
                    None,
                    cmd.max_tokens,
                    think,
                )
                .await
            {
                Ok(mut r) => {
                    if !ToolCall::offers(&r.text) {
                        r.text.push_str(&really_ran(&trace, pending.as_ref()));
                    }
                    r
                }
                Err(e) => {
                    tracing::warn!("chat final answer inference failed: {e}");
                    return Ok(self
                        .finish(&base_runner, &cmd, last_good, searched, trace)
                        .await);
                }
            };
        } else if made_up > 0 && makes_up_results(&reply.text) {
            reply.text.push_str(&really_ran(&trace, None));
        }

        Ok(self
            .finish(
                &base_runner,
                &cmd,
                (reply.text, reply.model, reply.stats),
                searched,
                trace,
            )
            .await)
    }
}

impl ModelSwitch for ChatUseCase {
    fn select(&self, name: &str) -> Result<(), String> {
        self.models.select(name)
    }

    fn selected(&self) -> Option<String> {
        self.models.selected()
    }
}

/// Run one MCP tool call off the async runtime.
pub(crate) async fn mcp_call_blocking(
    server: String,
    tool: String,
    args: String,
) -> Result<String, String> {
    let Some(mcp) = crate::port::outbound::mcp_tools() else {
        return Err("no MCP servers are connected".to_owned());
    };
    tokio::task::spawn_blocking(move || mcp.call(&server, &tool, &args))
        .await
        .map_err(|_| "MCP call task panicked".to_owned())
        .and_then(|inner| inner)
}
