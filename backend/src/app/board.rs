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
}

impl BoardService {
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

const FORBIDDEN: &str = "forbidden: editor role required";
const CRON_HINT: &str = " (5-field cron, UTC, e.g. 0 */5 * * * for every 5 hours)";
const NO_CARDS_MATCH: &str = "no cards match ";
const NO_AGENT: &str = "no-agent";
const NO_IMAGE: &str = "no-image";
const FORBIDDEN_ROUTINE: &str = "forbidden: owner role required to manage routines";
const NO_ROUTINE_AGENT: &str = "default";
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
    if agent.is_empty() { NO_ROUTINE_AGENT } else { agent }
}

fn routine_line(r: &task_rs::RoutineRow) -> String {
    let agent = routine_agent_label(&r.agent);
    let state = if r.enabled { "enabled" } else { "disabled" };
    format!(
        "routine {} `{}` (cron `{}` UTC, agent {}, {})",
        r.id, r.name, r.cron, agent, state
    )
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
        match req.op {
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
                let synced = self.sync_routine_agent(role, card_id, &agent).await?;
                Ok(format!("agent {agent} assigned to card {card_id}{synced}"))
            }
            BoardOp::SetRoutineAgent { routine_id, agent } => {
                require_owner(role)?;
                self.set_routine_agent(routine_id, &agent).await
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
            BoardOp::SetRoutine { card_id, cron } => {
                require_owner(role)?;
                self.set_routine(card_id, &cron).await
            }
            BoardOp::ClearRoutine { card_id } => {
                require_owner(role)?;
                self.clear_routine(card_id).await
            }
            BoardOp::RunCard { card_id } => {
                let record = super::card_run::run_card(
                    &self.app,
                    self.engine.clone(),
                    self.engines.as_deref(),
                    card_id,
                    task_rs::TRIGGER_MANUAL,
                    self.wt.as_deref(),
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
                if let BoardOp::Summary = req.op {
                    return self.summary().await;
                }
                let BoardOp::FindCards { query } = &req.op else {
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

    /// Compact task snapshot: identity, state, description and the recent
    /// comment thread. Read-only — any role may read, so no editor check.
    async fn card_context(&self, card_id: i64) -> Option<String> {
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
        let workspaces = self
            .store
            .list_workspaces()
            .await
            .map_err(|e| e.to_string())?;
        let mut lines = Vec::new();
        for ws in &workspaces {
            for project in self
                .store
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
        for card in self.store.list(None).await.map_err(|e| e.to_string())? {
            lines.push(card_line(&card));
        }
        for routine in self
            .store
            .list_routines()
            .await
            .map_err(|e| e.to_string())?
        {
            lines.push(routine_line(&routine));
        }
        Ok(lines.join("\n"))
    }

    async fn card(&self, card_id: i64) -> Result<task_rs::CardRow, String> {
        self.store
            .get(card_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no card {card_id}"))
    }

    /// The routine built from a card: matched by name == card title.
    async fn routine_for(&self, title: &str) -> Result<Option<task_rs::RoutineRow>, String> {
        Ok(self
            .store
            .list_routines()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|r| r.name == title))
    }

    /// Create the card's routine, or update its cron/agent/instruction when
    /// one with the card's title already exists.
    async fn set_routine(&self, card_id: i64, cron: &str) -> BoardResult {
        let cron = cron.trim();
        crate::domain::valueobject::cron::Cron::parse(cron)
            .map_err(|e| format!("{e}{CRON_HINT}"))?;
        let card = self.card(card_id).await?;
        let instruction = if card.description.trim().is_empty() {
            card.title.clone()
        } else {
            card.description.clone()
        };
        let draft = task_rs::RoutineDraft {
            name: card.title.clone(),
            cron: cron.to_owned(),
            agent: card.agent_name.clone().unwrap_or_default(),
            instruction,
            enabled: true,
            discord_notify: true,
            discord_mention: String::new(),
        };
        let (id, verb) = match self.routine_for(&card.title).await? {
            Some(existing) => {
                // Re-scheduling from the card keeps the alert choices made on the routine.
                let draft = task_rs::RoutineDraft {
                    enabled: existing.enabled,
                    discord_notify: existing.discord_notify,
                    discord_mention: existing.discord_mention.clone(),
                    ..draft.clone()
                };
                self.store
                    .update_routine(existing.id, &draft)
                    .await
                    .map_err(|e| e.to_string())?;
                (existing.id, "updated")
            }
            None => (
                self.store
                    .add_routine(&draft)
                    .await
                    .map_err(|e| e.to_string())?,
                "created",
            ),
        };
        crate::app::events::publish(crate::app::events::EventKind::Cron);
        self.log_routine(format!(
            "{verb} routine \"{}\" from card {card_id}",
            draft.name
        ))
        .await;
        let agent = if draft.agent.is_empty() {
            NO_ROUTINE_AGENT
        } else {
            draft.agent.as_str()
        };
        Ok(format!(
            "routine {id} `{}` {verb} from card {card_id}: `{cron}` (UTC), runs agent {agent}; listed on the routines page",
            draft.name
        ))
    }

    /// After CARD_AGENT: the routine built from the card (same name) runs
    /// its own copy of the agent, so move it along. Owner only — for other
    /// roles the routine is left as is and the reply says so.
    async fn sync_routine_agent(
        &self,
        role: Role,
        card_id: i64,
        agent: &str,
    ) -> Result<String, String> {
        let card = self.card(card_id).await?;
        let Some(routine) = self.routine_for(&card.title).await? else {
            return Ok(String::new());
        };
        if routine.agent == agent {
            return Ok(String::new());
        }
        if role != Role::Owner {
            return Ok(format!(
                "; routine {} still runs agent {} (owner role required to change it)",
                routine.id,
                routine_agent_label(&routine.agent)
            ));
        }
        self.write_routine_agent(&routine, agent).await?;
        Ok(format!(
            "; routine {} `{}` now runs agent {agent} too",
            routine.id, routine.name
        ))
    }

    async fn set_routine_agent(&self, routine_id: i64, agent: &str) -> BoardResult {
        let routine = self
            .store
            .get_routine(routine_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no such routine {routine_id} (routine ids differ from card ids — see BOARD_LIST)"))?;
        self.write_routine_agent(&routine, agent).await?;
        Ok(format!(
            "routine {routine_id} `{}` now runs agent {agent}",
            routine.name
        ))
    }

    async fn write_routine_agent(
        &self,
        routine: &task_rs::RoutineRow,
        agent: &str,
    ) -> Result<(), String> {
        let draft = task_rs::RoutineDraft {
            name: routine.name.clone(),
            cron: routine.cron.clone(),
            agent: agent.to_owned(),
            instruction: routine.instruction.clone(),
            enabled: routine.enabled,
            discord_notify: routine.discord_notify,
            discord_mention: routine.discord_mention.clone(),
        };
        self.store
            .update_routine(routine.id, &draft)
            .await
            .map_err(|e| e.to_string())?;
        crate::app::events::publish(crate::app::events::EventKind::Cron);
        self.log_routine(format!(
            "routine #{} `{}` agent set to {agent}",
            routine.id, routine.name
        ))
        .await;
        Ok(())
    }

    async fn clear_routine(&self, card_id: i64) -> BoardResult {
        let card = self.card(card_id).await?;
        let Some(routine) = self.routine_for(&card.title).await? else {
            return Ok(format!(
                "card {card_id} `{}` has no routine (none named after it)",
                card.title
            ));
        };
        self.store
            .remove_routine(routine.id)
            .await
            .map_err(|e| e.to_string())?;
        crate::app::events::publish(crate::app::events::EventKind::Cron);
        self.log_routine(format!(
            "deleted routine #{} from card {card_id}",
            routine.id
        ))
        .await;
        Ok(format!(
            "routine {} `{}` deleted (card {card_id} stays)",
            routine.id, routine.name
        ))
    }

    async fn log_routine(&self, message: String) {
        if let Err(e) = self.store.record_activity("routine", &message).await {
            tracing::warn!(error = %e, "activity log write failed");
        }
    }
}

/// Routines are owner-only (same rule as `/api/routines`).
fn require_owner(role: Role) -> Result<(), String> {
    if role == Role::Owner {
        Ok(())
    } else {
        Err(FORBIDDEN_ROUTINE.to_string())
    }
}
