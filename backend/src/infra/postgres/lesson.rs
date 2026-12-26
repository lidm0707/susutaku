//! Postgres adapter for the `agent_lessons` table.

use task_rs::{LessonRow, LessonStatus, StoreError};

use super::Store;

struct Raw {
    id: i64,
    agent: String,
    card_id: Option<i64>,
    text: String,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    answered_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Raw {
    /// `None` for a status this version does not know.
    fn row(self) -> Option<LessonRow> {
        Some(LessonRow {
            id: self.id,
            agent: self.agent,
            card_id: self.card_id,
            text: self.text,
            status: LessonStatus::parse(&self.status)?,
            created_at: self.created_at,
            answered_at: self.answered_at,
        })
    }
}

impl Store {
    /// Store a proposed lesson. `None` when the agent already has this very
    /// text, whatever its status: a rejected lesson is not proposed again.
    pub async fn add_lesson(
        &self,
        agent: &str,
        card_id: Option<i64>,
        text: &str,
    ) -> Result<Option<i64>, StoreError> {
        let row = sqlx::query!(
            r#"INSERT INTO agent_lessons (agent, card_id, text)
               SELECT $1, $2, $3
               WHERE NOT EXISTS (
                   SELECT 1 FROM agent_lessons WHERE agent = $1 AND lower(text) = lower($3))
               RETURNING id"#,
            agent,
            card_id,
            text,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| r.id))
    }

    pub async fn lesson(&self, id: i64) -> Result<Option<LessonRow>, StoreError> {
        let row = sqlx::query_as!(
            Raw,
            r#"SELECT id, agent, card_id, text, status, created_at, answered_at
               FROM agent_lessons WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(Raw::row))
    }

    /// Newest first; `status` and `agent` narrow the list.
    pub async fn lessons(
        &self,
        status: Option<LessonStatus>,
        agent: Option<&str>,
        limit: i64,
    ) -> Result<Vec<LessonRow>, StoreError> {
        let rows = sqlx::query_as!(
            Raw,
            r#"SELECT id, agent, card_id, text, status, created_at, answered_at
               FROM agent_lessons
               WHERE ($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR agent = $2)
               ORDER BY id DESC LIMIT $3"#,
            status.map(LessonStatus::as_str),
            agent,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().filter_map(Raw::row).collect())
    }

    /// How many of the agent's lessons still wait for an answer.
    pub async fn lessons_waiting(&self, agent: &str) -> Result<i64, StoreError> {
        let row = sqlx::query!(
            r#"SELECT count(*) AS "n!" FROM agent_lessons WHERE agent = $1 AND status = $2"#,
            agent,
            LessonStatus::Proposed.as_str(),
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(row.n)
    }

    /// Drop every lesson of an agent (it was deleted).
    pub async fn forget_lessons(&self, agent: &str) -> Result<u64, StoreError> {
        let done = sqlx::query!(r#"DELETE FROM agent_lessons WHERE agent = $1"#, agent)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected())
    }

    /// Accept or reject a lesson, whatever it was before; `text` replaces
    /// its wording. False when there is no such lesson.
    pub async fn answer_lesson(
        &self,
        id: i64,
        status: LessonStatus,
        text: Option<&str>,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query!(
            r#"UPDATE agent_lessons
               SET status = $2, text = COALESCE($3, text), answered_at = now()
               WHERE id = $1"#,
            id,
            status.as_str(),
            text,
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }
}
