//! Postgres adapter for the `card_threads` table: the chat thread a card
//! came from. A card made or run from a chat thread runs with that thread's
//! files copied into its sandbox, so the agent sees the code the chat wrote.

use task_rs::StoreError;

use super::Store;

impl Store {
    /// Remember (or move) the chat thread a card came from.
    pub async fn link_card_thread(&self, card_id: i64, thread_id: i64) -> Result<(), StoreError> {
        sqlx::query!(
            r#"INSERT INTO card_threads (card_id, thread_id) VALUES ($1, $2)
               ON CONFLICT (card_id) DO UPDATE SET thread_id = EXCLUDED.thread_id, linked_at = now()"#,
            card_id,
            thread_id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The chat thread a card came from, if any.
    pub async fn card_thread(&self, card_id: i64) -> Result<Option<i64>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT thread_id FROM card_threads WHERE card_id = $1"#,
            card_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| r.thread_id))
    }
}
