//! Application layer: task board operations exposed to the chat tool loop.
//! Authorization lives here: a valid bearer token with editor role is required
//! for every operation.

use std::sync::Arc;

use async_trait::async_trait;
use task_rs::Role;

use crate::domain::{BoardOp, BoardRequest, BoardResult};
use crate::port::outbound::{BoardOps, Inference, ModelEngines};

pub struct BoardService {
    store: Arc<crate::infra::postgres::Store>,
    app: super::task::TaskApp,
    engine: Option<Arc<dyn Inference>>,
    engines: Option<Arc<dyn ModelEngines>>,
    wt: Option<Arc<super::card_run::WorkTree>>,
    /// Web tools of a routine's agent step (ROUTINE_RUN); none = text only.
    web: Option<super::routine_run::WebTools>,
}

impl BoardService {
    /// Give ROUTINE_RUN the same search/fetch a scheduled run has.
    pub fn with_web(mut self, web: super::routine_run::WebTools) -> Self {
        self.web = Some(web);
        self
    }

    pub fn new(
        store: Arc<crate::infra::postgres::Store>,
        engine: Option<Arc<dyn Inference>>,
        engines: Option<Arc<dyn ModelEngines>>,
        wt: Option<Arc<super::card_run::WorkTree>>,
    ) -> Self {
        let app = super::task::build(store.clone());
        Self {
            store,
            app,
            engine,
            engines,
            wt,
            web: None,
        }
    }

    async fn editor(&self, token: &Option<String>) -> Result<Role, String> {
        let token = token.as_deref().ok_or(FORBIDDEN)?;
        let user = self
            .store
            .auth(token)
            .await
            .map_err(|e| e.to_string())?
            .ok_or(FORBIDDEN)?;
        let role = user.role.parse::<Role>().map_err(|e| e.to_string())?;
        if role.can_edit() {
            Ok(role)
        } else {
            Err(FORBIDDEN.to_string())
        }
    }
}

/// What CARD_RUN answers in the dot's chat.
const HANDED_OFF: &str = "is running in the background. Its result comes to this chat as a new message when it ends: do not wait for it, run it again or guess the result. Tell the user it started.";
const DOT_LIMIT: &str = "not started: the dot's daily limit of card runs is used up (Settings → dot). Tell the user. Limit: ";
const FORBIDDEN: &str = "forbidden: editor role required";
const CRON_HINT: &str = " (5-field cron, UTC, e.g. 0 */5 * * * for every 5 hours)";
const NO_CARDS_MATCH: &str = "no cards match ";
const NO_AGENT: &str = "no-agent";
const NO_IMAGE: &str = "no-image";
const FORBIDDEN_ROUTINE: &str = "forbidden: owner role required to manage routines";
const NO_ROUTINE_AGENT: &str = "default";
/// BOARD_LIST line before the routines: they are not cards.
const ROUTINES_HEADER: &str =
    "routines (separate from cards — use ROUTINE_* tools with the routine id):";
/// Latest runs ROUTINE_SHOW prints.
const SHOW_RUNS_MAX: i64 = 3;
/// Output preview per run in ROUTINE_SHOW / ROUTINE_RUN results.
const ROUTINE_OUTPUT_PREVIEW_MAX: usize = 600;
const NO_RUNS: &str = "runs: none yet";
const RUN_OK: &str = "ok";
const RUN_FAILED: &str = "failed";
const FIND_HITS_MAX: usize = 8;
const TITLE_WEIGHT: u32 = 3;
const EXACT_SUBSTR_SCORE: u32 = 100;
const SNAPSHOT_COMMENTS_MAX: i64 = 20;
const SNAPSHOT_COMMENT_CHARS: usize = 400;

fn card_line(card: &task_rs::CardRow) -> String {
    let agent = card.agent_name.as_deref().unwrap_or(NO_AGENT);
    let image = card.image.as_deref().unwrap_or(NO_IMAGE);
    let project = card
        .project_id
        .map(|p| p.to_string())
        .unwrap_or_else(|| "-".to_owned());
    format!(
        "card {} `{}` (project {}, agent {}, image {})",
        card.id, card.title, project, agent, image
    )
}

