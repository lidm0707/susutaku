//! Postgres adapter for the `routines` + `routine_runs` tables.

use task_rs::{RoutineDraft, RoutineRow, RoutineRunRow, StoreError};

use super::Store;

impl Store {
    pub async fn list_routines(&self) -> Result<Vec<RoutineRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, name, cron, agent, instruction, enabled, discord_notify, discord_mention,
                      kind, script, script_lang, image, network,
                      to_char(created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
               FROM routines ORDER BY id"#
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| RoutineRow {
                id: r.id,
                name: r.name,
                cron: r.cron,
                agent: r.agent,
                instruction: r.instruction,
                enabled: r.enabled,
                discord_notify: r.discord_notify,
                discord_mention: r.discord_mention,
                kind: task_rs::RoutineKind::parse(&r.kind),
                script: r.script,
                script_lang: task_rs::ScriptLang::parse(&r.script_lang),
                image: r.image,
                network: r.network,
                created_at: r.created_at,
            })
            .collect())
    }

    pub async fn get_routine(&self, id: i64) -> Result<Option<RoutineRow>, StoreError> {
        let rows = self.list_routines().await?;
        Ok(rows.into_iter().find(|r| r.id == id))
    }

    pub async fn add_routine(&self, d: &RoutineDraft) -> Result<i64, StoreError> {
        let rec = sqlx::query!(
            r#"INSERT INTO routines (name, cron, agent, instruction, enabled, discord_notify, discord_mention,
                                     kind, script, image, network, script_lang)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING id AS "id!""#,
            d.name,
            d.cron,
            d.agent,
            d.instruction,
            d.enabled,
            d.discord_notify,
            d.discord_mention,
            d.kind.as_str(),
            d.script,
            d.image.trim(),
            d.network,
            d.script_lang.as_str(),
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(rec.id)
    }

    pub async fn update_routine(&self, id: i64, d: &RoutineDraft) -> Result<(), StoreError> {
        let res = sqlx::query!(
            r#"UPDATE routines
               SET name = $2, cron = $3, agent = $4, instruction = $5, enabled = $6,
                   discord_notify = $7, discord_mention = $8,
                   kind = $9, script = $10, image = $11, network = $12, script_lang = $13
               WHERE id = $1"#,
            id,
            d.name,
            d.cron,
            d.agent,
            d.instruction,
            d.enabled,
            d.discord_notify,
            d.discord_mention,
            d.kind.as_str(),
            d.script,
            d.image.trim(),
            d.network,
            d.script_lang.as_str(),
        )
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NoSuchRoutine);
        }
        Ok(())
    }

    pub async fn remove_routine(&self, id: i64) -> Result<(), StoreError> {
        let res = sqlx::query!(r#"DELETE FROM routines WHERE id = $1"#, id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NoSuchRoutine);
        }
        Ok(())
    }

    pub async fn record_routine_run(
        &self,
        routine_id: i64,
        trigger: &str,
        ok: bool,
        output: &str,
    ) -> Result<i64, StoreError> {
        let summary = task_rs::routine_summary(output);
        let rec = sqlx::query!(
            r#"INSERT INTO routine_runs (routine_id, "trigger", finished_at, ok, summary, output)
               VALUES ($1, $2, now(), $3, $4, $5) RETURNING id AS "id!""#,
            routine_id,
            trigger,
            ok,
            summary,
            output,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(rec.id)
    }

    /// One page of a routine's runs, newest first, plus the total count.
    pub async fn routine_runs_page(
        &self,
        routine_id: i64,
        limit: i64,
        offset: i64,
    ) -> Result<(Vec<RoutineRunRow>, i64), StoreError> {
        let total = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!" FROM routine_runs WHERE routine_id = $1"#,
            routine_id
        )
        .fetch_one(&self.pool)
        .await?;
        let rows = sqlx::query!(
            r#"SELECT id, routine_id, "trigger",
                      to_char(started_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at!",
                      to_char(finished_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
                      ok, summary, output
               FROM routine_runs WHERE routine_id = $1
               ORDER BY id DESC LIMIT $2 OFFSET $3"#,
            routine_id,
            limit,
            offset
        )
        .fetch_all(&self.pool)
        .await?;
        let runs = rows
            .into_iter()
            .map(|r| RoutineRunRow {
                id: r.id,
                routine_id: r.routine_id,
                trigger: r.trigger,
                started_at: r.started_at,
                finished_at: r.finished_at,
                ok: r.ok,
                summary: r.summary,
                output: r.output,
            })
            .collect();
        Ok((runs, total))
    }

    /// The newest run of a routine, if any.
    pub async fn latest_routine_run(
        &self,
        routine_id: i64,
    ) -> Result<Option<RoutineRunRow>, StoreError> {
        Ok(self
            .routine_runs_page(routine_id, 1, 0)
            .await?
            .0
            .into_iter()
            .next())
    }

    /// One run of a routine by its run id.
    pub async fn routine_run(
        &self,
        routine_id: i64,
        run_id: i64,
    ) -> Result<Option<RoutineRunRow>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT id, routine_id, "trigger",
                      to_char(started_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at!",
                      to_char(finished_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
                      ok, summary, output
               FROM routine_runs WHERE routine_id = $1 AND id = $2"#,
            routine_id,
            run_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| RoutineRunRow {
            id: r.id,
            routine_id: r.routine_id,
            trigger: r.trigger,
            started_at: r.started_at,
            finished_at: r.finished_at,
            ok: r.ok,
            summary: r.summary,
            output: r.output,
        }))
    }

    pub async fn routine_runs(&self, routine_id: i64) -> Result<Vec<RoutineRunRow>, StoreError> {
        let rows = sqlx::query!(
            r#"SELECT id, routine_id, "trigger",
                      to_char(started_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at!",
                      to_char(finished_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS finished_at,
                      ok, summary, output
               FROM routine_runs WHERE routine_id = $1 ORDER BY id DESC"#,
            routine_id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| RoutineRunRow {
                id: r.id,
                routine_id: r.routine_id,
                trigger: r.trigger,
                started_at: r.started_at,
                finished_at: r.finished_at,
                ok: r.ok,
                summary: r.summary,
                output: r.output,
            })
            .collect())
    }
}
