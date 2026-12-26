//! Postgres adapter for what the Experience page reads back from
//! `run_records` and `approval_requests` (no table of its own).

use task_rs::{AgentStatRow, ApprovalCountRow, ApprovalSource, ApprovalStatus, RuleUseRow, RunEnd, RunOutcomeRow, RunTailRow, StoreError};

use super::Store;

impl Store {
    /// One row per agent + model over the last `days`, busiest model first.
    pub async fn agent_stats(
        &self,
        days: i32,
        project_id: Option<i64>,
    ) -> Result<Vec<AgentStatRow>, StoreError> {
        let faults = RunEnd::fault_kinds();
        let rows = sqlx::query_as!(
            AgentStatRow,
            r#"SELECT r.agent AS "agent!", r.model AS "model!",
                      count(*) AS "runs!",
                      count(*) FILTER (WHERE r.ok) AS "ok!",
                      count(*) FILTER (WHERE NOT r.ok AND r.end_kind = ANY($3)) AS "failed!",
                      count(*) FILTER (WHERE r.end_kind = $4) AS "parked!",
                      count(*) FILTER (WHERE r.end_kind = $5) AS "cancelled!",
                      count(*) FILTER (WHERE NOT r.ok AND r.end_kind <> ALL($3)
                                       AND r.end_kind NOT IN ($4, $5)) AS "other!",
                      (avg(r.rounds) FILTER (WHERE r.rounds > 0))::float8 AS avg_rounds,
                      (avg(extract(epoch FROM r.finished_at - r.started_at))
                          FILTER (WHERE r.finished_at > r.started_at))::float8 AS avg_secs,
                      max(r.finished_at) AS last_run
               FROM run_records r JOIN task_cards c ON c.id = r.card_id
               WHERE r.started_at >= now() - make_interval(days => $1)
                 AND ($2::bigint IS NULL OR c.project_id = $2)
                 AND r.agent <> ''
               GROUP BY r.agent, r.model
               ORDER BY r.agent, count(*) DESC, r.model"#,
            days,
            project_id,
            &faults,
            RunEnd::Approval.as_str(),
            RunEnd::Cancelled.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// The newest `limit` runs that count for or against their agent,
    /// oldest first.
    pub async fn run_outcomes(&self, limit: i64) -> Result<Vec<RunOutcomeRow>, StoreError> {
        let faults = RunEnd::fault_kinds();
        let rows = sqlx::query_as!(
            RunOutcomeRow,
            r#"SELECT agent AS "agent!", model AS "model!", ok AS "ok!" FROM (
                   SELECT id, agent, model, ok FROM run_records
                   WHERE agent <> '' AND (ok OR end_kind = ANY($1))
                   ORDER BY id DESC LIMIT $2
               ) newest ORDER BY id"#,
            &faults,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// How often each agent's card runs stopped to ask, and were refused.
    pub async fn approval_counts(&self, days: i32) -> Result<Vec<ApprovalCountRow>, StoreError> {
        let rows = sqlx::query_as!(
            ApprovalCountRow,
            r#"SELECT agent AS "agent!", count(*) AS "asked!",
                      count(*) FILTER (WHERE status = $3) AS "denied!"
               FROM approval_requests
               WHERE source = $2 AND agent IS NOT NULL
                 AND created_at >= now() - make_interval(days => $1)
               GROUP BY agent"#,
            days,
            ApprovalSource::Card.as_str(),
            ApprovalStatus::Denied.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Rules a person allowed once at least `min` times for the same agent
    /// in the last `days`, with the newest call each was allowed for.
    pub async fn allowed_rule_uses(
        &self,
        days: i32,
        min: i64,
    ) -> Result<Vec<RuleUseRow>, StoreError> {
        let rows = sqlx::query_as!(
            RuleUseRow,
            r#"SELECT agent AS "agent!", suggested_rule AS "rule!", count(*) AS "times!",
                      (array_agg(tool ORDER BY id DESC))[1] AS "tool!",
                      (array_agg(subject ORDER BY id DESC))[1] AS "subject!"
               FROM approval_requests
               WHERE status = $3 AND agent IS NOT NULL AND suggested_rule IS NOT NULL
                 AND created_at >= now() - make_interval(days => $1)
               GROUP BY agent, suggested_rule
               HAVING count(*) >= $2
               ORDER BY count(*) DESC, agent, suggested_rule"#,
            days,
            min,
            ApprovalStatus::Allowed.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Runs with this trigger that began in the last 24 hours.
    pub async fn runs_today(&self, trigger: &str) -> Result<i64, StoreError> {
        let row = sqlx::query!(
            r#"SELECT count(*) AS "n!" FROM run_records
               WHERE "trigger" = $1 AND started_at >= now() - interval '1 day'"#,
            trigger
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(row.n)
    }

    /// The newest runs with this trigger, newest first.
    pub async fn latest_runs(
        &self,
        trigger: &str,
        limit: i64,
    ) -> Result<Vec<RunTailRow>, StoreError> {
        let rows = sqlx::query_as!(
            RunTailRow,
            r#"SELECT end_kind, COALESCE(finished_at, started_at) AS "ended_at!"
               FROM run_records WHERE "trigger" = $1 ORDER BY id DESC LIMIT $2"#,
            trigger,
            limit
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}