fn routine_agent_label(agent: &str) -> &str {
    if agent.is_empty() {
        NO_ROUTINE_AGENT
    } else {
        agent
    }
}

/// Stored agent of a routine: `default` (any case) or blank = none, so the
/// saved default agent runs it.
fn routine_agent_value(agent: &str) -> &str {
    let agent = agent.trim();
    if agent.eq_ignore_ascii_case(NO_ROUTINE_AGENT) {
        ""
    } else {
        agent
    }
}

fn valid_cron(cron: &str) -> Result<String, String> {
    let cron = cron.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::domain::valueobject::cron::Cron::parse(&cron).map_err(|e| format!("{e}{CRON_HINT}"))?;
    Ok(cron)
}

fn routine_line(r: &task_rs::RoutineRow) -> String {
    let agent = routine_agent_label(&r.agent);
    let state = if r.enabled { "enabled" } else { "disabled" };
    format!(
        "routine {} `{}` (cron `{}` UTC, agent {}, {})",
        r.id, r.name, r.cron, agent, state
    )
}

fn run_status(ok: bool) -> &'static str {
    if ok { RUN_OK } else { RUN_FAILED }
}

fn output_preview(output: &str) -> String {
    let preview: String = output.chars().take(ROUTINE_OUTPUT_PREVIEW_MAX).collect();
    preview.trim().to_owned()
}

/// Where a routine's output goes, as one phrase.
fn routine_delivery(r: &task_rs::RoutineRow) -> &'static str {
    if r.discord_notify {
        "run history + inbox + Discord (when a webhook is set in Settings → alerts)"
    } else {
        "run history + inbox (discord off)"
    }
}

fn run_summary(card_id: i64, r: &super::card_run::RunRecord) -> String {
    const OUTPUT_PREVIEW_MAX: usize = 400;
    let status = match r.status {
        super::card_run::RunStatus::Ok => "ok",
        super::card_run::RunStatus::Failed => "failed",
        super::card_run::RunStatus::NeedsApproval => "waiting for approval",
    };
    let mut line = format!("card {card_id} ran agent {}: {status}", r.agent);
    if let Some(out) = &r.output {
        let preview: String = out.chars().take(OUTPUT_PREVIEW_MAX).collect();
        line.push_str("\noutput: ");
        line.push_str(preview.trim());
    }
    line
}

/// Token-overlap relevance: exact substring wins, then weighted matches of
/// each query token in the title (×3) and description (×1).
fn find_score(card: &task_rs::CardRow, tokens: &[String]) -> u32 {
    const MISS: u32 = 0;
    let title = card.title.to_lowercase();
    let desc = card.description.to_lowercase();
    let joined = format!("{title} {desc}");
    if tokens.iter().all(|t| joined.contains(t)) {
        return EXACT_SUBSTR_SCORE;
    }
    let score = tokens
        .iter()
        .map(|t| {
            if title.contains(t) {
                TITLE_WEIGHT
            } else if desc.contains(t) {
                1
            } else {
                MISS
            }
        })
        .sum::<u32>();
    if tokens.iter().any(|t| joined.contains(t)) {
        score
    } else {
        MISS
    }
}

#[async_trait]
impl BoardOps for BoardService {
    async fn exec(&self, req: BoardRequest) -> BoardResult {
        let role = self.editor(&req.token).await?;
        self.exec_as(role, req.op, req.thread_id).await
    }

    /// Compact task snapshot: identity, state, description and the recent
    /// comment thread. Read-only — any role may read, so no editor check.
    async fn card_context(&self, card_id: i64) -> Option<String> {
        self.snapshot(card_id).await
    }
}

