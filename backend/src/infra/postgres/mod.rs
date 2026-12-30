//! Infrastructure: Postgres-backed adapters and stores.
//! One file per table (group): `workspace` = workspaces+projects,
//! `card` = task_cards, `run` = run_records, `activity`, `comment`,
//! `resource`, `agent`, `skill`, `chat`, `user` = users+auth_sessions,
//! `agent_token` = agent_run_tokens, `routine` = routines+routine_runs,
//! `attachment` = card_attachments,
//! `notification` = notifications, `artifact` = artifacts,
//! `agent_session` = agent_sessions, `approval` = approval_requests,
//! `wallet` = wallets + wallet_requests + wallet_grants + wallet_signatures,
//! `experience` = what is read back from run_records + approval_requests,
//! `lesson` = agent_lessons,
//! `score_loop` = loop_types + card_loops + loop_scores.

pub mod activity;
pub mod agent;
pub mod agent_session;
pub mod agent_token;
pub mod artifact;
pub mod attachment;
pub mod approval;
pub mod card;
pub mod card_thread;
pub mod chat;
pub mod comment;
pub mod dot;
pub mod experience;
pub mod lesson;
pub mod notification;
pub mod resource;
pub mod routine;
pub mod run;
pub mod run_event;
pub mod score_loop;
pub mod skill;
pub mod user;
pub mod wallet;
pub mod workspace;

use sqlx::PgPool;

use task_rs::StoreError;

pub const DATABASE_URL_ENV: &str = "DATABASE_URL";

pub const DEFAULT_DATABASE_URL: &str = "postgres://susutaku:susutaku@localhost:5434/susutaku";

const CONNECT_RETRIES: usize = 5;
const CONNECT_RETRY_DELAY_SECS: u64 = 2;

/// Open transaction on the store pool; repos run multi-statement writes on it.
pub type DbTx = sqlx::Transaction<'static, sqlx::Postgres>;

/// Postgres handle: every table query in this module tree runs through it.
#[derive(Clone)]
pub struct Store {
    pub(crate) pool: PgPool,
}

