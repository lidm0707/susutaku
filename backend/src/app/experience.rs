//! Experience: what the card runs so far say about the agents, and what
//! follows from it — which model or rule to suggest and which waiting card
//! to take next. The numbers come from `modelless` (`belief`, `drive`).

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use modelless::belief::Belief;
use modelless::drive::{CardFacts, Drive, Urgency, rank};
use serde::Serialize;
use task_rs::store::CardRow;
use task_rs::{
    AgentConfigRow, AgentStatRow, Decision, MODEL_SUGGEST_CHANCE, MODEL_SUGGEST_MIN_EVIDENCE,
    OUTCOMES_MAX, PermRequest, PermTool, RULE_SUGGEST_DAYS, RULE_SUGGEST_MIN, Rule, RuleUseRow,
    StoreError,
};

use super::task::TaskApp;
use crate::domain::PendingCall;
use crate::infra::settings::autopilot;

const DEADLINE_FORMAT: &str = "%Y-%m-%d";
const SECS_PER_DAY: f32 = 86_400.0;
pub const NOTE_NO_SUGGESTION: &str = "this rule is not suggested for this agent (any more)";

/// One agent with one model: what happened and what to expect.
#[derive(Debug, Clone, Serialize)]
pub struct AgentExperience {
    #[serde(flatten)]
    pub stat: AgentStatRow,
    /// Chance that its next run succeeds (0.5 before any run), newer runs
    /// counting more; over all its runs, not only the days asked for.
    pub expected: f32,
    /// How many runs' worth of evidence `expected` stands on.
    pub evidence: f32,
    /// Approvals the agent's card runs asked for, and how many were denied
    /// (per agent: the same on each of its models).
    pub asked: i64,
    pub denied: i64,
}

type Arm = (String, String);

/// The belief about every agent + model that ever finished a run.
async fn beliefs(app: &TaskApp) -> Result<HashMap<Arm, Belief>, StoreError> {
    let mut runs: HashMap<Arm, Vec<bool>> = HashMap::new();
    for run in app.store.run_outcomes(OUTCOMES_MAX).await? {
        runs.entry((run.agent, run.model)).or_default().push(run.ok);
    }
    Ok(runs
        .into_iter()
        .map(|(arm, oks)| (arm, Belief::of(oks)))
        .collect())
}

pub async fn agents(
    app: &TaskApp,
    days: i32,
    project_id: Option<i64>,
) -> Result<Vec<AgentExperience>, StoreError> {
    let beliefs = beliefs(app).await?;
    let approvals = app.store.approval_counts(days).await?;
    let stats = app.store.agent_stats(days, project_id).await?;
    Ok(stats
        .into_iter()
        .map(|stat| {
            let arm = (stat.agent.clone(), stat.model.clone());
            let belief = beliefs.get(&arm).copied().unwrap_or_default();
            let asked = approvals.iter().find(|a| a.agent == stat.agent);
            AgentExperience {
                expected: belief.expected(),
                evidence: belief.evidence(),
                asked: asked.map_or(0, |a| a.asked),
                denied: asked.map_or(0, |a| a.denied),
                stat,
            }
        })
        .collect())
}

/// A model that did clearly better than the one the agent has now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelSuggestion {
    pub agent: String,
    pub current: String,
    pub current_expected: f32,
    pub suggested: String,
    pub suggested_expected: f32,
    /// Chance that the suggested model really is the better one.
    pub chance: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Suggestions {
    pub models: Vec<ModelSuggestion>,
    pub rules: Vec<RuleUseRow>,
}

