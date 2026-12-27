//! Postgres adapter for the `artifacts` table.

use async_trait::async_trait;
use task_rs::{ArtifactFilter, ArtifactNew, ArtifactRow, StoreError};

use super::{PgTask, Store};
use crate::port::outbound::ArtifactRepo;

/// Bytes + headers for the raw endpoint.
pub struct ArtifactData {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

impl Store {
    /// Insert `a`, or return the id of an existing row with the same origin,
    /// path and bytes — a file mentioned by several tool calls (write, `ls`,
    /// `cat`, …) or re-listed in a later turn is kept once, not per mention.
    pub async fn add_artifact(&self, a: &ArtifactNew) -> Result<i64, StoreError> {
        let existing = sqlx::query_scalar!(
            r#"SELECT id FROM artifacts
               WHERE path = $1 AND data = $2 AND source = $3
                 AND thread_id IS NOT DISTINCT FROM $4
                 AND card_id IS NOT DISTINCT FROM $5
                 AND project_id IS NOT DISTINCT FROM $6
               ORDER BY id DESC
               LIMIT 1"#,
            a.path,
            a.data,
            a.source.as_str(),
            a.thread_id,
            a.card_id,
            a.project_id,
        )
        .fetch_optional(&self.pool)
        .await?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let size = i64::try_from(a.data.len()).unwrap_or(i64::MAX);
        let rec = sqlx::query!(
            r#"INSERT INTO artifacts
                 (kind, name, path, mime, size, data, source, agent, thread_id, card_id, project_id)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
               RETURNING id AS "id!""#,
            a.media.display().as_str(),
            a.name,
            a.path,
            a.media.mime(),
            size,
            a.data,
            a.source.as_str(),
            a.agent,
            a.thread_id,
            a.card_id,
            a.project_id,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(rec.id)
    }

    /// Newest first; unset filter fields match everything.
    pub async fn list_artifacts(&self, f: &ArtifactFilter) -> Result<Vec<ArtifactRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, kind, name, path, mime, size, source, agent, thread_id, card_id, project_id,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM artifacts
               WHERE ($1::BIGINT IS NULL OR project_id = $1)
                 AND ($2::BIGINT IS NULL OR card_id = $2)
                 AND ($3::TEXT IS NULL OR thread_id = $3)
               ORDER BY id DESC
               LIMIT $4"#,
            f.project_id,
            f.card_id,
            f.thread_id,
            f.page_size(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ArtifactRow {
                id: r.id,
                kind: r.kind,
                name: r.name,
                path: r.path,
                mime: r.mime,
                size: r.size,
                source: r.source,
                agent: r.agent,
                thread_id: r.thread_id,
                card_id: r.card_id,
                project_id: r.project_id,
                created_at: r.created_at,
            })
            .collect())
    }

    pub async fn artifact_data(&self, id: i64) -> Result<Option<ArtifactData>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT name, mime, data FROM artifacts WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| ArtifactData {
            name: r.name,
            mime: r.mime,
            data: r.data,
        }))
    }

    /// True when a row was removed.
    pub async fn delete_artifact(&self, id: i64) -> Result<bool, StoreError> {
        let res = sqlx::query!(r#"DELETE FROM artifacts WHERE id = $1"#, id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Remove every listed artifact in one statement; ids that are already
    /// gone are skipped. Returns how many rows were removed.
    pub async fn delete_artifacts(&self, ids: &[i64]) -> Result<u64, StoreError> {
        let res = sqlx::query!(r#"DELETE FROM artifacts WHERE id = ANY($1)"#, ids)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
}

#[async_trait]
impl ArtifactRepo for PgTask {
    async fn add(&self, artifact: ArtifactNew) -> Result<i64, StoreError> {
        self.store().add_artifact(&artifact).await
    }
}
