//! Postgres adapter for the `notifications` table (inbox finish alerts).

use task_rs::{NotificationKind, NotificationNew, NotificationRow, NotificationStatus, StoreError};

use super::Store;

impl Store {
    pub async fn add_notification(&self, n: &NotificationNew) -> Result<i64, StoreError> {
        let rec = sqlx::query!(
            r#"INSERT INTO notifications (kind, card_id, routine_id, title, status, summary)
               VALUES ($1, $2, $3, $4, $5, $6) RETURNING id AS "id!""#,
            n.kind.as_str(),
            n.card_id,
            n.routine_id,
            n.title,
            n.status.as_str(),
            n.summary,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(rec.id)
    }

    /// Newest first, at most `limit` rows.
    pub async fn list_notifications(&self, limit: i64) -> Result<Vec<NotificationRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, kind, card_id, routine_id, title, status, summary, read,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM notifications ORDER BY id DESC LIMIT $1"#,
            limit
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some(NotificationRow {
                    id: r.id,
                    kind: NotificationKind::parse(&r.kind)?,
                    card_id: r.card_id,
                    routine_id: r.routine_id,
                    title: r.title,
                    status: NotificationStatus::parse(&r.status)?,
                    summary: r.summary,
                    read: r.read,
                    created_at: r.created_at,
                })
            })
            .collect())
    }

    /// Mark one notification read. Unknown ids are a no-op.
    pub async fn mark_notification_read(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query!(r#"UPDATE notifications SET read = TRUE WHERE id = $1"#, id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Mark every notification read; returns how many changed.
    pub async fn mark_all_notifications_read(&self) -> Result<u64, StoreError> {
        let res = sqlx::query!(r#"UPDATE notifications SET read = TRUE WHERE read = FALSE"#)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
}