const MIGRATION_SQL: &[&str] = &[
    // legacy kanban_* table names -> task_* (no-op on fresh databases)
    r#"
ALTER TABLE IF EXISTS kanban_cards RENAME TO task_cards;
"#,
    r#"
ALTER TABLE IF EXISTS kanban_comments RENAME TO task_comments;
"#,
    r#"
ALTER INDEX IF EXISTS kanban_cards_column_idx RENAME TO task_cards_column_idx;
"#,
    r#"
ALTER INDEX IF EXISTS kanban_comments_card_idx RENAME TO task_comments_card_idx;
"#,
    r#"
CREATE TABLE IF NOT EXISTS task_cards (
    id          BIGSERIAL PRIMARY KEY,
    column_id   TEXT NOT NULL,
    title       TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    priority    TEXT NOT NULL DEFAULT 'normal',
    position    INT  NOT NULL DEFAULT 0,
    agent_name  TEXT,
    agent_state TEXT
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS task_cards_column_idx ON task_cards (column_id, position);
"#,
    r#"
CREATE TABLE IF NOT EXISTS users (
    id            BIGSERIAL PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL DEFAULT 'viewer'
);
"#,
    r#"
ALTER TABLE users ADD COLUMN IF NOT EXISTS must_change_password BOOLEAN NOT NULL DEFAULT FALSE;
"#,
    r#"
CREATE TABLE IF NOT EXISTS auth_sessions (
    token      TEXT PRIMARY KEY,
    user_id    BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS workspaces (
    id   BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS projects (
    id           BIGSERIAL PRIMARY KEY,
    workspace_id BIGINT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    UNIQUE (workspace_id, name)
);
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS project_id BIGINT REFERENCES projects(id) ON DELETE CASCADE;
"#,
    r#"
ALTER TABLE task_cards DROP COLUMN IF EXISTS pipeline_id;
"#,
    r#"
DROP TABLE IF EXISTS pipelines;
"#,
    r#"
CREATE TABLE IF NOT EXISTS agent_settings (
    id      BIGSERIAL PRIMARY KEY,
    name    TEXT NOT NULL UNIQUE,
    model   TEXT NOT NULL DEFAULT '',
    persona TEXT NOT NULL DEFAULT '',
    prompt  TEXT NOT NULL DEFAULT '',
    output  TEXT NOT NULL DEFAULT ''
);
"#,
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS allowed_tools TEXT[] NOT NULL DEFAULT '{}';
"#,
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS receive_images BOOLEAN NOT NULL DEFAULT TRUE;
"#,
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS thinking TEXT NOT NULL DEFAULT 'off';
"#,
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS ctx_limit BIGINT NOT NULL DEFAULT 128000;
"#,
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS ctx_policy TEXT NOT NULL DEFAULT 'compact';
"#,
    r#"
ALTER TABLE agent_settings ALTER COLUMN ctx_policy SET DEFAULT 'compact';
"#,
    r#"
CREATE TABLE IF NOT EXISTS skills (
    id   BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL DEFAULT ''
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS agent_skills (
    agent_id BIGINT NOT NULL REFERENCES agent_settings(id) ON DELETE CASCADE,
    skill_id BIGINT NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
    PRIMARY KEY (agent_id, skill_id)
);
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS assignee TEXT;
"#,
    r#"
CREATE TABLE IF NOT EXISTS task_comments (
    id         BIGSERIAL PRIMARY KEY,
    card_id    BIGINT NOT NULL REFERENCES task_cards(id) ON DELETE CASCADE,
    author     TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS task_comments_card_idx ON task_comments (card_id, id);
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS cron TEXT;
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS deadline TEXT;
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS labels TEXT;
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS checklist TEXT;
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS estimate INT;
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS image TEXT;
"#,
    r#"
CREATE TABLE IF NOT EXISTS activity (
    id         BIGSERIAL PRIMARY KEY,
    kind       TEXT NOT NULL,
    message    TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS activity_created_idx ON activity (created_at DESC, id DESC);
"#,
    r#"
CREATE TABLE IF NOT EXISTS card_resources (
    id         BIGSERIAL PRIMARY KEY,
    card_id    BIGINT NOT NULL REFERENCES task_cards(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    content    TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (card_id, name)
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS card_resources_card_idx ON card_resources (card_id, id);
"#,
    r#"
DO $$
BEGIN
    IF to_regclass('pipeline_resources') IS NOT NULL THEN
        INSERT INTO card_resources (card_id, name, content, created_at)
        SELECT card_id, name, content, created_at FROM pipeline_resources
        ON CONFLICT (card_id, name) DO NOTHING;
        DROP TABLE pipeline_resources;
    END IF;
END
$$;
"#,
    r#"
DROP TABLE IF EXISTS agent_outputs;
"#,
    r#"
DROP INDEX IF EXISTS agent_outputs_status_idx;
"#,
    r#"
CREATE TABLE IF NOT EXISTS chat_threads (
    id         BIGSERIAL PRIMARY KEY,
    agent      TEXT NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS chat_messages (
    id         BIGSERIAL PRIMARY KEY,
    thread_id  BIGINT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    role       TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS chat_messages_thread_idx ON chat_messages (thread_id, id);
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS run_status TEXT NOT NULL DEFAULT 'idle';
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS last_agent TEXT;
"#,
    r#"
ALTER TABLE task_cards ADD COLUMN IF NOT EXISTS last_run_id BIGINT;
"#,
    r#"
CREATE TABLE IF NOT EXISTS run_records (
    id          BIGSERIAL PRIMARY KEY,
    card_id     BIGINT NOT NULL REFERENCES task_cards(id) ON DELETE CASCADE,
    "trigger"   TEXT NOT NULL,
    agent       TEXT NOT NULL DEFAULT '',
    started_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    ok          BOOLEAN NOT NULL DEFAULT FALSE,
    summary     TEXT NOT NULL DEFAULT ''
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS run_records_card_idx ON run_records (card_id, id DESC);
"#,
    r#"
ALTER TABLE chat_threads ADD COLUMN IF NOT EXISTS project_id BIGINT REFERENCES projects(id) ON DELETE CASCADE;
"#,
    r#"
CREATE TABLE IF NOT EXISTS agent_run_tokens (
    token_hash TEXT PRIMARY KEY,
    agent      TEXT NOT NULL,
    project_id BIGINT REFERENCES projects(id) ON DELETE CASCADE,
    card_id    BIGINT REFERENCES task_cards(id) ON DELETE CASCADE,
    thread_id  BIGINT REFERENCES chat_threads(id) ON DELETE CASCADE,
    machine    TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS routines (
    id          BIGSERIAL PRIMARY KEY,
    name        TEXT NOT NULL,
    cron        TEXT NOT NULL,
    agent       TEXT NOT NULL DEFAULT '',
    instruction TEXT NOT NULL DEFAULT '',
    enabled     BOOLEAN NOT NULL DEFAULT TRUE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS routine_runs (
    id          BIGSERIAL PRIMARY KEY,
    routine_id  BIGINT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
    trigger     TEXT NOT NULL DEFAULT 'cron',
    started_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    ok          BOOLEAN NOT NULL DEFAULT FALSE,
    summary     TEXT NOT NULL DEFAULT ''
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS routine_runs_routine_idx ON routine_runs (routine_id, id DESC);
"#,
    r#"
CREATE TABLE IF NOT EXISTS card_attachments (
    id         BIGSERIAL PRIMARY KEY,
    card_id    BIGINT NOT NULL REFERENCES task_cards(id) ON DELETE CASCADE,
    path       TEXT NOT NULL,
    name       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (card_id, path)
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS card_attachments_path_idx ON card_attachments (path);
"#,
    r#"
CREATE INDEX IF NOT EXISTS task_cards_project_idx ON task_cards (project_id);
"#,
    r#"
CREATE INDEX IF NOT EXISTS chat_threads_project_idx ON chat_threads (project_id);
"#,
    r#"
CREATE TABLE IF NOT EXISTS run_events (
    id         BIGSERIAL PRIMARY KEY,
    card_id    BIGINT NOT NULL,
    kind       TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS run_events_card_idx ON run_events (card_id, id);
"#,
    // Discord finish alert per routine (webhook URL lives in setting.json).
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS discord_notify BOOLEAN NOT NULL DEFAULT TRUE;
"#,
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS discord_mention TEXT NOT NULL DEFAULT '';
"#,
    // Full reply of each routine run (`summary` is the short preview).
    r#"
ALTER TABLE routine_runs ADD COLUMN IF NOT EXISTS output TEXT NOT NULL DEFAULT '';
"#,
    // Script routines (task_rs::RoutineKind): agent | script | script_agent;
    // the script runs in the podman sandbox.
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS kind TEXT NOT NULL DEFAULT 'agent';
"#,
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS script TEXT NOT NULL DEFAULT '';
"#,
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS script_lang TEXT NOT NULL DEFAULT 'rust';
"#,
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS image TEXT NOT NULL DEFAULT '';
"#,
    r#"
ALTER TABLE routines ADD COLUMN IF NOT EXISTS network BOOLEAN NOT NULL DEFAULT FALSE;
"#,
    // Claude Code-style permission policy (JSON, see task_rs::permission).
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS permissions TEXT;
"#,
    // One-time backfill for agents created before permissions existed: they
    // keep the access they had — their allow-list (or every tool when it was
    // empty) becomes allow rules. New agents are always written with a
    // policy, so this never touches them.
    r#"
UPDATE agent_settings
SET permissions = json_build_object(
    'mode', 'default',
    'allow', CASE WHEN cardinality(allowed_tools) = 0
        THEN to_json(ARRAY['Search','Fetch','Shell','Coding','Board','Card','Routine','Agent','Network'])
        ELSE to_json(allowed_tools) END,
    'ask', '[]'::json,
    'deny', '[]'::json
)::text
WHERE permissions IS NULL;
"#,
    // Finish notifications for the inbox: one row per finished card run or
    // routine run, kept until read (the row goes with its card/routine).
    r#"
CREATE TABLE IF NOT EXISTS notifications (
    id         BIGSERIAL PRIMARY KEY,
    kind       TEXT NOT NULL,
    card_id    BIGINT REFERENCES task_cards(id) ON DELETE CASCADE,
    routine_id BIGINT REFERENCES routines(id) ON DELETE CASCADE,
    title      TEXT NOT NULL,
    status     TEXT NOT NULL,
    summary    TEXT NOT NULL DEFAULT '',
    read       BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS notifications_id_idx ON notifications (id DESC);
"#,
    // Images + HTML pages agents made (chat turns and card runs).
    r#"
CREATE TABLE IF NOT EXISTS artifacts (
    id         BIGSERIAL PRIMARY KEY,
    kind       TEXT NOT NULL,
    name       TEXT NOT NULL,
    path       TEXT NOT NULL DEFAULT '',
    mime       TEXT NOT NULL,
    size       BIGINT NOT NULL,
    data       BYTEA NOT NULL,
    source     TEXT NOT NULL,
    agent      TEXT NOT NULL DEFAULT '',
    thread_id  TEXT,
    card_id    BIGINT REFERENCES task_cards(id) ON DELETE SET NULL,
    project_id BIGINT REFERENCES projects(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS artifacts_project_idx ON artifacts (project_id, id DESC);
"#,
    // Agent sessions: one row per sandbox an agent works in (all owners).
    r#"
CREATE TABLE IF NOT EXISTS agent_sessions (
    id           BIGSERIAL PRIMARY KEY,
    kind         TEXT NOT NULL,
    key          TEXT NOT NULL,
    agent        TEXT NOT NULL DEFAULT '',
    work_tree    TEXT NOT NULL DEFAULT '',
    status       TEXT NOT NULL DEFAULT 'running',
    runs         BIGINT NOT NULL DEFAULT 0,
    last_cmd     TEXT,
    context_path TEXT NOT NULL DEFAULT '',
    started_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at  TIMESTAMPTZ
);
"#,
    r#"
CREATE UNIQUE INDEX IF NOT EXISTS agent_sessions_running_key
    ON agent_sessions (key) WHERE status = 'running';
"#,
    r#"
CREATE INDEX IF NOT EXISTS agent_sessions_id_idx ON agent_sessions (id DESC);
"#,
    // Per-agent sandbox environment variables (JSON, see task_rs::agent_env).
    r#"
ALTER TABLE agent_settings ADD COLUMN IF NOT EXISTS env TEXT NOT NULL DEFAULT '[]';
"#,
    // Approval requests: every call that asked a human, waiting and answered.
    r#"
CREATE TABLE IF NOT EXISTS approval_requests (
    id            BIGSERIAL PRIMARY KEY,
    source        TEXT NOT NULL,
    card_id       BIGINT REFERENCES task_cards(id) ON DELETE CASCADE,
    routine_id    BIGINT REFERENCES routines(id) ON DELETE CASCADE,
    agent         TEXT,
    tool          TEXT NOT NULL,
    subject       TEXT NOT NULL,
    why           TEXT NOT NULL DEFAULT '',
    reason        TEXT NOT NULL DEFAULT '',
    suggested_rule TEXT,
    status        TEXT NOT NULL DEFAULT 'pending',
    resume        TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    answered_at   TIMESTAMPTZ
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS approval_requests_status_idx ON approval_requests (status, id DESC);
"#,
    // Git repository a project works on; card runs start with it cloned.
    r#"
ALTER TABLE projects ADD COLUMN IF NOT EXISTS repo_url TEXT;
"#,
    // Agent wallets (see task_rs::wallet): one sealed key per agent + family.
    r#"
CREATE TABLE IF NOT EXISTS wallets (
    id         BIGSERIAL PRIMARY KEY,
    agent      TEXT NOT NULL,
    family     TEXT NOT NULL,
    address    TEXT NOT NULL,
    sealed     BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (agent, family)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS wallet_requests (
    id           BIGSERIAL PRIMARY KEY,
    agent        TEXT NOT NULL,
    scope        TEXT NOT NULL,
    card_id      BIGINT REFERENCES task_cards(id) ON DELETE SET NULL,
    chain        TEXT NOT NULL,
    kind         TEXT NOT NULL,
    payload      TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    send         BOOLEAN NOT NULL DEFAULT FALSE,
    reason       TEXT NOT NULL DEFAULT '',
    origin       TEXT NOT NULL DEFAULT '',
    decoded      TEXT NOT NULL DEFAULT '{}',
    status       TEXT NOT NULL DEFAULT 'pending',
    result       TEXT,
    error        TEXT,
    grant_id     BIGINT,
    decided_by   TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_at   TIMESTAMPTZ
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS wallet_requests_lookup
    ON wallet_requests (agent, scope, payload_hash, id DESC);
"#,
    r#"
CREATE TABLE IF NOT EXISTS wallet_grants (
    id          BIGSERIAL PRIMARY KEY,
    agent       TEXT NOT NULL,
    scope       TEXT NOT NULL,
    card_id     BIGINT REFERENCES task_cards(id) ON DELETE SET NULL,
    chain       TEXT NOT NULL,
    limits      TEXT NOT NULL DEFAULT '{}',
    uses        INTEGER NOT NULL DEFAULT 0,
    revoked     BOOLEAN NOT NULL DEFAULT FALSE,
    request_id  BIGINT,
    created_by  TEXT NOT NULL DEFAULT '',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at  TIMESTAMPTZ
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS wallet_signatures (
    id         BIGSERIAL PRIMARY KEY,
    request_id BIGINT NOT NULL,
    grant_id   BIGINT,
    agent      TEXT NOT NULL,
    scope      TEXT NOT NULL,
    card_id    BIGINT REFERENCES task_cards(id) ON DELETE SET NULL,
    chain      TEXT NOT NULL,
    kind       TEXT NOT NULL,
    native     TEXT NOT NULL DEFAULT '0',
    summary    TEXT NOT NULL DEFAULT '',
    tx_ref     TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS card_threads (
    card_id    BIGINT PRIMARY KEY REFERENCES task_cards(id) ON DELETE CASCADE,
    thread_id  BIGINT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    linked_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    // What a run adds for the Experience page (task_rs::RunFacts).
    r#"
ALTER TABLE run_records ADD COLUMN IF NOT EXISTS model TEXT NOT NULL DEFAULT '';
"#,
    r#"
ALTER TABLE run_records ADD COLUMN IF NOT EXISTS rounds INT NOT NULL DEFAULT 0;
"#,
    r#"
ALTER TABLE run_records ADD COLUMN IF NOT EXISTS end_kind TEXT NOT NULL DEFAULT '';
"#,
    // Rows written before `end_kind` (or by an older backend on the same
    // database) say how they ended only in their summary.
    r#"
UPDATE run_records SET end_kind = CASE
    WHEN summary LIKE 'waiting for approval: %' THEN 'approval'
    WHEN summary LIKE 'approval denied: %' THEN 'denied'
    WHEN summary = 'run cancelled by user' THEN 'cancelled'
    WHEN summary LIKE 'inference failed: %' THEN 'infer'
    WHEN summary LIKE 'run stopped unexpectedly: %' THEN 'aborted'
    WHEN ok THEN 'final'
    ELSE 'unknown' END
WHERE end_kind = '';
"#,
    r#"
CREATE INDEX IF NOT EXISTS run_records_started_idx ON run_records (started_at);
"#,
    // Lessons an agent proposed after a run it failed by itself; only
    // accepted ones reach a prompt (see task_rs::lesson).
    r#"
CREATE TABLE IF NOT EXISTS agent_lessons (
    id          BIGSERIAL PRIMARY KEY,
    agent       TEXT NOT NULL,
    card_id     BIGINT REFERENCES task_cards(id) ON DELETE SET NULL,
    text        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'proposed',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    answered_at TIMESTAMPTZ
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS agent_lessons_agent_idx ON agent_lessons (agent, status, id DESC);
"#,
    // Scored tasks: a card with a type runs until a judge's score passes
    // (see task_rs::score_loop).
    r#"
CREATE TABLE IF NOT EXISTS loop_types (
    id         BIGSERIAL PRIMARY KEY,
    name       TEXT NOT NULL,
    criteria   TEXT NOT NULL,
    pass_score INT NOT NULL,
    max_rounds INT NOT NULL,
    judge      TEXT,
    refs       TEXT[] NOT NULL DEFAULT '{}'
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS card_loops (
    card_id BIGINT PRIMARY KEY REFERENCES task_cards(id) ON DELETE CASCADE,
    type_id BIGINT NOT NULL REFERENCES loop_types(id) ON DELETE CASCADE,
    refs    TEXT[] NOT NULL DEFAULT '{}',
    scored  INT NOT NULL DEFAULT 0
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS loop_scores (
    id         BIGSERIAL PRIMARY KEY,
    card_id    BIGINT NOT NULL REFERENCES task_cards(id) ON DELETE CASCADE,
    round      INT NOT NULL,
    score      INT NOT NULL,
    pass_score INT NOT NULL,
    judge      TEXT NOT NULL,
    feedback   TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
    r#"
CREATE INDEX IF NOT EXISTS loop_scores_card_idx ON loop_scores (card_id, id DESC);
"#,
    // Card runs the dot started (its daily limit). No foreign key: deleting
    // a card must not give the run back.
    r#"
CREATE TABLE IF NOT EXISTS dot_runs (
    id         BIGSERIAL PRIMARY KEY,
    card_id    BIGINT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"#,
];

impl Store {
    /// `DATABASE_URL` when set, else the dev database. Tests connect here,
    /// so a throwaway database keeps them away from the dev data.
    pub fn default_url() -> &'static str {
        static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        URL.get_or_init(|| {
            std::env::var(DATABASE_URL_ENV).unwrap_or_else(|_| DEFAULT_DATABASE_URL.into())
        })
    }

    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        let pool = PgPool::connect(url).await?;
        for stmt in MIGRATION_SQL {
            sqlx::query(stmt).execute(&pool).await?;
        }
        Ok(Self { pool })
    }

    pub(crate) async fn begin(&self) -> Result<DbTx, StoreError> {
        let tx = self.pool.begin().await?;
        Ok(tx)
    }
}

pub(crate) async fn commit_tx(tx: DbTx) -> Result<(), StoreError> {
    tx.commit().await.map_err(Into::into)
}

pub(crate) async fn rollback_tx(tx: DbTx) -> Result<(), StoreError> {
    tx.rollback().await.map_err(Into::into)
}

pub async fn connect() -> Store {
    let url = Store::default_url();
    let mut store = None;
    for attempt in 1..=CONNECT_RETRIES {
        match Store::connect(url).await {
            Ok(s) => {
                store = Some(s);
                break;
            }
            Err(err) => {
                eprintln!(
                    "task postgres connect (attempt {attempt}/{CONNECT_RETRIES}): {err:?} \
                     — is the postgres container up? (docker/compose/base.yml, host port 5434)"
                );
                if attempt < CONNECT_RETRIES {
                    tokio::time::sleep(std::time::Duration::from_secs(CONNECT_RETRY_DELAY_SECS))
                        .await;
                }
            }
        }
    }
    let store = store.expect("task postgres connect: gave up");
    store
        .ensure_default_admin()
        .await
        .expect("seed default admin");
    store
        .ensure_default_board()
        .await
        .expect("seed default workspace/project");
    store
}

/// Postgres-backed implementation of every task repo port. The impls live
/// in the per-table modules (`card`, `comment`, …).
pub struct PgTask {
    pub(crate) store: std::sync::Arc<Store>,
}

impl PgTask {
    pub fn new(store: std::sync::Arc<Store>) -> Self {
        Self { store }
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }
}