/// The best other model of `agent`, when it beats the current one clearly
/// and both have enough runs behind them. Pure: the agent's id seeds the
/// comparison, so the same history gives the same suggestion.
pub fn suggest_model(agent: &AgentConfigRow, beliefs: &HashMap<Arm, Belief>) -> Option<ModelSuggestion> {
    let current = agent.model.trim();
    let enough = |b: &&Belief| b.evidence() >= MODEL_SUGGEST_MIN_EVIDENCE;
    let mine = beliefs
        .get(&(agent.name.clone(), current.to_owned()))
        .filter(enough)?;
    let seed = agent.id.unsigned_abs();
    beliefs
        .iter()
        .filter(|((name, model), _)| name == &agent.name && model != current && !model.is_empty())
        .filter(|(_, belief)| enough(belief))
        .map(|((_, model), belief)| (model, belief, belief.beats(mine, seed)))
        .filter(|(_, _, chance)| *chance >= MODEL_SUGGEST_CHANCE)
        .max_by(|a, b| a.2.total_cmp(&b.2).then_with(|| b.0.cmp(a.0)))
        .map(|(model, belief, chance)| ModelSuggestion {
            agent: agent.name.clone(),
            current: current.to_owned(),
            current_expected: mine.expected(),
            suggested: model.clone(),
            suggested_expected: belief.expected(),
            chance,
        })
}

/// Whether adding `used.rule` would change anything for the agent: the rule
/// reads, and the call it was allowed for still stops to ask.
fn still_asks(agent: &AgentConfigRow, used: &RuleUseRow) -> bool {
    let (Ok(rule), Some(tool)) = (Rule::parse(&used.rule), PermTool::parse(&used.tool)) else {
        return false;
    };
    let policy = agent.permissions();
    let verdict = policy.decide(&PermRequest {
        tool,
        subject: &used.subject,
        unattended: true,
    });
    verdict.decision == Decision::Ask && !policy.allow.contains(&rule)
}

pub async fn suggestions(app: &TaskApp) -> Result<Suggestions, StoreError> {
    let agents = app.agents.list().await?;
    let beliefs = beliefs(app).await?;
    let used = app
        .store
        .allowed_rule_uses(RULE_SUGGEST_DAYS, RULE_SUGGEST_MIN)
        .await?;
    let by_name = |name: &str| agents.iter().find(|a| a.name == name);
    Ok(Suggestions {
        models: agents
            .iter()
            .filter_map(|agent| suggest_model(agent, &beliefs))
            .collect(),
        rules: used
            .into_iter()
            .filter(|u| by_name(&u.agent).is_some_and(|agent| still_asks(agent, u)))
            .collect(),
    })
}

/// Add a suggested rule to the agent's allow rules. Only a rule that is
/// suggested right now is taken, and it goes through the same check as an
/// "always allow" answer: it must cover the call it was allowed for.
pub async fn apply_rule(app: &TaskApp, agent: &str, rule: &str) -> Result<(), String> {
    let all = suggestions(app).await.map_err(|e| e.to_string())?;
    let used = all
        .rules
        .into_iter()
        .find(|u| u.agent == agent && u.rule == rule)
        .ok_or(NOTE_NO_SUGGESTION)?;
    let call = PendingCall {
        tool: used.tool,
        subject: used.subject,
        reason: String::new(),
        why: String::new(),
        suggested_rule: Some(used.rule.clone()),
        agent: Some(used.agent),
    };
    super::approval::save_allow_rule(&app.agents, &call, &used.rule).await
}

/// What one drive added to a card's score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrivePull {
    pub drive: &'static str,
    pub pull: f32,
}

/// A waiting card and why it stands where it does.
#[derive(Debug, Clone, Serialize)]
pub struct NextCard {
    pub card_id: i64,
    pub project_id: Option<i64>,
    pub title: String,
    /// The pinned agent; a card without one is a person's.
    pub agent: Option<String>,
    /// 0..1, higher = sooner.
    pub score: f32,
    pub pulls: Vec<DrivePull>,
    /// Autopilot may take it: an agent is pinned.
    pub runnable: bool,
}

fn urgency(priority: &str) -> Urgency {
    match priority {
        task_rs::PRIORITY_LOW => Urgency::Low,
        task_rs::PRIORITY_HIGH => Urgency::High,
        task_rs::PRIORITY_CRITICAL => Urgency::Critical,
        _ => Urgency::Normal,
    }
}

