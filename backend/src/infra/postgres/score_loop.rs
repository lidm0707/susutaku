//! Postgres adapter for the `loop_types`, `card_loops` and `loop_scores`
//! tables (see `task_rs::score_loop`).

use task_rs::{CardLoop, LoopScoreRow, LoopType, LoopTypeDraft, StoreError};

use super::Store;

impl Store {
    pub async fn loop_types(&self) -> Result<Vec<LoopType>, StoreError> {
        let rows = sqlx::query_as!(
            LoopType,
            r#"SELECT id, name, criteria, pass_score, max_rounds, judge, refs
               FROM loop_types ORDER BY lower(name), id"#
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn add_loop_type(&self, new: &LoopTypeDraft) -> Result<i64, StoreError> {
        let row = sqlx::query!(
            r#"INSERT INTO loop_types (name, criteria, pass_score, max_rounds, judge, refs)
               VALUES ($1, $2, $3, $4, $5, $6) RETURNING id"#,
            new.name,
            new.criteria,
            new.pass_score,
            new.max_rounds,
            new.judge,
            &new.refs,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(row.id)
    }

    /// False when there is no such type.
    pub async fn update_loop_type(&self, id: i64, new: &LoopTypeDraft) -> Result<bool, StoreError> {
        let done = sqlx::query!(
            r#"UPDATE loop_types
               SET name = $2, criteria = $3, pass_score = $4, max_rounds = $5, judge = $6, refs = $7
               WHERE id = $1"#,
            id,
            new.name,
            new.criteria,
            new.pass_score,
            new.max_rounds,
            new.judge,
            &new.refs,
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Cards of the type go back to plain runs; their scores stay.
    pub async fn delete_loop_type(&self, id: i64) -> Result<bool, StoreError> {
        let done = sqlx::query!(r#"DELETE FROM loop_types WHERE id = $1"#, id)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn card_loop(&self, card_id: i64) -> Result<Option<CardLoop>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT t.id, t.name, t.criteria, t.pass_score, t.max_rounds, t.judge,
                      t.refs AS type_refs, c.refs, c.scored
               FROM card_loops c JOIN loop_types t ON t.id = c.type_id
               WHERE c.card_id = $1"#,
            card_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| CardLoop {
            kind: LoopType {
                id: r.id,
                name: r.name,
                criteria: r.criteria,
                pass_score: r.pass_score,
                max_rounds: r.max_rounds,
                judge: r.judge,
                refs: r.type_refs,
            },
            refs: r.refs,
            scored: r.scored,
        }))
    }

    /// Give the card a loop type; its rounds start over.
    pub async fn set_card_loop(
        &self,
        card_id: i64,
        type_id: i64,
        refs: &[String],
    ) -> Result<(), StoreError> {
        sqlx::query!(
            r#"INSERT INTO card_loops (card_id, type_id, refs) VALUES ($1, $2, $3)
               ON CONFLICT (card_id) DO UPDATE SET type_id = $2, refs = $3, scored = 0"#,
            card_id,
            type_id,
            refs,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn clear_card_loop(&self, card_id: i64) -> Result<(), StoreError> {
        sqlx::query!(r#"DELETE FROM card_loops WHERE card_id = $1"#, card_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Keep a round's score; `scored` is how many rounds of the attempt are
    /// behind the card now (0 = the attempt is over).
    pub async fn add_loop_score(&self, row: &LoopScoreRow, scored: i32) -> Result<(), StoreError> {
        sqlx::query!(
            r#"WITH kept AS (
                   INSERT INTO loop_scores (card_id, round, score, pass_score, judge, feedback)
                   VALUES ($1, $2, $3, $4, $5, $6))
               UPDATE card_loops SET scored = $7 WHERE card_id = $1"#,
            row.card_id,
            row.round,
            row.score,
            row.pass_score,
            row.judge,
            row.feedback,
            scored,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The card's scores, newest first.
    pub async fn loop_scores(
        &self,
        card_id: i64,
        limit: i64,
    ) -> Result<Vec<LoopScoreRow>, StoreError> {
        let rows = sqlx::query_as!(
            LoopScoreRow,
            r#"SELECT id, card_id, round, score, pass_score, judge, feedback, created_at
               FROM loop_scores WHERE card_id = $1 ORDER BY id DESC LIMIT $2"#,
            card_id,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}
