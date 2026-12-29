//! Scored tasks: after a card's run a judge agent scores the work; below the
//! pass score the agent gets the feedback and runs again, up to the type's
//! rounds. A scored card ends in review, passed or not — a person has the
//! last word. The judge works in the card's own files with its own rules,
//! but changes nothing and never waits for an approval.

use std::sync::Arc;

use task_rs::store::CardRow;
use task_rs::{CardLoop, LoopScoreRow, LoopStep, Score, read_score};

use super::card_run::{
    RUN_EVENT_NOTE, RunCtx, RunMode, RunRecord, RunStatus, WorkTree, execute, execute_work,
    log_person, select_mode, task_body,
};
use super::task::TaskApp;
use crate::domain::CancelFlag;
use crate::port::outbound::{Inference, ModelEngines};

/// A judge that forgets the score line is asked this often in all.
const JUDGE_TRIES: usize = 2;
pub const RUN_EVENT_SCORE: &str = "score";
pub const NOTE_NOT_SCORED: &str = "the work could not be scored: ";
const NO_SCORE_LINE: &str = "the judge gave no score line";
const JUDGE_STOPPED: &str = "stopped by a person";
const JUDGE_ASKS: &str = "the judge's rules ask before it may look at the work";

/// The card's loop for one round, read when the round starts.
pub(super) struct Plan {
    setting: CardLoop,
    last: Option<LoopScoreRow>,
}

/// What a finished run means for its card.
pub(super) enum Landing {
    /// Not a scored card, or the run itself did not succeed.
    Plain,
    /// Scored too low with rounds left: the card keeps running.
    Again,
    /// The loop is over: the card goes to review with this note.
    Review { passed: bool, note: String },
}

/// What a judge needs to run.
pub(super) struct JudgeTools<'a> {
    pub app: &'a TaskApp,
    pub engine: Option<&'a Arc<dyn Inference>>,
    pub engines: Option<&'a dyn ModelEngines>,
    pub wt: Option<&'a WorkTree>,
    pub cancel: &'a CancelFlag,
}

impl Plan {
    /// `None` for a card without a loop type.
    pub async fn load(app: &TaskApp, card_id: i64) -> Option<Self> {
        let setting = match app.store.card_loop(card_id).await {
            Ok(setting) => setting?,
            Err(e) => {
                tracing::warn!(card_id, error = %e, "loop setting not read");
                return None;
            }
        };
        let last = app.store.loop_scores(card_id, 1).await.unwrap_or_default();
        Some(Self {
            setting,
            last: last.into_iter().next(),
        })
    }

    /// What the worker is told after its task.
    pub fn brief(&self) -> String {
        self.setting.brief(self.last.as_ref())
    }

    /// Score the finished run `record` of `card` and keep the score.
    pub async fn land(
        &self,
        tools: &JudgeTools<'_>,
        card: &CardRow,
        record: &RunRecord,
    ) -> Landing {
        if record.status != RunStatus::Ok {
            return Landing::Plain;
        }
        let kind = &self.setting.kind;
        let judge = kind
            .judge
            .clone()
            .unwrap_or_else(|| record.agent.clone());
        let (round, max) = (self.setting.round(), kind.max_rounds);
        let note = format!("round {round} of {max}: {judge} scores the work");
        log_person(tools.app, card.id, RUN_EVENT_NOTE, &note).await;
        let scored = match self.ask(tools, card, record, &judge).await {
            Ok(scored) => scored,
            Err(why) => {
                let note = format!("{NOTE_NOT_SCORED}{why}");
                log_person(tools.app, card.id, RUN_EVENT_SCORE, &note).await;
                return Landing::Review {
                    passed: false,
                    note,
                };
            }
        };
        let step = self.setting.step(scored.score);
        let row = LoopScoreRow {
            id: 0,
            card_id: card.id,
            round,
            score: scored.score,
            pass_score: kind.pass_score,
            judge,
            feedback: scored.feedback,
            created_at: chrono::Utc::now(),
        };
        let behind = match step {
            LoopStep::Again => round,
            LoopStep::Passed | LoopStep::OutOfRounds => 0,
        };
        let kept = tools.app.store.add_loop_score(&row, behind).await;
        let head = format!(
            "{}/{} (needs {}), round {round} of {max}",
            row.score,
            task_rs::score_loop::SCORE_MAX,
            row.pass_score
        );
        let note = format!("{head}\n{}", row.feedback);
        log_person(tools.app, card.id, RUN_EVENT_SCORE, &note).await;
        // a round that was not counted would run again without an end
        if let Err(e) = kept {
            return Landing::Review {
                passed: step == LoopStep::Passed,
                note: format!("{head}; the loop stopped, the score was not stored: {e}"),
            };
        }
        match step {
            LoopStep::Passed => Landing::Review { passed: true, note },
            LoopStep::OutOfRounds => Landing::Review {
                passed: false,
                note: format!("not passed: {note}"),
            },
            LoopStep::Again if tools.cancel.is_cancelled() => Landing::Review {
                passed: false,
                note: format!("{JUDGE_STOPPED}: {note}"),
            },
            LoopStep::Again => Landing::Again,
        }
    }

    async fn ask(
        &self,
        tools: &JudgeTools<'_>,
        card: &CardRow,
        record: &RunRecord,
        judge: &str,
    ) -> Result<Score, String> {
        let cfg = tools
            .app
            .agents
            .by_name(judge)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("there is no agent {judge}"))?;
        let summary = record.output.as_deref().unwrap_or_default();
        // the judge's copy of the card: no approvals of the worker's calls
        let asked = CardRow {
            agent_name: Some(judge.to_owned()),
            agent_state: None,
            title: format!("score: {}", card.title),
            description: self
                .setting
                .judge_task(&task_body(card), &record.agent, summary),
            ..card.clone()
        };
        for _ in 0..JUDGE_TRIES {
            if tools.cancel.is_cancelled() {
                return Err(JUDGE_STOPPED.to_owned());
            }
            let ctx = RunCtx::judge(tools.cancel);
            let mode = select_mode(tools.wt.is_some(), &asked, Some(&cfg));
            let reply = match (mode, tools.wt) {
                (RunMode::Work(run), Some(wt)) => {
                    execute_work(tools.app, tools.engine, tools.engines, &asked, wt, run, &ctx)
                        .await
                }
                _ => execute(tools.app, tools.engine, tools.engines, &asked, &ctx).await,
            };
            let text = reply.output.unwrap_or_default();
            match reply.status {
                RunStatus::Ok => {
                    if let Some(score) = read_score(&text) {
                        return Ok(score);
                    }
                }
                RunStatus::NeedsApproval => return Err(JUDGE_ASKS.to_owned()),
                RunStatus::Failed => return Err(text),
            }
        }
        Err(NO_SCORE_LINE.to_owned())
    }
}
