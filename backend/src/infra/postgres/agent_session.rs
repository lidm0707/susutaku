//! Postgres adapter for the `agent_sessions` table.

use task_rs::{AgentSessionFilter, AgentSessionNew, AgentSessionRow, SessionStatus, StoreError};

use super::Store;

const RUNNING: &str = "running";

impl Store {
    /// Record a started session. A row still running under the same key
    /// (its finish was never reported) is closed as interrupted first.
    pub async fn session_start(&self, s: &AgentSessionNew) -> Result<i64, StoreError> {
        sqlx::query!(
            r#"UPDATE agent_sessions
               SET status = $2, finished_at = now(), updated_at = now()
               WHERE key = $1 AND status = $3"#,
            s.key,
            SessionStatus::Interrupted.as_str(),
            RUNNING,
        )
        .execute(&self.pool)
        .await?;
        let rec = sqlx::query!(
            r#"INSERT INTO agent_sessions (kind, key, agent, work_tree, context_path, status)
               VALUES ($1, $2, $3, $4, $5, $6)
               RETURNING id AS "id!""#,
            s.kind,
            s.key,
            s.agent,
            s.work_tree,
            s.context_path,
            RUNNING,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(rec.id)
    }

    /// One command ran in the running session `key`.
    pub async fn session_ran(&self, key: &str, last_cmd: &str) -> Result<(), StoreError> {
        sqlx::query!(
            r#"UPDATE agent_sessions
               SET runs = runs + 1, last_cmd = $2, updated_at = now()
               WHERE key = $1 AND status = $3"#,
            key,
            last_cmd,
            RUNNING,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Close the running session `key`; `context_path` (the archived
    /// context) replaces the live path when given.
    pub async fn session_finish(
        &self,
        key: &str,
        context_path: Option<&str>,
    ) -> Result<(), StoreError> {
        sqlx::query!(
            r#"UPDATE agent_sessions
               SET status = $2, finished_at = now(), updated_at = now(),
                   context_path = COALESCE($3, context_path)
               WHERE key = $1 AND status = $4"#,
            key,
            SessionStatus::Finished.as_str(),
            context_path,
            RUNNING,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// At startup: every session still marked running lost its owner.
    pub async fn sessions_interrupt_running(&self) -> Result<u64, StoreError> {
        let res = sqlx::query!(
            r#"UPDATE agent_sessions
               SET status = $1, finished_at = now(), updated_at = now()
               WHERE status = $2"#,
            SessionStatus::Interrupted.as_str(),
            RUNNING,
        )
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// Newest first.
    pub async fn list_sessions(
        &self,
        f: &AgentSessionFilter,
    ) -> Result<Vec<AgentSessionRow>, StoreError> {
        let status = f.status.map(SessionStatus::as_str);
        let rows = sqlx::query_as!(
            AgentSessionRow,
            r#"SELECT id, kind, key, agent, work_tree, status, runs, last_cmd, context_path,
                      to_char(started_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at!",
                      to_char(updated_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
                      to_char(finished_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at
               FROM agent_sessions
               WHERE ($1::TEXT IS NULL OR status = $1)
               ORDER BY id DESC
               LIMIT $2"#,
            status,
            f.page_size(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn get_session(&self, id: i64) -> Result<Option<AgentSessionRow>, StoreError> {
        let row = sqlx::query_as!(
            AgentSessionRow,
            r#"SELECT id, kind, key, agent, work_tree, status, runs, last_cmd, context_path,
                      to_char(started_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at!",
                      to_char(updated_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
                      to_char(finished_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at
               FROM agent_sessions WHERE id = $1"#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// `(kind, count)` of running sessions.
    pub async fn running_session_counts(&self) -> Result<Vec<(String, i64)>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT kind, COUNT(*) AS "n!" FROM agent_sessions
               WHERE status = $1 GROUP BY kind ORDER BY kind"#,
            RUNNING,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.kind, r.n)).collect())
    }

    /// Archived context of the newest finished session under exactly `key`
    /// (a card slot's earlier runs), for resuming.
    pub async fn latest_session_context(&self, key: &str) -> Result<Option<String>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT context_path FROM agent_sessions
               WHERE key = $1 AND status = $2 AND context_path <> ''
               ORDER BY id DESC LIMIT 1"#,
            key,
            SessionStatus::Finished.as_str(),
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| r.context_path))
    }
}
