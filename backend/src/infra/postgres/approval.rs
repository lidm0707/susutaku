//! Postgres adapter for the `approval_requests` table.

use task_rs::{ApprovalNew, ApprovalRow, ApprovalSource, ApprovalStatus, StoreError};

use super::Store;

impl Store {
    /// Store one request; `resume` is the text a routine run continues from.
    pub async fn add_approval(
        &self,
        a: &ApprovalNew,
        resume: Option<&str>,
    ) -> Result<i64, StoreError> {
        let rec = sqlx::query!(
            r#"INSERT INTO approval_requests
                   (source, card_id, routine_id, agent, tool, subject, why, reason, suggested_rule,
                    status, resume)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id AS "id!""#,
            a.source.as_str(),
            a.card_id,
            a.routine_id,
            a.agent,
            a.tool,
            a.subject,
            a.why,
            a.reason,
            a.suggested_rule,
            ApprovalStatus::Pending.as_str(),
            resume,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(rec.id)
    }

    pub async fn approval(&self, id: i64) -> Result<Option<ApprovalRow>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT id, source, card_id, routine_id, agent, tool, subject, why, reason,
                      suggested_rule, status, resume,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(answered_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS answered_at
               FROM approval_requests WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|r| {
            Some(ApprovalRow {
                id: r.id,
                source: ApprovalSource::parse(&r.source)?,
                card_id: r.card_id,
                routine_id: r.routine_id,
                agent: r.agent,
                tool: r.tool,
                subject: r.subject,
                why: r.why,
                reason: r.reason,
                suggested_rule: r.suggested_rule,
                status: ApprovalStatus::parse(&r.status)?,
                resume: r.resume,
                created_at: r.created_at,
                answered_at: r.answered_at,
            })
        }))
    }

    /// One page of requests, newest first, plus the total that matches.
    pub async fn approvals_page(
        &self,
        status: Option<ApprovalStatus>,
        source: Option<ApprovalSource>,
        limit: i64,
        offset: i64,
    ) -> Result<(Vec<ApprovalRow>, i64), StoreError> {
        let status = status.map(ApprovalStatus::as_str);
        let source = source.map(ApprovalSource::as_str);
        let total = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!" FROM approval_requests
               WHERE ($1::text IS NULL OR status = $1)
                 AND ($2::text IS NULL OR source = $2)"#,
            status,
            source
        )
        .fetch_one(&self.pool)
        .await?;
        let rows = sqlx::query!(
            r#"SELECT id, source, card_id, routine_id, agent, tool, subject, why, reason,
                      suggested_rule, status, resume,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(answered_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS answered_at
               FROM approval_requests
               WHERE ($1::text IS NULL OR status = $1)
                 AND ($2::text IS NULL OR source = $2)
               ORDER BY id DESC LIMIT $3 OFFSET $4"#,
            status,
            source,
            limit,
            offset
        )
        .fetch_all(&self.pool)
        .await?;
        let page = rows
            .into_iter()
            .filter_map(|r| {
                Some(ApprovalRow {
                    id: r.id,
                    source: ApprovalSource::parse(&r.source)?,
                    card_id: r.card_id,
                    routine_id: r.routine_id,
                    agent: r.agent,
                    tool: r.tool,
                    subject: r.subject,
                    why: r.why,
                    reason: r.reason,
                    suggested_rule: r.suggested_rule,
                    status: ApprovalStatus::parse(&r.status)?,
                    resume: r.resume,
                    created_at: r.created_at,
                    answered_at: r.answered_at,
                })
            })
            .collect();
        Ok((page, total))
    }

    /// How many requests are waiting.
    pub async fn waiting_approvals(&self) -> Result<i64, StoreError> {
        sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!" FROM approval_requests WHERE status = $1"#,
            ApprovalStatus::Pending.as_str()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Into::into)
    }

    /// The request a routine's run is parked on, if any.
    pub async fn routine_waiting_approval(
        &self,
        routine_id: i64,
    ) -> Result<Option<ApprovalRow>, StoreError> {
        self.waiting_for(None, Some(routine_id)).await
    }

    /// The request a card's run is parked on, if any.
    pub async fn card_waiting_approval(
        &self,
        card_id: i64,
    ) -> Result<Option<ApprovalRow>, StoreError> {
        self.waiting_for(Some(card_id), None).await
    }

    async fn waiting_for(
        &self,
        card_id: Option<i64>,
        routine_id: Option<i64>,
    ) -> Result<Option<ApprovalRow>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT id, source, card_id, routine_id, agent, tool, subject, why, reason,
                      suggested_rule, status, resume,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      to_char(answered_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS answered_at
               FROM approval_requests
               WHERE status = $1 AND ($2::bigint IS NULL OR card_id = $2)
                 AND ($3::bigint IS NULL OR routine_id = $3)
               ORDER BY id DESC LIMIT 1"#,
            ApprovalStatus::Pending.as_str(),
            card_id,
            routine_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|r| {
            Some(ApprovalRow {
                id: r.id,
                source: ApprovalSource::parse(&r.source)?,
                card_id: r.card_id,
                routine_id: r.routine_id,
                agent: r.agent,
                tool: r.tool,
                subject: r.subject,
                why: r.why,
                reason: r.reason,
                suggested_rule: r.suggested_rule,
                status: ApprovalStatus::parse(&r.status)?,
                resume: r.resume,
                created_at: r.created_at,
                answered_at: r.answered_at,
            })
        }))
    }

    /// Close a waiting request; false when it was already answered.
    pub async fn answer_approval(
        &self,
        id: i64,
        status: ApprovalStatus,
    ) -> Result<bool, StoreError> {
        let res = sqlx::query!(
            r#"UPDATE approval_requests SET status = $2, answered_at = now()
               WHERE id = $1 AND status = $3"#,
            id,
            status.as_str(),
            ApprovalStatus::Pending.as_str()
        )
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Close every waiting routine request older than `hours`; returns them
    /// so each parked run can be recorded as failed.
    pub async fn expire_approvals(&self, hours: i32) -> Result<Vec<i64>, StoreError> {
        let rows = sqlx::query!(
            r#"UPDATE approval_requests SET status = $2, answered_at = now()
               WHERE source = $1 AND status = $3
                 AND created_at < now() - make_interval(hours => $4)
               RETURNING id"#,
            ApprovalSource::Routine.as_str(),
            ApprovalStatus::TimedOut.as_str(),
            ApprovalStatus::Pending.as_str(),
            hours
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| r.id).collect())
    }
}