impl BoardService {
    /// One operation for a caller whose role is already known.
    pub(super) async fn exec_as(&self, role: Role, op: BoardOp, thread: Option<i64>) -> BoardResult {
        match op {
            BoardOp::CreateCard {
                project_id,
                title,
                description,
            } => {
                let description = description.unwrap_or_default();
                let card = task_rs::AddCard {
                    project_id: Some(project_id),
                    column_id: task_rs::DEFAULT_COLUMNS[0].0,
                    title: &title,
                    description: &description,
                    priority: task_rs::PRIORITY_NORMAL,
                    labels: None,
                    checklist: None,
                    estimate: None,
                };
                let id = self.store.add(card).await.map_err(|e| e.to_string())?;
                self.link_thread(id, thread).await;
                crate::app::events::publish(crate::app::events::EventKind::Card);
                Ok(format!(
                    "card {id} created in project {project_id}: {title}"
                ))
            }
            BoardOp::AssignAgent { card_id, agent } => {
                // Pin the agent, keep the existing run-ledger state.
                let state = self
                    .store
                    .agent(card_id)
                    .await
                    .map_err(|e| e.to_string())?
                    .map(|a| a.state)
                    .unwrap_or(serde_json::Value::Null);
                self.store
                    .set_agent(
                        card_id,
                        &task_rs::AgentState {
                            name: agent.clone(),
                            state,
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                crate::app::events::publish(crate::app::events::EventKind::Card);
                Ok(format!("agent {agent} assigned to card {card_id}"))
            }
            BoardOp::CreateRoutine {
                name,
                cron,
                agent,
                instruction,
            } => {
                require_owner(role)?;
                self.create_routine(&name, &cron, &agent, &instruction)
                    .await
            }
            BoardOp::SetRoutineCron { routine_id, cron } => {
                require_owner(role)?;
                self.set_routine_cron(routine_id, &cron).await
            }
            BoardOp::DeleteRoutine { routine_id } => {
                require_owner(role)?;
                self.delete_routine(routine_id).await
            }
            BoardOp::SetRoutineAgent { routine_id, agent } => {
                require_owner(role)?;
                self.set_routine_agent(routine_id, &agent).await
            }
            BoardOp::ShowRoutine { routine_id } => self.show_routine(routine_id).await,
            BoardOp::RunRoutine { routine_id } => {
                require_owner(role)?;
                self.run_routine(routine_id).await
            }
            BoardOp::SetRoutineInstruction {
                routine_id,
                instruction,
            } => {
                require_owner(role)?;
                self.set_routine_instruction(routine_id, &instruction).await
            }
            BoardOp::SetImage { card_id, image } => {
                self.store
                    .set_card_image(card_id, image.as_deref())
                    .await
                    .map_err(|e| e.to_string())?;
                crate::app::events::publish(crate::app::events::EventKind::Card);
                match image {
                    Some(img) => Ok(format!("image `{img}` set on card {card_id}")),
                    None => Ok(format!("image cleared on card {card_id}")),
                }
            }
            BoardOp::RunCard { card_id } => {
                self.link_thread(card_id, thread).await;
                let dot = crate::infra::settings::dot::get();
                if dot.owns(thread) {
                    return self.hand_off(card_id, dot.max_per_day).await;
                }
                // detached: the chat turn that asked may end before the run
                let record = super::card_run::run_card_detached(
                    self.store.clone(),
                    self.engine.clone(),
                    self.engines.clone(),
                    card_id,
                    task_rs::TRIGGER_MANUAL,
                    self.wt.clone(),
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
                if let Err(e) = self
                    .store
                    .record_activity("run", &format!("started agent run for task {card_id}"))
                    .await
                {
                    tracing::warn!(error = %e, "activity log write failed");
                }
                Ok(run_summary(card_id, &record))
            }
            BoardOp::Summary | BoardOp::FindCards { .. } => {
                if let BoardOp::Summary = op {
                    return self.summary().await;
                }
                let BoardOp::FindCards { query } = &op else {
                    unreachable!("matched above")
                };
                let tokens: Vec<String> = query
                    .trim()
                    .to_lowercase()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                if tokens.is_empty() {
                    return Ok(format!("{NO_CARDS_MATCH}`{query}`"));
                }
                let cards = self.store.list(None).await.map_err(|e| e.to_string())?;
                let mut hits: Vec<(u32, &task_rs::CardRow)> = cards
                    .iter()
                    .map(|c| (find_score(c, &tokens), c))
                    .filter(|(s, _)| *s > 0)
                    .collect();
                if hits.is_empty() {
                    return Ok(format!("{NO_CARDS_MATCH}`{query}`"));
                }
                hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
                hits.truncate(FIND_HITS_MAX);
                Ok(hits
                    .iter()
                    .map(|(_, c)| card_line(c))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
        }
    }

    async fn snapshot(&self, card_id: i64) -> Option<String> {
        const SNAPSHOT_HEADER: &str = "TASK CONTEXT";
        let card = self.app.cards.get(card_id).await.ok()??;
        let status = task_rs::TaskStatus::parse(&card.column_id);
        let mut snap = format!(
            "{SNAPSHOT_HEADER}: #{} `{}` status {} priority {}",
            card.id,
            card.title,
            status.as_str(),
            card.priority
        );
        if !card.description.is_empty() {
            snap.push_str("\ndescription: ");
            snap.push_str(&card.description);
        }
        if let Ok(comments) = self.app.comments.list(card_id).await {
            let from = comments
                .len()
                .saturating_sub(SNAPSHOT_COMMENTS_MAX as usize);
            for c in &comments[from..] {
                let body: String = c.body.chars().take(SNAPSHOT_COMMENT_CHARS).collect();
                snap.push_str(&format!("\n- {}: {}", c.author, body));
            }
        }
        Some(snap)
    }
}

impl BoardService {
    async fn summary(&self) -> Result<String, String> {
        board_summary(&self.store).await
    }

    /// Link a card to the chat thread that made or ran it. Best effort: a
    /// failed link only means the card runs without that chat's files.
    async fn link_thread(&self, card_id: i64, thread: Option<i64>) {
        let Some(thread_id) = thread else {
            return;
        };
        if let Err(e) = self.store.link_card_thread(card_id, thread_id).await {
            tracing::warn!(card_id, thread_id, error = %e, "card thread link not stored");
        }
    }

    /// A run asked for in the dot's chat: started, not waited for. Its end
    /// reaches that chat by itself (`app::dot`).
    async fn hand_off(&self, card_id: i64, max: u32) -> BoardResult {
        let claim = super::card_run::RunClaim::take(card_id)
            .ok_or_else(|| task_rs::StoreError::RunInProgress.to_string())?;
        if !self.store.dot_take_run(card_id, max).await.map_err(|e| e.to_string())? {
            return Err(format!("{DOT_LIMIT}{max}"));
        }
        let run = super::card_run::run_claimed_detached(
            self.store.clone(),
            self.engine.clone(),
            self.engines.clone(),
            claim,
            task_rs::TRIGGER_DOT,
            self.wt.clone(),
            super::card_run::RunInput {
                context: None,
                message: None,
            },
        );
        tokio::spawn(async move {
            if let Err(e) = run.await {
                tracing::warn!(card_id, error = %e, "dot run failed");
            }
        });
        let note = format!("the dot started task {card_id}");
        if let Err(e) = self.store.record_activity("run", &note).await {
            tracing::warn!(error = %e, "activity log write failed");
        }
        Ok(format!("card {card_id} {HANDED_OFF}"))
    }

    async fn routine(&self, routine_id: i64) -> Result<task_rs::RoutineRow, String> {
        routine_row(&self.store, routine_id).await
    }

    /// A new standalone routine. Routines never link to a card.
    async fn create_routine(
        &self,
        name: &str,
        cron: &str,
        agent: &str,
        instruction: &str,
    ) -> BoardResult {
        let cron = valid_cron(cron)?;
        let draft = task_rs::RoutineDraft {
            name: name.trim().to_owned(),
            cron: cron.clone(),
            agent: routine_agent_value(agent).to_owned(),
            instruction: instruction.trim().to_owned(),
            enabled: true,
            discord_notify: true,
            discord_mention: String::new(),
            ..Default::default()
        };
        let id = self
            .store
            .add_routine(&draft)
            .await
            .map_err(|e| e.to_string())?;
        crate::app::events::publish(crate::app::events::EventKind::Cron);
        self.log_routine(format!("created routine #{id} \"{}\"", draft.name))
            .await;
        Ok(format!(
            "routine {id} `{}` created: `{cron}` (UTC), runs agent {}; listed on the routines page",
            draft.name,
            routine_agent_label(&draft.agent)
        ))
    }

    async fn set_routine_cron(&self, routine_id: i64, cron: &str) -> BoardResult {
        let cron = valid_cron(cron)?;
        let routine = self.routine(routine_id).await?;
        self.write_routine(&routine, |d| d.cron = cron.clone())
            .await?;
        self.log_routine(format!(
            "routine #{routine_id} `{}` cron set to {cron}",
            routine.name
        ))
        .await;
        Ok(format!(
            "routine {routine_id} `{}` now runs on `{cron}` (UTC)",
            routine.name
        ))
    }

    async fn set_routine_agent(&self, routine_id: i64, agent: &str) -> BoardResult {
        let routine = self.routine(routine_id).await?;
        let value = routine_agent_value(agent).to_owned();
        self.write_routine(&routine, |d| d.agent = value.clone())
            .await?;
        let label = routine_agent_label(&value);
        self.log_routine(format!(
            "routine #{routine_id} `{}` agent set to {label}",
            routine.name
        ))
        .await;
        Ok(format!(
            "routine {routine_id} `{}` now runs agent {label}",
            routine.name
        ))
    }

    /// The routine in full plus its latest runs — how an agent checks
    /// whether a routine works without running anything.
    async fn show_routine(&self, routine_id: i64) -> BoardResult {
        routine_detail(&self.store, routine_id).await
    }

    /// Run the routine once now, exactly as the Routines page "run" does:
    /// stored in its run history, inbox alert, Discord when it opted in.
    async fn run_routine(&self, routine_id: i64) -> BoardResult {
        let routine = self.routine(routine_id).await?;
        let runners = super::routine_run::RoutineRunners {
            engine: self.engine.as_ref(),
            engines: self.engines.as_deref(),
            wt: self.wt.as_deref(),
            web: self.web.as_ref(),
        };
        let (_, row) =
            super::routine_run::run_routine_manual(&self.app, &self.store, runners, &routine, None)
                .await
                .map_err(|e| e.to_string())?;
        self.log_routine(format!(
            "ran routine #{routine_id} `{}` from chat",
            routine.name
        ))
        .await;
        // A parked run has no run row yet: the owner's answer is its next step.
        let Some(row) = row else {
            return Ok(format!(
                "routine {routine_id} `{}` stopped on a call that needs the owner's approval — it is in the approvals list and continues once they allow it ({}).",
                routine.name,
                routine_delivery(&routine)
            ));
        };
        Ok(format!(
            "routine {routine_id} `{}` ran (run {}): {}\noutput went to: {}\noutput: {}",
            routine.name,
            row.id,
            run_status(row.ok),
            routine_delivery(&routine),
            output_preview(&row.output)
        ))
    }

    async fn set_routine_instruction(&self, routine_id: i64, instruction: &str) -> BoardResult {
        let instruction = instruction.trim().to_owned();
        if instruction.is_empty() {
            return Err("the instruction is empty".to_owned());
        }
        let routine = self.routine(routine_id).await?;
        self.write_routine(&routine, |d| d.instruction = instruction.clone())
            .await?;
        self.log_routine(format!(
            "routine #{routine_id} `{}` instruction changed",
            routine.name
        ))
        .await;
        Ok(format!(
            "routine {routine_id} `{}` instruction updated. It has NOT run yet: the next scheduled run uses it; to try it now call ROUTINE_RUN {routine_id}",
            routine.name
        ))
    }

    /// Save `routine` with one change applied; alert choices stay as set.
    async fn write_routine(
        &self,
        routine: &task_rs::RoutineRow,
        change: impl FnOnce(&mut task_rs::RoutineDraft),
    ) -> Result<(), String> {
        let mut draft = task_rs::RoutineDraft::from(routine);
        change(&mut draft);
        self.store
            .update_routine(routine.id, &draft)
            .await
            .map_err(|e| e.to_string())?;
        crate::app::events::publish(crate::app::events::EventKind::Cron);
        Ok(())
    }

    async fn delete_routine(&self, routine_id: i64) -> BoardResult {
        let routine = self.routine(routine_id).await?;
        self.store
            .remove_routine(routine_id)
            .await
            .map_err(|e| e.to_string())?;
        super::routine_run::forget_folder(routine_id);
        crate::app::events::publish(crate::app::events::EventKind::Cron);
        self.log_routine(format!("deleted routine #{routine_id} `{}`", routine.name))
            .await;
        Ok(format!("routine {routine_id} `{}` deleted", routine.name))
    }

    async fn log_routine(&self, message: String) {
        if let Err(e) = self.store.record_activity("routine", &message).await {
            tracing::warn!(error = %e, "activity log write failed");
        }
    }
}

/// Routines are owner-only (same rule as `/api/routines`).
/// Projects, cards and routines with their ids (`BOARD_LIST`). Read-only:
/// also what an unattended routine run reads the board with.
pub async fn board_summary(store: &crate::infra::postgres::Store) -> Result<String, String> {
    let workspaces = store.list_workspaces().await.map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    for ws in &workspaces {
        for project in store
            .list_projects(ws.id)
            .await
            .map_err(|e| e.to_string())?
        {
            lines.push(format!(
                "project {} `{}` (workspace {})",
                project.id, project.name, ws.id
            ));
        }
    }
    for card in store.list(None).await.map_err(|e| e.to_string())? {
        lines.push(card_line(&card));
    }
    let routines = store.list_routines().await.map_err(|e| e.to_string())?;
    if !routines.is_empty() {
        lines.push(ROUTINES_HEADER.to_owned());
    }
    lines.extend(routines.iter().map(routine_line));
    Ok(lines.join("\n"))
}

async fn routine_row(
    store: &crate::infra::postgres::Store,
    routine_id: i64,
) -> Result<task_rs::RoutineRow, String> {
    store
        .get_routine(routine_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            format!(
                "no such routine {routine_id} (routine ids differ from card ids — see BOARD_LIST)"
            )
        })
}

/// One routine in full: settings, instruction, latest runs (`ROUTINE_SHOW`).
pub async fn routine_detail(store: &crate::infra::postgres::Store, routine_id: i64) -> BoardResult {
    let r = routine_row(store, routine_id).await?;
    let (runs, total) = store
        .routine_runs_page(routine_id, SHOW_RUNS_MAX, 0)
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = vec![
        routine_line(&r),
        format!("kind: {}", r.kind.as_str()),
        format!("output goes to: {}", routine_delivery(&r)),
        format!("instruction: {}", r.instruction),
    ];
    if runs.is_empty() {
        lines.push(NO_RUNS.to_owned());
    } else {
        lines.push(format!("runs: {total} total, newest first"));
    }
    for run in &runs {
        lines.push(format!(
            "- run {} at {} ({}): {}\n  output: {}",
            run.id,
            run.started_at,
            run.trigger,
            run_status(run.ok),
            output_preview(&run.output)
        ));
    }
    Ok(lines.join("\n"))
}

fn require_owner(role: Role) -> Result<(), String> {
    if role == Role::Owner {
        Ok(())
    } else {
        Err(FORBIDDEN_ROUTINE.to_string())
    }
}
