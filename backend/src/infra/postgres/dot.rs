//! Postgres adapter for the dot: the `dot_runs` table (card runs it started,
//! for its daily limit) and what its chat thread and cards look like now.

use task_rs::{ApprovalStatus, ChatMessageRow, ROLE_ASSISTANT, StoreError};

use super::Store;

impl Store {
    /// Count a card run the dot is about to start; `false` when it already
    /// started `max` in the last 24 hours.
    pub async fn dot_take_run(&self, card_id: i64, max: u32) -> Result<bool, StoreError> {
        let res = sqlx::query!(
            r#"INSERT INTO dot_runs (card_id)
               SELECT $1
               WHERE (SELECT COUNT(*) FROM dot_runs
                      WHERE started_at > now() - interval '24 hours') < $2"#,
            card_id,
            i64::from(max),
        )
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Card runs the dot started in the last 24 hours.
    pub async fn dot_runs_today(&self) -> Result<i64, StoreError> {
        let n = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!" FROM dot_runs
               WHERE started_at > now() - interval '24 hours'"#
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Cards made or run from a chat thread.
    pub async fn thread_cards(&self, thread_id: i64) -> Result<Vec<i64>, StoreError> {
        let ids = sqlx::query_scalar!(
            r#"SELECT card_id FROM card_threads WHERE thread_id = $1"#,
            thread_id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(ids)
    }

    /// Whether a card of the thread waits for a person's answer.
    pub async fn thread_waits(&self, thread_id: i64) -> Result<bool, StoreError> {
        let waits = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                   SELECT 1 FROM approval_requests a
                   JOIN card_threads t ON t.card_id = a.card_id
                   WHERE t.thread_id = $1 AND a.status = $2) AS "waits!""#,
            thread_id,
            ApprovalStatus::Pending.as_str(),
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(waits)
    }

    /// The newest reply in a chat thread.
    pub async fn last_reply(&self, thread_id: i64) -> Result<Option<ChatMessageRow>, StoreError> {
        let row = sqlx::query_as!(
            ChatMessageRow,
            r#"SELECT id, thread_id, role, text, created_at FROM chat_messages
               WHERE thread_id = $1 AND role = $2 ORDER BY id DESC LIMIT 1"#,
            thread_id,
            ROLE_ASSISTANT,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }
}