/// Days from `now` to the end of the deadline's day; `None` when the card
/// has no deadline or it cannot be read.
pub fn days_left(deadline: Option<&str>, now: DateTime<Utc>) -> Option<f32> {
    let day = NaiveDate::parse_from_str(deadline?.trim(), DEADLINE_FORMAT).ok()?;
    let due = day.succ_opt()?.and_hms_opt(0, 0, 0)?.and_utc();
    Some((due - now).num_seconds() as f32 / SECS_PER_DAY)
}

/// The todo cards no run holds, best first.
pub async fn next_cards(
    app: &TaskApp,
    project_id: Option<i64>,
    limit: usize,
) -> Result<Vec<NextCard>, StoreError> {
    let cards = app.cards.list(project_id).await?;
    let agents = app.agents.list().await?;
    let beliefs = beliefs(app).await?;
    let now = Utc::now();
    let expected = |card: &CardRow| {
        let name = card.agent_name.as_deref()?;
        let model = agents.iter().find(|a| a.name == name)?.model.trim();
        let belief = beliefs.get(&(name.to_owned(), model.to_owned()))?;
        Some(belief.expected())
    };
    let waiting: Vec<&CardRow> = cards
        .iter()
        .filter(|c| c.column_id == task_rs::COLUMN_TODO && !c.run_status().is_in_flight())
        .collect();
    let facts: Vec<(i64, CardFacts)> = waiting
        .iter()
        .map(|card| {
            let facts = CardFacts {
                urgency: urgency(&card.priority),
                days_left: days_left(card.deadline.as_deref(), now),
                position: card.position.max(0).unsigned_abs(),
                expected: expected(card).unwrap_or(modelless::drive::EXPECTED_UNKNOWN),
            };
            (card.id, facts)
        })
        .collect();
    let by_id = |id: i64| waiting.iter().find(|c| c.id == id);
    Ok(rank(&facts)
        .into_iter()
        .filter_map(|(id, scored)| {
            let card = by_id(id)?;
            Some(NextCard {
                card_id: id,
                project_id: card.project_id,
                title: card.title.clone(),
                agent: card.agent_name.clone(),
                score: scored.score,
                pulls: Drive::ALL
                    .iter()
                    .zip(scored.pulls)
                    .map(|(drive, pull)| DrivePull {
                        drive: drive.name(),
                        pull,
                    })
                    .collect(),
                runnable: card.agent_name.is_some(),
            })
        })
        .take(limit)
        .collect())
}

/// Until when autopilot starts no card because its newest runs failed
/// (`task_rs::autopilot_resumes`); `None` when it is not paused.
pub async fn autopilot_paused_until(app: &TaskApp) -> Option<DateTime<Utc>> {
    let newest = app
        .store
        .latest_runs(task_rs::TRIGGER_AUTOPILOT, task_rs::AUTOPILOT_FAILS_MAX as i64)
        .await
        .ok()?;
    task_rs::autopilot_resumes(&newest, autopilot::saved_at()).filter(|until| *until > Utc::now())
}

/// The card autopilot starts now, if any: it is on, no card run is live,
/// it is not paused after failed runs, today's budget is not used up, and
/// a card with a pinned agent waits.
pub async fn autopilot_pick(app: &TaskApp) -> Option<i64> {
    let setting = autopilot::get();
    if !setting.enabled {
        return None;
    }
    if !app.store.running_cards().await.ok()?.is_empty() {
        return None;
    }
    if autopilot_paused_until(app).await.is_some() {
        return None;
    }
    let today = app.store.runs_today(task_rs::TRIGGER_AUTOPILOT).await.ok()?;
    if today >= i64::from(setting.max_per_day) {
        return None;
    }
    let next = next_cards(app, None, usize::MAX).await.ok()?;
    next.into_iter().find(|c| c.runnable).map(|c| c.card_id)
}
