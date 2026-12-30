//! API layer: HTTP transport only. Maps DTOs to the chat use case.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Extension, FromRequestParts, Multipart, Path, Query, Request, State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{self, StatusCode, request::Parts},
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use tokio_stream::wrappers::ReceiverStream;
use utoipa::OpenApi;

mod dot;
mod experience;
mod score_loop;
mod wallet;

use crate::app::task::TaskApp;
use crate::app::{BoardService, ChatUseCase};
use crate::domain::{
    AgentConfigDraft, CancelFlag, CardMove, CardPatch, ChatCmd, NewCard, NewProject, NewWorkspace,
    ResourceService, SearchMode, TOOL_KIND_NAMES, ToolEvent, ToolSet, ToolUse,
};
use crate::infra::claude::auth::{ClaudeAuth, LoginStatus as ClaudeLoginStatus};
use crate::infra::claude::chat as claude_chat;
use crate::infra::client::host_spec::{self, HostSpec};
use crate::infra::codex::auth::{CodexAuth, LoginStatus};
use crate::infra::codex::chat as codex_chat;
use crate::infra::podman::AgentSandbox;
use crate::infra::provider_quota::QuotaBoard;
use crate::infra::search::{PageFetcher, WebSearch};

use crate::infra::zai::chat::{STREAM_EVENT_CAPACITY, StreamEvent, ZaiEngine};
use crate::infra::zai::settings::{SettingsState, ZaiSettings};
use crate::port::inbound::ChatHandling;
use crate::port::outbound::{
    AgentConfigRepo, AgentRun, BoardOps, Fetcher, Inference, ModelEndpoint, ModelEngines,
    ModelSwitch, Runner, Searcher, ThreadEnvs,
};
use prompt_sys::{MAX_PROMPT_CHARS, PromptBuilder, Role as PromptRole};
use std::path::PathBuf;

const DEFAULT_MAX_TOKENS: usize = 512;

/// Shared deps for the Z.ai cloud chat path: same tool loop as the local chat,
/// engine built per request (the UI picks the model per request).
struct ZaiChatDeps {
    searcher: Arc<dyn Searcher>,
    fetcher: Arc<dyn Fetcher>,
    runner: Arc<dyn Runner>,
    models: Arc<dyn ModelSwitch>,
    board: Arc<dyn BoardOps>,
    agents: Arc<dyn AgentConfigRepo>,
    settings: Arc<SettingsState>,
    store: std::sync::Arc<crate::infra::postgres::Store>,
    agent_run: Arc<dyn AgentRun>,
    thread_envs: Arc<dyn ThreadEnvs>,
    /// MEMORY notes: shared per project, own per work tree.
    mem_notes: Arc<dyn crate::port::outbound::MemNoteStore>,
    /// Persists tool artifacts onto the turn's target card.
    resources: Arc<ResourceService>,
    /// Keeps image/HTML tool outputs (see `app::artifact`).
    artifacts: Arc<dyn crate::port::outbound::ArtifactRepo>,
    /// Live chat runs keyed by client run id, for cancellation.
    cancels: CancelRegistry,
    /// Text of turns still running, per thread (survives a page reload).
    live: Arc<crate::app::live_turns::LiveTurns>,
}

/// Registry of in-flight chat runs: run id → cancel flag.
type CancelRegistry = Arc<std::sync::RwLock<std::collections::HashMap<String, CancelFlag>>>;

/// Name of the auto-seeded project skill embedded into agent prompts.
pub const PROJECT_SKILL_NAME: &str = "susutaku-project";
const PROJECT_SKILL_MD: &str = include_str!("../../.agents/skills/susutaku-project/SKILL.md");

/// Seeds (and refreshes) the project skill, then attaches it to every agent
/// that does not have it yet, so every chat embeds the project skill sheet.
pub async fn seed_project_skill(store: &crate::infra::postgres::Store) {
    let body = strip_frontmatter(PROJECT_SKILL_MD);
    let skill_id = match store.list_skills().await {
        Ok(rows) => match rows.iter().find(|s| s.name == PROJECT_SKILL_NAME) {
            Some(row) => {
                if row.body != body {
                    let _ = store.update_skill(row.id, &body).await;
                }
                row.id
            }
            None => match store
                .create_skill(task_rs::NewSkill {
                    name: PROJECT_SKILL_NAME,
                    body: &body,
                })
                .await
            {
                Ok(row) => row.id,
                Err(e) => {
                    tracing::warn!(error = %e, "project skill seed failed");
                    return;
                }
            },
        },
        Err(e) => {
            tracing::warn!(error = %e, "project skill seed failed");
            return;
        }
    };
    for agent in store.list_agents().await.into_iter().flatten() {
        let has = store
            .list_agent_skills(agent.id)
            .await
            .map(|rows| rows.iter().any(|s| s.id == skill_id))
            .unwrap_or(true);
        if !has {
            let _ = store.attach_agent_skill(agent.id, skill_id).await;
        }
    }
}

/// Drops a leading YAML frontmatter block (`---\n...\n---`).
fn strip_frontmatter(md: &str) -> String {
    match md.strip_prefix("---\n") {
        Some(rest) => match rest.split_once("\n---") {
            Some((_, after)) => after.trim_start_matches('\n').trim_start().to_owned(),
            None => md.to_owned(),
        },
        None => md.to_owned(),
    }
}

fn zai_chat_deps<T: ChatHandling + ModelSwitch + 'static>(
    models: Arc<T>,
    runner: Arc<dyn Runner>,
    task_store: std::sync::Arc<crate::infra::postgres::Store>,
    settings: Arc<SettingsState>,
    manager: Arc<manager_rs::manager::Manager>,
    providers: Arc<dyn ModelEngines>,
) -> Arc<ZaiChatDeps> {
    let task_store_for_resources = task_store.clone();
    let engine = models.inference();
    Arc::new(ZaiChatDeps {
        searcher: Arc::new(WebSearch),
        fetcher: Arc::new(PageFetcher),
        runner,
        models: models as Arc<dyn ModelSwitch>,
        board: Arc::new(
            BoardService::new(
                task_store.clone(),
                engine,
                Some(providers),
                Some(Arc::new(crate::app::card_run::WorkTree::new(
                    manager.clone(),
                ))),
            )
            .with_web(routine_web_tools()),
        ),
        agents: Arc::new(crate::infra::postgres::PgTask::new(task_store.clone())),
        settings,
        store: task_store,
        agent_run: Arc::new(crate::infra::manager_run::ManagerRun::new(manager)),
        thread_envs: Arc::new(crate::infra::thread_env::ThreadEnvManager::new()),
        mem_notes: Arc::new(crate::infra::mem_notes::MemNotes::new()),
        artifacts: Arc::new(crate::infra::postgres::PgTask::new(
            task_store_for_resources.clone(),
        )),
        resources: Arc::new(ResourceService::new(Arc::new(
            crate::infra::postgres::PgTask::new(task_store_for_resources),
        ))),
        cancels: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        live: crate::app::live_turns::LiveTurns::new(),
    })
}

#[allow(clippy::too_many_arguments)]
pub fn router<T: ChatHandling + ModelSwitch + 'static>(
    use_case: Arc<T>,
    catalog: Arc<dyn crate::infra::model_client::ModelCatalog>,
    codex_workspace: PathBuf,
    runner: Arc<dyn Runner>,
    task_store: std::sync::Arc<crate::infra::postgres::Store>,
    manager: Arc<manager_rs::manager::Manager>,
    model_cfg: Arc<dyn ModelEndpoint>,
    providers: Arc<crate::infra::providers::ProviderRegistry>,
) -> Router {
    let task_store_for_sched = task_store.clone();
    let chat_store = task_store.clone();
    let login_store = task_store.clone();
    let core = Router::new()
        .route("/api/health", get(health))
        .route("/api/models/select", post(select_model))
        .route("/api/chat", post(chat))
        .route("/api/prompts/render", post(render_prompt))
        .route("/api-docs/openapi.json", get(openapi_json))
        .fallback(not_found)
        .with_state(use_case.clone());
    let models_router = Router::new()
        .route("/api/models", get(models))
        .with_state(catalog);
    let core = core.merge(models_router);
    let providers_router = Router::new()
        .route("/api/providers", get(list_providers))
        .with_state(providers.clone());
    let core = core.merge(providers_router);
    let settings_state = Arc::new(SettingsState::load());
    let manager_router = Router::new()
        .route(
            "/api/manager/agents",
            get(manager_list_agents).post(spawn_agent),
        )
        .route("/api/manager/agents/{agent}/run", post(run_agent_command))
        .route("/api/manager/agents/{agent}/logs", get(agent_logs))
        .route("/api/manager/agents/{agent}/finish", post(finish_agent))
        .route("/api/manager/agents/{agent}/reset", post(reset_agent_jail))
        .route("/api/sandbox/image", get(sandbox_image_status))
        .route("/api/sandbox/image/rebuild", post(sandbox_image_rebuild))
        .route(
            "/api/manager/agents/{agent}/token",
            post(issue_agent_run_token),
        )
        .with_state(ManagerState {
            manager: manager.clone(),
            store: task_store.clone(),
        });
    let core = core.merge(manager_router);
    let machines_router = Router::new()
        .route("/api/machines", get(machines))
        .route("/api/agents/whereis/{agent}", get(agent_whereis))
        .with_state(MachinesState {
            manager: manager.clone(),
        });
    let core = core.merge(machines_router);
    let auth = Router::new()
        .route("/api/auth/codex/start", post(codex_start))
        .route("/api/auth/codex/status", get(codex_status))
        .route("/api/auth/codex/models", get(codex_models))
        .with_state(Arc::new(CodexAuth::new(codex_workspace.clone())));
    // codex chat gets its own state: thread transcript + card context live
    // in the task store, the auth-only state cannot serve them.
    let codex_chat = Router::new()
        .route("/api/chat/codex", post(chat_codex))
        .with_state(Arc::new(CodexChatState {
            auth: Arc::new(CodexAuth::new(codex_workspace.clone())),
            store: task_store.clone(),
        }));
    let claude = Router::new()
        .route("/api/auth/claude/start", post(claude_start))
        .route("/api/auth/claude/callback", post(claude_callback))
        .route("/api/auth/claude/status", get(claude_status))
        .route("/api/chat/claude", post(chat_claude))
        .with_state(Arc::new(ClaudeAuth::new(codex_workspace.clone())));
    crate::app::say_hi::spawn(settings_state.clone());
    let zai_deps = zai_chat_deps(
        use_case.clone(),
        runner,
        task_store.clone(),
        settings_state.clone(),
        manager.clone(),
        providers.clone(),
    );
    let live = zai_deps.live.clone();
    spawn_dot(
        &zai_deps,
        use_case.inference(),
        providers.clone(),
        manager.clone(),
    );
    let settings = Router::new()
        .route(
            "/api/settings/zai",
            get(get_zai_settings).post(set_zai_settings),
        )
        .route("/api/settings/zai/models", post(zai_model_action))
        .route("/api/settings/zai/quota", get(zai_quota))
        .route("/api/settings/zai/hi", post(zai_hi))
        .route(
            "/api/settings/client-env",
            get(get_client_env).post(set_client_env),
        )
        .route(
            "/api/settings/alerts",
            get(get_alert_settings).post(set_alert_settings),
        )
        .route(
            "/api/settings/env-vars",
            get(list_env_vars).put(set_env_var),
        )
        .route("/api/settings/env-vars/{name}", delete(remove_env_var))
        .route(
            "/api/settings/system-prompt",
            get(get_system_prompt).post(set_system_prompt),
        )
        .route(
            "/api/chat/zai",
            post(chat_zai).layer(DefaultBodyLimit::max(ATTACHMENT_MAX_BYTES)),
        )
        .route(
            "/api/chat/zai/stream",
            post(chat_zai_stream).layer(DefaultBodyLimit::max(ATTACHMENT_MAX_BYTES)),
        )
        .route("/api/chat/zai/cancel", post(chat_zai_cancel))
        .route(
            "/api/chat/threads",
            get(list_chat_threads).post(create_chat_thread),
        )
        .route(
            "/api/chat/threads/{id}",
            get(list_chat_messages).delete(delete_chat_thread),
        )
        .route("/api/chat/threads/{id}/compact", post(compact_chat_thread))
        .route("/api/chat/threads/{id}/live", get(live_chat_turns))
        .route("/api/sandbox", get(list_sandboxes))
        .route("/api/sandbox/logs", get(sandbox_logs))
        .route("/api/host", get(host_spec_handler))
        .route("/api/sandbox/purge", post(purge_sandbox))
        .route("/api/sandbox/sweep", post(sweep_sandboxes))
        .with_state(settings_state.clone())
        .layer(Extension(zai_deps));
    let local_settings_router = Router::new()
        .route(
            "/api/settings/local",
            get(get_local_endpoint).put(set_local_endpoint),
        )
        .with_state(Arc::new(LocalSettingsState {
            settings: Arc::new(SettingsState::load()),
            model: model_cfg,
        }));
    let quota = Router::new()
        .route("/api/quota", get(quota_board))
        .with_state(settings_state.clone());
    let engines: std::sync::Arc<dyn ModelEngines> = providers.clone();
    let sched = std::sync::Arc::new(crate::app::schedule_work::spawn(
        std::sync::Arc::new(crate::app::task::build(task_store_for_sched)),
        use_case.inference(),
        Some(engines.clone()),
        Some(std::sync::Arc::new(crate::app::card_run::WorkTree::new(
            manager.clone(),
        ))),
        Some(routine_web_tools()),
    ));
    let engine = use_case.inference();
    with_login(
        core.merge(auth)
            .merge(codex_chat)
            .merge(claude)
            .merge(settings)
            .merge(local_settings_router)
            .merge(quota)
            .merge(task_router(task_state(
                task_store,
                sched,
                engine,
                Some(engines),
                Some(std::sync::Arc::new(crate::app::card_run::WorkTree::new(
                    manager.clone(),
                ))),
            ))),
        login_store,
    )
    .layer(tower_http::trace::TraceLayer::new_for_http())
    .layer(Extension(manager))
    .layer(Extension(chat_store))
    .layer(Extension(live))
}

/// The dot's own chat turns: the same tools and stores as a person's chat,
/// on the short board of `app::dot::DotBoard`. Without a local engine there
/// is no fallback for agents that name no provider, so no dot either.
fn spawn_dot(
    deps: &ZaiChatDeps,
    engine: Option<Arc<dyn Inference>>,
    engines: Arc<dyn ModelEngines>,
    manager: Arc<manager_rs::manager::Manager>,
) {
    use crate::app::dot::{Dot, DotBoard};
    let Some(engine) = engine else {
        return;
    };
    let board = BoardService::new(
        deps.store.clone(),
        Some(engine.clone()),
        Some(engines.clone()),
        Some(Arc::new(crate::app::card_run::WorkTree::new(manager))),
    );
    let skills = crate::domain::SkillService::new(Arc::new(crate::infra::postgres::PgTask::new(
        deps.store.clone(),
    )));
    let chat = ChatUseCase::new(
        deps.searcher.clone(),
        deps.fetcher.clone(),
        deps.runner.clone(),
        engine,
        deps.models.clone(),
        Arc::new(DotBoard(Arc::new(board))),
        deps.agents.clone(),
    )
    .with_agent_run(deps.agent_run.clone())
    .with_thread_envs(deps.thread_envs.clone())
    .with_mem_notes(deps.mem_notes.clone())
    .with_resources(deps.resources.clone())
    .with_artifacts(deps.artifacts.clone())
    .with_skills(Arc::new(skills))
    // its questions wait in the inbox like those of any chat
    .with_approvals(Arc::new(crate::app::approval::StreamApprovals::polled(
        crate::app::approval::global(),
    )))
    .with_engines(engines)
    .unattended();
    Dot::new(deps.store.clone(), chat, deps.live.clone()).spawn();
}

fn task_router(state: TaskStore) -> Router {
    Router::new()
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/bootstrap", get(bootstrap))
        .route("/api/auth/change-password", post(change_password))
        .route("/api/auth/users", get(list_users).post(create_user))
        .route("/api/auth/usernames", get(list_usernames))
        .route(
            "/api/workspaces",
            get(list_workspaces).post(create_workspace),
        )
        .route("/api/workspaces/{id}", delete(delete_workspace))
        .route(
            "/api/workspaces/{id}/projects",
            get(list_projects).post(create_project),
        )
        .route("/api/projects/{id}", delete(delete_project))
        .route("/api/projects/{id}/repo", put(set_project_repo))
        .route("/api/projects/{id}/agents", get(project_agents))
        .route("/api/agent-results", post(agent_results))
        .route("/api/task/cards", get(list_cards).post(create_card))
        .route("/api/tasks", get(list_tasks).post(create_task))
        .route("/api/tasks/{id}", get(get_task))
        .route("/api/tasks/{id}/status", patch(set_task_status))
        .route("/api/task/cards/{id}", delete(remove_card).put(update_card))
        .route("/api/task/cards/{id}/move", post(move_card))
        .route(
            "/api/task/cards/{id}/comments",
            get(list_comments).post(add_comment),
        )
        .route("/api/task/cards/{id}/agent", get(get_agent).put(set_agent))
        .route("/api/task/cards/{id}/runs", get(list_card_runs))
        .route("/api/tasks/{id}/events", get(list_card_events))
        .route("/api/task/cards/{id}/resources", get(list_card_resources))
        .route("/api/task/cards/{id}/image", put(set_card_image))
        .route("/api/task/cards/{id}/run", post(run_card))
        .route("/api/task/cards/{id}/retry", post(retry_card_run))
        .route("/api/task/cards/{id}/cancel", post(cancel_card_run))
        .route("/api/task/cards/{id}/schedule", put(set_card_schedule))
        .route("/api/runs/active", get(list_active_runs))
        .route("/api/cronjobs", get(list_cronjobs))
        .route("/api/routines", get(list_routines).post(create_routine))
        .route(
            "/api/routines/{id}",
            axum::routing::put(update_routine).delete(delete_routine),
        )
        .route("/api/routines/{id}/run", post(run_routine_now))
        .route("/api/routines/{id}/runs", get(list_routine_runs))
        .route(
            "/api/settings/search",
            get(get_search_engine).put(put_search_engine),
        )
        .route("/api/settings/search/test", post(test_search_engine))
        .route(
            "/api/settings/default-agent",
            get(get_default_agent).put(put_default_agent),
        )
        .route(
            "/api/settings/sandbox",
            get(get_sandbox_limits).put(put_sandbox_limits),
        )
        .route(
            "/api/mcp/servers",
            get(list_mcp_servers).put(put_mcp_server),
        )
        .route("/api/mcp/servers/{name}", delete(delete_mcp_server))
        .route("/api/mcp/servers/{name}/test", post(test_mcp_server))
        .route(
            "/api/mcp/servers/{name}/oauth",
            post(start_mcp_oauth).delete(disconnect_mcp_oauth),
        )
        .route("/api/mcp/oauth/finish", post(finish_mcp_oauth))
        .route(MCP_OAUTH_CALLBACK_ROUTE, get(mcp_oauth_callback))
        .route("/api/activity", get(list_activity))
        .route("/api/agent-sessions", get(list_agent_sessions))
        .route(
            "/api/agent-sessions/{id}/context",
            get(agent_session_context),
        )
        .route("/api/artifacts", get(list_artifacts))
        .route("/api/artifacts/delete", post(delete_artifacts))
        .route("/api/artifacts/{id}", delete(delete_artifact))
        .route("/api/artifacts/{id}/raw", get(artifact_raw))
        .route(
            "/api/files",
            get(list_files).patch(rename_file).delete(delete_file),
        )
        .route("/api/files/raw", get(file_raw))
        .route("/api/files/dir", post(create_file_dir))
        .route(
            "/api/files/content",
            post(upload_file).layer(DefaultBodyLimit::max(crate::infra::files::FILE_MAX_BYTES)),
        )
        .route("/api/notifications", get(list_notifications))
        .route("/api/notifications/read-all", post(read_all_notifications))
        .route("/api/notifications/{id}/read", post(read_notification))
        .route("/api/events", get(events_ws))
        .route(
            "/api/attachments",
            get(list_attachments)
                .post(upload_attachment)
                .delete(delete_attachment)
                .layer(DefaultBodyLimit::max(ATTACHMENT_MAX_BYTES)),
        )
        .route("/api/attachments/file", get(serve_attachment))
        .route("/api/agents", get(list_agents).post(create_agent))
        .route("/api/approvals", get(list_approvals))
        .route("/api/approvals/inbox", get(approvals_inbox))
        .route("/api/approvals/requests", get(list_approval_requests))
        .route("/api/approvals/requests/{id}", post(answer_request))
        .route("/api/permissions/check", post(check_permissions))
        .route("/api/approvals/{id}", post(answer_approval))
        .route("/api/tasks/{id}/approval", post(answer_card_approval))
        .route("/api/tasks/{id}/message", post(send_card_message))
        .route(
            "/api/agents/{id}",
            put(update_agent_cfg).delete(remove_agent_cfg),
        )
        .route("/api/agents/{id}/env", get(agent_env).put(set_agent_env))
        .route("/api/agents/{id}/github", delete(disconnect_agent_github))
        .route(
            "/api/agents/{id}/github/connect",
            post(connect_agent_github),
        )
        .route("/api/agents/{id}/github/poll", post(poll_agent_github))
        .route(
            "/api/settings/github",
            get(get_github_app).put(put_github_app),
        )
        .route("/api/skills", get(list_skills).post(create_skill))
        .route("/api/skills/{id}", put(update_skill).delete(remove_skill))
        .route(
            "/api/agents/{id}/skills",
            get(list_agent_skills).post(attach_agent_skill),
        )
        .route(
            "/api/agents/{id}/skills/{skill_id}",
            delete(detach_agent_skill),
        )
        .merge(wallet::routes())
        .merge(dot::routes())
        .merge(experience::routes())
        .merge(score_loop::routes())
        .with_state(state)
}

/// Bearer-token auth extractor: resolves the session to a user.
struct AuthUser(task_rs::UserRow);

const BEARER_PREFIX: &str = "Bearer ";
const UNAUTHORIZED_MSG: &str = "unauthorized";
const FORBIDDEN_MSG: &str = "forbidden";
const PASSWORD_CHANGE_REQUIRED_MSG: &str = "password change required";
const CHANGE_PASSWORD_PATH: &str = "/api/auth/change-password";
const LOGOUT_PATH: &str = "/api/auth/logout";
/// Every route under this prefix needs a logged-in user, except [`OPEN_ROUTES`].
pub const API_PREFIX: &str = "/api/";
/// Routes reachable without a user login. Each one has its own check or
/// nothing to protect: login and bootstrap, the first-user signup
/// (`create_user` decides), the events socket (token in its query), agent
/// results (a run ticket) and the MCP OAuth callback (single-use `state`).
pub const OPEN_ROUTES: &[&str] = &[
    "/api/health",
    "/api/auth/login",
    "/api/auth/bootstrap",
    "/api/auth/users",
    "/api/events",
    "/api/agent-results",
    MCP_OAUTH_CALLBACK_ROUTE,
];

/// Wrap `router` so every `/api/` route outside [`OPEN_ROUTES`] needs a valid
/// bearer token.
pub fn with_login(router: Router, store: std::sync::Arc<crate::infra::postgres::Store>) -> Router {
    router.layer(axum::middleware::from_fn_with_state(store, require_login))
}

/// Default-deny login check for the whole API: a handler that forgets its
/// `AuthUser` is still never reachable anonymously. Role checks stay in the
/// handlers.
async fn require_login(
    State(store): State<std::sync::Arc<crate::infra::postgres::Store>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path();
    if !path.starts_with(API_PREFIX) || OPEN_ROUTES.contains(&path) {
        return next.run(req).await;
    }
    match bearer_user(req.headers(), path, &store).await {
        Ok(_) => next.run(req).await,
        Err(e) => e.into_response(),
    }
}
const ATTACHMENTS_DIR: &str = "attachments";
const ATTACHMENT_UPLOAD_PREFIX: &str = "upload-";
const ATTACHMENT_FIELD: &str = "file";
const ATTACHMENT_DEFAULT_NAME: &str = "image";
const ATTACHMENT_MAX_BYTES: usize = 32 * 1024 * 1024;
const ATTACHMENT_PATH_QUERY: &str = "path";
const ATTACHMENT_CARD_QUERY: &str = "card_id";

#[derive(serde::Serialize, utoipa::ToSchema, Clone)]
struct AttachmentCardRef {
    id: i64,
    title: String,
    project_id: Option<i64>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct AttachmentInfo {
    path: String,
    name: String,
    size: i64,
    modified: Option<String>,
    cards: Vec<AttachmentCardRef>,
}

const ATTACHMENT_CHAT_PREFIX: &str = "chat-";
const DATA_URL_PREFIX: &str = "data:";

/// Persist a chat image (data URL) into the attachments tree so it shows up
/// on the attachments page. Best-effort: a failure is logged and ignored.
fn store_chat_image(data_url: &str) {
    const B64_SEP: &str = ";base64,";
    let Some((head, data)) = data_url.split_once(B64_SEP) else {
        return;
    };
    let mime = head.strip_prefix(DATA_URL_PREFIX).unwrap_or("image/png");
    use base64::Engine as _;
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let ext = match mime {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    };
    let dir = format!("{ATTACHMENTS_DIR}/{ATTACHMENT_UPLOAD_PREFIX}{nanos}");
    let path = format!("{dir}/{ATTACHMENT_CHAT_PREFIX}{nanos}.{ext}");
    tokio::spawn(async move {
        if tokio::fs::create_dir_all(&dir).await.is_err() {
            return;
        }
        if tokio::fs::write(&path, &bytes).await.is_ok() {
            crate::app::events::publish(crate::app::events::EventKind::Attachment);
        } else {
            tracing::warn!("failed to store chat image {path}");
        }
    });
}

/// A card "holds" an attachment when the attachment path appears in the
/// card title, description, or agent state JSON.
fn cards_holding(path: &str, cards: &[task_rs::CardRow]) -> Vec<AttachmentCardRef> {
    cards
        .iter()
        .filter(|c| {
            c.title.contains(path)
                || c.description.contains(path)
                || c.agent_state.as_deref().is_some_and(|s| s.contains(path))
        })
        .map(|c| AttachmentCardRef {
            id: c.id,
            title: c.title.clone(),
            project_id: c.project_id,
        })
        .collect()
}

/// Reject paths outside the uploads tree or containing traversal segments.
fn safe_attachment_path(raw: &str) -> Option<String> {
    let prefix = format!("{ATTACHMENTS_DIR}/{ATTACHMENT_UPLOAD_PREFIX}");
    if !raw.starts_with(&prefix) || raw.split('/').any(|seg| seg == ".." || seg.is_empty()) {
        return None;
    }
    Some(raw.to_string())
}

fn attachment_mime(name: &str) -> &'static str {
    const MIME_PNG: &str = "image/png";
    const MIME_JPEG: &str = "image/jpeg";
    const MIME_GIF: &str = "image/gif";
    const MIME_WEBP: &str = "image/webp";
    const MIME_PDF: &str = "application/pdf";
    const MIME_TEXT: &str = "text/plain; charset=utf-8";
    const MIME_OCTET: &str = "application/octet-stream";
    let ext = name.rsplit('.').next().unwrap_or("");
    match ext {
        "png" => MIME_PNG,
        "jpg" | "jpeg" => MIME_JPEG,
        "gif" => MIME_GIF,
        "webp" => MIME_WEBP,
        "pdf" => MIME_PDF,
        "txt" | "md" | "csv" | "json" | "log" => MIME_TEXT,
        _ => MIME_OCTET,
    }
}

/// Cards linked to an attachment via `card_attachments`, keyed by path.
async fn attachment_link_cards(
    state: &TaskStore,
    cards: &[task_rs::CardRow],
) -> Result<std::collections::HashMap<String, Vec<AttachmentCardRef>>, ApiError> {
    let linked = crate::infra::postgres::attachment::linked_cards(&state.store, cards)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(linked
        .into_iter()
        .map(|(path, rows)| {
            (
                path,
                rows.into_iter()
                    .map(|c| AttachmentCardRef {
                        id: c.id,
                        title: c.title,
                        project_id: c.project_id,
                    })
                    .collect(),
            )
        })
        .collect())
}

#[utoipa::path(
    get,
    path = "/api/attachments",
    responses((status = 200, body = [AttachmentInfo]), (status = 403, body = str))
)]
async fn list_attachments(
    State(state): State<TaskStore>,
    user: AuthUser,
) -> Result<Json<Vec<AttachmentInfo>>, ApiError> {
    require_edit(&user)?;
    let cards = state
        .store
        .list(None)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let linked = attachment_link_cards(&state, &cards).await?;
    let mut out = Vec::new();
    let root = std::path::Path::new(ATTACHMENTS_DIR);
    if !root.exists() {
        return Ok(Json(out));
    }
    let mut dirs = tokio::fs::read_dir(root)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    while let Some(dir) = dirs
        .next_entry()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        if !dir.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let mut files = tokio::fs::read_dir(dir.path())
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        while let Some(file) = files
            .next_entry()
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
        {
            if !file.file_type().await.map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let path = file
                .path()
                .to_string_lossy()
                .trim_start_matches("./")
                .to_string();
            let meta = file
                .metadata()
                .await
                .map_err(|e| ApiError::internal(e.to_string()))?;
            let modified = meta.modified().ok().and_then(|t| {
                let secs = t
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or_default();
                chrono::DateTime::from_timestamp_secs(secs as i64).map(|dt| dt.to_rfc3339())
            });
            let mut held = cards_holding(&path, &cards);
            if let Some(refs) = linked.get(&path) {
                for r in refs {
                    if !held.iter().any(|h| h.id == r.id) {
                        held.push(r.clone());
                    }
                }
            }
            out.push(AttachmentInfo {
                cards: held,
                name: file.file_name().to_string_lossy().to_string(),
                path,
                size: meta.len() as i64,
                modified,
            });
        }
    }
    out.sort_by(|a, b| b.path.cmp(&a.path));
    Ok(Json(out))
}

#[utoipa::path(
    delete,
    path = "/api/attachments",
    responses((status = 200), (status = 400, body = str), (status = 403, body = str), (status = 404, body = str))
)]
async fn delete_attachment(
    State(state): State<TaskStore>,
    user: AuthUser,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<StatusCode, ApiError> {
    require_edit(&user)?;
    let raw = params
        .get(ATTACHMENT_PATH_QUERY)
        .ok_or_else(|| ApiError::bad_request("missing path"))?
        .clone();
    let path = safe_attachment_path(&raw)
        .ok_or_else(|| ApiError::bad_request("invalid attachment path"))?;
    tokio::fs::remove_file(&path)
        .await
        .map_err(|_| ApiError::not_found(ApiError::NOT_FOUND_MSG))?;
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = tokio::fs::remove_dir(parent).await;
    }
    let _ = crate::infra::postgres::attachment::delete_links(&state.store, &path).await;
    crate::app::events::publish(crate::app::events::EventKind::Attachment);
    Ok(StatusCode::OK)
}

#[utoipa::path(
    get,
    path = "/api/attachments/file",
    params(("path" = String, Query)),
    responses((status = 200, body = Vec<u8>), (status = 400, body = str), (status = 403, body = str), (status = 404, body = str))
)]
async fn serve_attachment(
    _user: AuthUser,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let raw = params
        .get(ATTACHMENT_PATH_QUERY)
        .ok_or_else(|| ApiError::bad_request("missing path"))?
        .clone();
    let path = safe_attachment_path(&raw)
        .ok_or_else(|| ApiError::bad_request("invalid attachment path"))?;
    let data = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError::not_found(ApiError::NOT_FOUND_MSG))?;
    let name = std::path::Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| ATTACHMENT_DEFAULT_NAME.to_string());
    Ok((
        [
            (http::header::CONTENT_TYPE, attachment_mime(&name)),
            (http::header::CONTENT_DISPOSITION, "inline"),
        ],
        data,
    )
        .into_response())
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct UploadReply {
    path: String,
}

fn sanitize_name(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        ATTACHMENT_DEFAULT_NAME.to_string()
    } else {
        clean
    }
}

#[utoipa::path(
    post,
    path = "/api/attachments",
    responses((status = 200, body = UploadReply), (status = 400, body = str), (status = 403, body = str))
)]
async fn upload_attachment(
    State(state): State<TaskStore>,
    user: AuthUser,
    Query(params): Query<std::collections::HashMap<String, String>>,
    mut form: Multipart,
) -> Result<Json<UploadReply>, ApiError> {
    require_edit(&user)?;
    let link_card = match params.get(ATTACHMENT_CARD_QUERY) {
        Some(raw) => Some(
            raw.parse::<i64>()
                .map_err(|_| ApiError::bad_request("invalid card_id"))?,
        ),
        None => None,
    };
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        if field.name() != Some(ATTACHMENT_FIELD) {
            continue;
        }
        let name = sanitize_name(field.file_name().unwrap_or(ATTACHMENT_DEFAULT_NAME));
        let data = field
            .bytes()
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = format!("{ATTACHMENTS_DIR}/{ATTACHMENT_UPLOAD_PREFIX}{nanos}");
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let path = format!("{dir}/{name}");
        tokio::fs::write(&path, &data)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Some(card_id) = link_card {
            crate::infra::postgres::attachment::link(&state.store, card_id, &path, &name)
                .await
                .map_err(|e| ApiError::internal(e.to_string()))?;
        }
        crate::app::events::publish(crate::app::events::EventKind::Attachment);
        return Ok(Json(UploadReply { path }));
    }
    Err(ApiError::bad_request("missing upload field"))
}

impl FromRequestParts<TaskStore> for AuthUser {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        store: &TaskStore,
    ) -> Result<Self, Self::Rejection> {
        bearer_user(&parts.headers, parts.uri.path(), &store.store)
            .await
            .map_err(|e| e.into_response())
    }
}

/// The user behind the request's bearer token; also usable on routers whose
/// state is not [`TaskStore`].
async fn bearer_user(
    headers: &http::HeaderMap,
    path: &str,
    store: &std::sync::Arc<crate::infra::postgres::Store>,
) -> Result<AuthUser, ApiError> {
    let unauthorized = || ApiError(UNAUTHORIZED_MSG.to_string(), StatusCode::UNAUTHORIZED);
    let header = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX))
        .ok_or_else(unauthorized)?;
    let user = store
        .auth(header)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(unauthorized)?;
    // Forced password change blocks everything except the change itself and logout.
    if user.must_change_password && path != CHANGE_PASSWORD_PATH && path != LOGOUT_PATH {
        return Err(ApiError(
            PASSWORD_CHANGE_REQUIRED_MSG.to_string(),
            StatusCode::FORBIDDEN,
        ));
    }
    Ok(AuthUser(user))
}

fn require_edit(user: &AuthUser) -> Result<(), ApiError> {
    let role = parse_role(&user.0.role)?;
    role.can_edit()
        .then_some(())
        .ok_or_else(|| ApiError(FORBIDDEN_MSG.to_string(), StatusCode::FORBIDDEN))
}

/// Routines are owner-handled: create/edit/run/delete need the owner role;
/// viewers may list.
fn require_owner(user: &AuthUser) -> Result<(), ApiError> {
    let role = parse_role(&user.0.role)?;
    if role == task_rs::Role::Owner {
        Ok(())
    } else {
        Err(ApiError(FORBIDDEN_MSG.to_string(), StatusCode::FORBIDDEN))
    }
}

/// Bearer-token auth extractor for agents: resolves a run ticket.
struct AuthAgent(task_rs::AgentRunTokenRow);

impl FromRequestParts<TaskStore> for AuthAgent {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        store: &TaskStore,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix(BEARER_PREFIX))
            .filter(|t| t.starts_with(task_rs::TOKEN_PREFIX))
            .ok_or_else(|| (StatusCode::UNAUTHORIZED, UNAUTHORIZED_MSG).into_response())?;
        let row = store
            .store
            .resolve_agent_token(token)
            .await
            .map_err(|e| ApiError::internal(e.to_string()).into_response())?
            .ok_or_else(|| (StatusCode::UNAUTHORIZED, UNAUTHORIZED_MSG).into_response())?;
        Ok(AuthAgent(row))
    }
}

/// Validates the per-agent tool allow-list (search|fetch|shell|board).
fn valid_tools(names: &[String]) -> Result<Vec<String>, ApiError> {
    ToolSet::from_names(names)
        .map(|_| names.to_vec())
        .map_err(ApiError::bad_request)
}

async fn auth_from_headers(
    state: &TaskStore,
    headers: &http::HeaderMap,
) -> Result<AuthUser, ApiError> {
    let token = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX))
        .ok_or_else(|| ApiError(UNAUTHORIZED_MSG.to_string(), StatusCode::UNAUTHORIZED))?;
    state
        .store
        .auth(token)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map(AuthUser)
        .ok_or_else(|| ApiError(UNAUTHORIZED_MSG.to_string(), StatusCode::UNAUTHORIZED))
}

fn require_users(user: &AuthUser) -> Result<(), ApiError> {
    let role = parse_role(&user.0.role)?;
    role.can_manage_users()
        .then_some(())
        .ok_or_else(|| ApiError(FORBIDDEN_MSG.to_string(), StatusCode::FORBIDDEN))
}

fn parse_role(role: &str) -> Result<task_rs::Role, ApiError> {
    role.parse()
        .map_err(|e: task_rs::StoreError| ApiError::internal(e.to_string()))
}

#[utoipa::path(
    post,
    path = "/api/auth/login",
    request_body = LoginRequest,
    responses((status = 200, body = LoginReply), (status = 401, body = str))
)]
async fn login(
    State(state): State<TaskStore>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<LoginReply>, ApiError> {
    let token = state
        .store
        .login(&req.username, &req.password)
        .await
        .map_err(store_err)?;
    let user = match &token {
        Some(t) => state.store.auth(t).await.map_err(store_err)?,
        None => None,
    };
    let user = user.ok_or(ApiError(
        UNAUTHORIZED_MSG.to_string(),
        StatusCode::UNAUTHORIZED,
    ))?;
    Ok(Json(LoginReply {
        token: token.unwrap_or_default(),
        username: user.username,
        role: user.role,
        must_change_password: user.must_change_password,
    }))
}

#[utoipa::path(
    post,
    path = "/api/auth/change-password",
    request_body = ChangePasswordRequest,
    responses((status = 200, body = str), (status = 400, body = str), (status = 401, body = str))
)]
async fn change_password(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<&'static str, ApiError> {
    state
        .store
        .change_password(user.0.id, &req.old_password, &req.new_password)
        .await
        .map_err(|e| match e {
            task_rs::StoreError::PasswordTooShort | task_rs::StoreError::BadCredentials => {
                ApiError::bad_request(e.to_string())
            }
            other => ApiError::internal(other.to_string()),
        })?;
    Ok("ok")
}

#[utoipa::path(post, path = "/api/auth/logout", responses((status = 200, body = str)))]
async fn logout(
    State(state): State<TaskStore>,
    parts: axum::extract::RawQuery,
    req: Request,
) -> &'static str {
    let _ = parts;
    let token = req
        .headers()
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX));
    if let Some(token) = token {
        let _ = state.store.logout(token).await;
    }
    "ok"
}

#[utoipa::path(get, path = "/api/auth/bootstrap", responses((status = 200, body = BootstrapReply)))]
async fn bootstrap(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<BootstrapReply>, ApiError> {
    let count = state.store.user_count().await.map_err(store_err)?;
    Ok(Json(BootstrapReply {
        needs_setup: count == 0,
    }))
}

/// Usernames only, for any signed-in user: editors pick card assignees
/// from it. Roles and ids stay behind the admin-only `/api/auth/users`.
#[utoipa::path(get, path = "/api/auth/usernames", responses((status = 200, body = [String])))]
async fn list_usernames(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<String>>, ApiError> {
    let users = state.store.list_users().await.map_err(store_err)?;
    Ok(Json(users.into_iter().map(|u| u.username).collect()))
}

#[utoipa::path(get, path = "/api/auth/users", responses((status = 200, body = [UserDto]), (status = 403, body = str)))]
async fn list_users(
    State(state): State<TaskStore>,
    user: AuthUser,
) -> Result<Json<Vec<UserDto>>, ApiError> {
    require_users(&user)?;
    let users = state.store.list_users().await.map_err(store_err)?;
    Ok(Json(users.into_iter().map(UserDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/auth/users",
    request_body = CreateUserRequest,
    responses((status = 200, body = UserDto), (status = 400, body = str), (status = 403, body = str))
)]
async fn create_user(
    State(state): State<TaskStore>,
    headers: http::HeaderMap,
    Json(req): Json<CreateUserRequest>,
) -> Result<Json<UserDto>, ApiError> {
    // Bootstrap: with zero users, an unauthenticated call creates the owner.
    // The header is parsed manually (not via AuthUser) because the extractor
    // would 401 before the zero-user check could ever run.
    let needs_setup = state.store.user_count().await.map_err(store_err)? == 0;
    if !needs_setup {
        let user = auth_from_headers(&state, &headers).await?;
        require_users(&user)?;
    }
    let role = parse_role(&req.role)?;
    let role = if needs_setup {
        task_rs::Role::Owner
    } else {
        role
    };
    let row = state
        .store
        .create_user(&task_rs::NewUser {
            username: &req.username,
            password: &req.password,
            role,
        })
        .await
        .map_err(|e| match e {
            task_rs::StoreError::UsernameTaken | task_rs::StoreError::PasswordTooShort => {
                ApiError::bad_request(e.to_string())
            }
            other => ApiError::internal(other.to_string()),
        })?;
    record_activity(
        &state.store,
        "user",
        format!("created user {}", row.username),
    )
    .await;
    Ok(Json(UserDto::from(row)))
}

#[utoipa::path(get, path = "/api/health", responses((status = 200, body = &str)))]
async fn health() -> &'static str {
    "ok"
}

#[utoipa::path(
    post,
    path = "/api/prompts/render",
    request_body = RenderPromptRequest,
    responses((status = 200, body = RenderPromptReply), (status = 400, body = str))
)]
async fn render_prompt(
    Json(req): Json<RenderPromptRequest>,
) -> Result<Json<RenderPromptReply>, ApiError> {
    let prompt = build_prompt(&req.sections)?;
    Ok(Json(RenderPromptReply {
        rendered: prompt.render(),
        chars: prompt.len(),
        max_chars: MAX_PROMPT_CHARS,
    }))
}

async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

/// Every model provider (local, z.ai, Claude, Codex) with its status and the
/// `provider:model` values an agent can use.
#[utoipa::path(get, path = "/api/providers", responses((status = 200, body = [crate::infra::providers::ProviderInfo])))]
async fn list_providers(
    State(providers): State<Arc<crate::infra::providers::ProviderRegistry>>,
) -> Json<Vec<crate::infra::providers::ProviderInfo>> {
    Json(
        tokio::task::spawn_blocking(move || providers.list())
            .await
            .unwrap_or_default(),
    )
}

#[utoipa::path(get, path = "/api/models", responses((status = 200, body = [ModelInfo])))]
async fn models(
    State(catalog): State<Arc<dyn crate::infra::model_client::ModelCatalog>>,
) -> Result<Json<Vec<ModelInfo>>, ApiError> {
    let models = catalog.list().map_err(ApiError::internal)?;
    Ok(Json(
        models
            .iter()
            .map(|m| ModelInfo {
                name: m.name.clone(),
                loadable: m.loadable,
                bytes: m.bytes,
                engine: m.engine.clone(),
                selected: m.selected,
            })
            .collect(),
    ))
}

#[utoipa::path(
    post,
    path = "/api/models/select",
    request_body = SelectRequest,
    responses((status = 200, body = SelectReply), (status = 400, body = str))
)]
async fn select_model<T: ModelSwitch>(
    State(use_case): State<Arc<T>>,
    Json(req): Json<SelectRequest>,
) -> Result<Json<SelectReply>, ApiError> {
    use_case.select(&req.name).map_err(ApiError::bad_request)?;
    Ok(Json(SelectReply { selected: req.name }))
}

#[utoipa::path(
    post,
    path = "/api/chat",
    request_body = ChatRequest,
    responses((status = 200, body = ChatReply), (status = 500, body = str))
)]
async fn chat<T: ChatHandling>(
    Extension(manager): Extension<Arc<manager_rs::manager::Manager>>,
    Extension(store): Extension<Arc<crate::infra::postgres::Store>>,
    State(use_case): State<Arc<T>>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ChatRequest>,
) -> Result<Json<ChatReply>, ApiError> {
    let board_token = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX))
        .map(str::to_string);
    note_chat_agent(
        manager.clone(),
        req.agent.clone(),
        req.thread_id,
        &req.message,
    )
    .await;
    // The thread's earlier turns travel in the prompt; this turn is saved
    // to the thread so the next one (and a reloaded page) has it.
    let history = thread_history(&store, req.thread_id).await;
    if let Some(thread_id) = req.thread_id {
        persist_user_message(&store, thread_id, &req.message).await;
    }
    let outcome = use_case
        .execute(ChatCmd {
            message: req.message,
            mode: SearchMode::parse(req.search.as_deref()),
            max_tokens: req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            think: req.think.unwrap_or(false),
            board_token,
            agent: req.agent.clone(),
            model: req.model.clone(),
            image: None,
            thread_id: req.thread_id.map(|id| id.to_string()),
            history,
            card_id: req.card_id,
            project_id: req.project_id,
        })
        .await
        .map_err(ApiError::internal)?;
    note_chat_reply(manager, req.agent, req.thread_id, &outcome.text).await;
    if let Some(thread_id) = req.thread_id {
        persist_reply(&store, thread_id, &outcome.text).await;
    }
    let tools: Vec<ToolUseDto> = outcome.tools.iter().map(ToolUseDto::from_use).collect();
    Ok(Json(ChatReply {
        model: outcome.model,
        reply: outcome.text,
        searched: outcome.searched,
        tools,
        prompt_tokens: outcome.stats.prompt_tokens,
        prompt_tps: outcome.stats.prompt_tps(),
        decode_tokens: outcome.stats.decode_tokens,
        decode_tps: outcome.stats.decode_tps(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/auth/codex/start",
    responses((status = 200, body = CodexStartReply), (status = 500, body = str))
)]
async fn codex_start(
    State(auth): State<Arc<CodexAuth>>,
) -> Result<Json<CodexStartReply>, ApiError> {
    let authorize_url = auth.start().await.map_err(ApiError::bad_request)?;
    Ok(Json(CodexStartReply { authorize_url }))
}

#[utoipa::path(
    get,
    path = "/api/auth/codex/status",
    responses((status = 200, body = CodexStatusReply))
)]
async fn codex_status(State(auth): State<Arc<CodexAuth>>) -> Json<CodexStatusReply> {
    let (status, error) = match auth.status() {
        LoginStatus::LoggedIn => (CodexTokenStatus::LoggedIn, None),
        LoginStatus::Expired => (CodexTokenStatus::Expired, None),
        LoginStatus::Missing => (CodexTokenStatus::Missing, None),
        LoginStatus::AwaitingLogin => (CodexTokenStatus::AwaitingLogin, None),
        LoginStatus::Failed(e) => (CodexTokenStatus::Failed, Some(e)),
    };
    let cli_available = codex_cli::check_available().is_ok();
    Json(CodexStatusReply {
        status,
        cli_available,
        error,
    })
}

#[utoipa::path(
    get,
    path = "/api/auth/codex/models",
    responses((status = 200, body = [CodexModelInfo]))
)]
async fn codex_models() -> Json<Vec<CodexModelInfo>> {
    Json(
        codex_cli::list_models(&crate::infra::codex::auth::codex_home())
            .iter()
            .map(|m| CodexModelInfo {
                id: m.slug.clone(),
                label: m.display_name.clone(),
            })
            .collect(),
    )
}

/// Codex chat state: auth/workspace plus the task store serving thread
/// transcript and card snapshots.
struct CodexChatState {
    auth: Arc<CodexAuth>,
    store: std::sync::Arc<crate::infra::postgres::Store>,
}

const CODEX_HISTORY_MAX_MSGS: usize = 20;
const CODEX_HISTORY_MSG_MAX_CHARS: usize = 2000;

/// Build the one-shot codex prompt: thread transcript, card snapshot and
/// the new message (codex exec has no server-side session).
async fn codex_prompt(
    store: &crate::infra::postgres::Store,
    req: &CodexChatRequest,
) -> Result<String, ApiError> {
    let mut context = String::new();
    if let Some(card_id) = req.card_id {
        if let Ok(Some(card)) = store.get(card_id).await {
            context.push_str(&format!(
                "TASK CONTEXT\ncard #{} [{}]: {}\n{}\n",
                card.id, card.column_id, card.title, card.description
            ));
        }
    }
    let mut history = String::new();
    if let Some(thread_id) = req.thread_id {
        let msgs = store
            .list_chat_messages(thread_id)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        for m in msgs.iter().rev().take(CODEX_HISTORY_MAX_MSGS).rev() {
            let text: String = m.text.chars().take(CODEX_HISTORY_MSG_MAX_CHARS).collect();
            history.push_str(&format!("{}: {}\n", m.role, text));
        }
    }
    Ok(codex_chat::build_prompt(&history, &context, &req.message))
}

#[utoipa::path(
    post,
    path = "/api/chat/codex",
    request_body = CodexChatRequest,
    responses((status = 200, body = ChatReply), (status = 500, body = str))
)]
async fn chat_codex(
    State(state): State<Arc<CodexChatState>>,
    Json(req): Json<CodexChatRequest>,
) -> Result<Json<ChatReply>, ApiError> {
    const ZERO_TPS: f64 = 0.0;
    let model = req.model.clone().filter(|m| !m.is_empty());
    let workspace = state.auth.workspace().to_path_buf();
    let chat_model = model.clone();
    // codex exec is one-shot: thread memory and card grounding must travel
    // inside the prompt.
    let prompt = codex_prompt(&state.store, &req).await?;
    let reply = tokio::task::spawn_blocking(move || {
        codex_chat::chat(&prompt, chat_model.as_deref(), &workspace)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(ApiError::internal)?;
    if let Some(thread_id) = req.thread_id {
        persist_user_message(&state.store, thread_id, &req.message).await;
        persist_reply(&state.store, thread_id, &reply).await;
    }
    Ok(Json(ChatReply {
        model,
        reply,
        searched: false,
        tools: Vec::new(),
        prompt_tokens: 0,
        prompt_tps: ZERO_TPS,
        decode_tokens: 0,
        decode_tps: ZERO_TPS,
    }))
}

#[utoipa::path(
    get,
    path = "/api/settings/zai",
    responses((status = 200, body = ZaiSettingsReply))
)]
async fn get_zai_settings(State(state): State<Arc<SettingsState>>) -> Json<ZaiSettingsReply> {
    Json(zai_reply(&state.zai()))
}

#[utoipa::path(
    post,
    path = "/api/settings/zai",
    request_body = ZaiSettingsRequest,
    responses((status = 200, body = ZaiSettingsReply), (status = 500, body = str))
)]
async fn set_zai_settings(
    State(state): State<Arc<SettingsState>>,
    Json(req): Json<ZaiSettingsRequest>,
) -> Result<Json<ZaiSettingsReply>, ApiError> {
    state
        .set_zai(req.api_key, req.model)
        .map_err(ApiError::internal)?;
    if req.say_hi_time.is_some() || req.say_hi_interval_mins.is_some() || req.timezone.is_some() {
        state
            .set_zai_schedule(
                req.say_hi_time.flatten(),
                req.say_hi_interval_mins.flatten(),
                req.timezone.flatten(),
            )
            .map_err(ApiError::bad_request)?;
    }
    Ok(Json(zai_reply(&state.zai())))
}

fn zai_reply(zai: &ZaiSettings) -> ZaiSettingsReply {
    ZaiSettingsReply {
        api_key_set: zai.api_key.is_some(),
        model: zai.model.clone().unwrap_or_default(),
        models: zai
            .models
            .iter()
            .map(|m| ZaiModelReply {
                model: m.model.clone(),
                api_key_set: m.key().is_some(),
            })
            .collect(),
        say_hi_time: zai.say_hi_time.clone(),
        say_hi_interval_mins: zai.say_hi_interval_mins,
        timezone: zai.timezone.clone(),
    }
}

#[utoipa::path(
    post,
    path = "/api/settings/zai/models",
    request_body = ZaiModelAction,
    responses((status = 200, body = ZaiSettingsReply), (status = 400, body = str))
)]
async fn zai_model_action(
    State(state): State<Arc<SettingsState>>,
    Json(action): Json<ZaiModelAction>,
) -> Result<Json<ZaiSettingsReply>, ApiError> {
    let res = match action {
        ZaiModelAction::Add { model, api_key } => state.zai_add_model(&model, &api_key),
        ZaiModelAction::SetKey { model, api_key } => state.zai_set_key(&model, &api_key),
        ZaiModelAction::Remove { model } => state.zai_remove_model(&model),
        ZaiModelAction::SetActive { model } => state.zai_set_active(&model),
    };
    res.map_err(ApiError::bad_request)?;
    Ok(Json(zai_reply(&state.zai())))
}

#[derive(Serialize, utoipa::ToSchema)]
struct ZaiQuotaReply {
    tokens_used_pct: f32,
    time_limit_reset_ms: Option<i64>,
    time_limit_pct: Option<f32>,
}

#[utoipa::path(
    get,
    path = "/api/settings/zai/quota",
    responses((status = 200, body = ZaiQuotaReply), (status = 500, body = str))
)]
async fn zai_quota(
    State(state): State<Arc<SettingsState>>,
) -> Result<Json<ZaiQuotaReply>, ApiError> {
    let token = state.zai_token().map_err(ApiError::bad_request)?;
    let quota = tokio::task::spawn_blocking(move || zai_api::quota::fetch_quota(&token))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(quota_reply(&quota)))
}

fn quota_reply(quota: &zai_api::quota::Quota) -> ZaiQuotaReply {
    let now = now_ms();
    let tokens = quota
        .limits
        .iter()
        .find(|l| l.limit_type == zai_api::quota::TOKENS_LIMIT);
    let time = quota
        .limits
        .iter()
        .filter(|l| l.limit_type == zai_api::quota::TIME_LIMIT)
        .filter(|l| l.next_reset_time.is_some_and(|t| t > now))
        .min_by_key(|l| l.next_reset_time.unwrap_or(i64::MAX));
    ZaiQuotaReply {
        tokens_used_pct: tokens.map(|l| l.percentage).unwrap_or(0.0),
        time_limit_reset_ms: time.and_then(|l| l.next_reset_time),
        time_limit_pct: time.map(|l| l.percentage),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[utoipa::path(
    get,
    path = "/api/quota",
    responses((status = 200, body = QuotaBoard))
)]
async fn quota_board(State(settings): State<Arc<SettingsState>>) -> Json<QuotaBoard> {
    let board = tokio::task::spawn_blocking(move || crate::infra::provider_quota::board(&settings))
        .await
        .unwrap_or(QuotaBoard {
            platforms: Vec::new(),
        });
    Json(board)
}

/// Max run-event rows returned per fetch of the card agent stream.
const RUN_EVENTS_LIMIT: i64 = 1000;

#[derive(Serialize, utoipa::ToSchema)]
struct ZaiHiReply {
    ok: bool,
    reply: String,
}

#[utoipa::path(
    post,
    path = "/api/settings/zai/hi",
    responses((status = 200, body = ZaiHiReply), (status = 500, body = str))
)]
async fn zai_hi(State(state): State<Arc<SettingsState>>) -> Result<Json<ZaiHiReply>, ApiError> {
    let token = state.zai_token().map_err(ApiError::bad_request)?;
    let reply = tokio::task::spawn_blocking(move || zai_api::quota::say_hi(&token))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(ZaiHiReply { ok: true, reply }))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SystemPromptRequest {
    prompt: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SystemPromptReply {
    prompt: String,
}

#[utoipa::path(
    get,
    path = "/api/settings/system-prompt",
    responses((status = 200, body = SystemPromptReply))
)]
async fn get_system_prompt(State(state): State<Arc<SettingsState>>) -> Json<SystemPromptReply> {
    Json(SystemPromptReply {
        prompt: state.system_prompt(),
    })
}

#[utoipa::path(
    post,
    path = "/api/settings/system-prompt",
    request_body = SystemPromptRequest,
    responses((status = 200, body = SystemPromptReply), (status = 500, body = str))
)]
async fn set_system_prompt(
    State(state): State<Arc<SettingsState>>,
    Json(req): Json<SystemPromptRequest>,
) -> Result<Json<SystemPromptReply>, ApiError> {
    state
        .set_system_prompt(&req.prompt)
        .map_err(ApiError::internal)?;
    Ok(Json(SystemPromptReply {
        prompt: state.system_prompt(),
    }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct LocalEndpointReply {
    endpoint: String,
    /// Whether a bearer key is stored (the key itself never leaves).
    api_key_set: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct LocalEndpointRequest {
    endpoint: String,
    /// Omitted = keep the stored key; "" = clear it.
    #[serde(default)]
    api_key: Option<String>,
}

struct LocalSettingsState {
    settings: Arc<SettingsState>,
    model: Arc<dyn ModelEndpoint>,
}

#[utoipa::path(
    get,
    path = "/api/settings/local",
    responses((status = 200, body = LocalEndpointReply))
)]
async fn get_local_endpoint(
    State(state): State<Arc<LocalSettingsState>>,
) -> Json<LocalEndpointReply> {
    Json(LocalEndpointReply {
        endpoint: state.model.base_url(),
        api_key_set: state.model.has_api_key(),
    })
}

#[utoipa::path(
    put,
    path = "/api/settings/local",
    request_body = LocalEndpointRequest,
    responses((status = 200, body = LocalEndpointReply), (status = 500, body = str))
)]
async fn set_local_endpoint(
    State(state): State<Arc<LocalSettingsState>>,
    Json(req): Json<LocalEndpointRequest>,
) -> Result<Json<LocalEndpointReply>, ApiError> {
    state
        .settings
        .set_local(req.endpoint.trim(), req.api_key.as_deref())
        .map_err(ApiError::internal)?;
    state.model.set_base_url(req.endpoint.trim());
    if req.api_key.is_some() {
        state.model.set_api_key(req.api_key.clone());
    }
    Ok(Json(LocalEndpointReply {
        endpoint: state.model.base_url(),
        api_key_set: state.model.has_api_key(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/settings/client-env",
    responses((status = 200, body = ClientEnvReply))
)]
async fn get_client_env(State(state): State<Arc<SettingsState>>) -> Json<ClientEnvReply> {
    let reported = state.client_env().is_some();
    let mut env = state.client_env().unwrap_or_default();
    stamp_host(&mut env);
    Json(ClientEnvReply {
        reported,
        user_agent: env.user_agent,
        platform: env.platform,
        language: env.language,
        timezone: env.timezone,
        screen: env.screen,
        workspace_path: env.workspace_path,
        hostname: env.hostname,
        os: env.os,
        arch: env.arch,
    })
}

#[utoipa::path(
    post,
    path = "/api/settings/client-env",
    request_body = ClientEnvRequest,
    responses((status = 200, body = ClientEnvReply), (status = 500, body = str))
)]
async fn set_client_env(
    State(state): State<Arc<SettingsState>>,
    Json(req): Json<ClientEnvRequest>,
) -> Result<Json<ClientEnvReply>, ApiError> {
    let mut env = crate::infra::client::env::ClientEnv {
        user_agent: req.user_agent,
        platform: req.platform,
        language: req.language,
        timezone: req.timezone,
        screen: req.screen,
        workspace_path: req.workspace_path,
        ..crate::infra::client::env::ClientEnv::default()
    };
    stamp_host(&mut env);
    state.set_client_env(&env).map_err(ApiError::internal)?;
    Ok(Json(ClientEnvReply {
        reported: true,
        user_agent: env.user_agent,
        platform: env.platform,
        language: env.language,
        timezone: env.timezone,
        screen: env.screen,
        workspace_path: env.workspace_path,
        hostname: env.hostname,
        os: env.os,
        arch: env.arch,
    }))
}

fn stamp_host(env: &mut crate::infra::client::env::ClientEnv) {
    let (hostname, os, arch) = crate::infra::client::env::host_fingerprint();
    env.hostname = hostname;
    env.os = os;
    env.arch = arch;
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct AlertSettingsReply {
    webhook_set: bool,
}

#[derive(serde::Deserialize, utoipa::ToSchema)]
struct AlertSettingsRequest {
    webhook_url: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/settings/alerts",
    responses((status = 200, body = AlertSettingsReply))
)]
async fn get_alert_settings(State(state): State<Arc<SettingsState>>) -> Json<AlertSettingsReply> {
    Json(AlertSettingsReply {
        webhook_set: state.alert_webhook().is_some(),
    })
}

#[utoipa::path(
    post,
    path = "/api/settings/alerts",
    request_body = AlertSettingsRequest,
    responses((status = 200, body = AlertSettingsReply), (status = 500, body = str))
)]
async fn set_alert_settings(
    State(state): State<Arc<SettingsState>>,
    Json(req): Json<AlertSettingsRequest>,
) -> Result<Json<AlertSettingsReply>, ApiError> {
    state
        .set_alert_webhook(req.webhook_url.as_deref())
        .map_err(ApiError::internal)?;
    Ok(Json(AlertSettingsReply {
        webhook_set: state.alert_webhook().is_some(),
    }))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct EnvVarReply {
    name: String,
    /// Secret values come back masked — the raw value never leaves the
    /// backend once stored.
    value: String,
    secret_set: bool,
}

fn env_var_reply(v: &crate::infra::settings::env_vars::EnvVar) -> EnvVarReply {
    EnvVarReply {
        name: v.name.clone(),
        value: v.display_value().to_owned(),
        secret_set: v.secret,
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct EnvVarsReply {
    vars: Vec<EnvVarReply>,
}

#[derive(serde::Deserialize, utoipa::ToSchema)]
struct EnvVarRequest {
    name: String,
    /// Omit to keep the stored value (lets a secret be toggled without
    /// retyping it); empty string clears it.
    value: Option<String>,
    #[serde(default)]
    secret: bool,
}

#[utoipa::path(
    get,
    path = "/api/settings/env-vars",
    responses((status = 200, body = EnvVarsReply))
)]
async fn list_env_vars(State(state): State<Arc<SettingsState>>) -> Json<EnvVarsReply> {
    Json(EnvVarsReply {
        vars: state.env_vars().iter().map(env_var_reply).collect(),
    })
}

#[utoipa::path(
    put,
    path = "/api/settings/env-vars",
    request_body = EnvVarRequest,
    responses((status = 200, body = EnvVarsReply), (status = 400, body = str), (status = 500, body = str))
)]
async fn set_env_var(
    State(state): State<Arc<SettingsState>>,
    Json(req): Json<EnvVarRequest>,
) -> Result<Json<EnvVarsReply>, ApiError> {
    state
        .set_env_var(&req.name, req.value.as_deref(), req.secret)
        .map_err(ApiError::bad_request)?;
    Ok(Json(EnvVarsReply {
        vars: state.env_vars().iter().map(env_var_reply).collect(),
    }))
}

#[utoipa::path(
    delete,
    path = "/api/settings/env-vars/{name}",
    responses((status = 200, body = EnvVarsReply), (status = 404, body = str), (status = 500, body = str))
)]
async fn remove_env_var(
    State(state): State<Arc<SettingsState>>,
    Path(name): Path<String>,
) -> Result<Json<EnvVarsReply>, ApiError> {
    state.remove_env_var(&name).map_err(ApiError::not_found)?;
    Ok(Json(EnvVarsReply {
        vars: state.env_vars().iter().map(env_var_reply).collect(),
    }))
}

/// Text goes into the transcript of the sandbox `agent` has for this chat
/// thread — only when that sandbox exists (the chat used `AGENT_RUN`). It is
/// never written to the agent's bare slot: that one is shared by every chat
/// of the agent, and chats must not see each other.
fn push_chat_context(
    manager: &manager_rs::manager::Manager,
    agent: &str,
    thread: Option<i64>,
    text: &str,
) {
    let Some(thread) = thread else {
        return;
    };
    let slot = manager_rs::manager::chat_slot_key(agent, &thread.to_string());
    if !manager.has_slot(&slot) {
        return;
    }
    if let Err(e) = manager.push_context(&slot, text) {
        tracing::warn!("chat agent {agent} context: {e}");
    }
}

/// Registers a chat agent with the manager (spawn on demand) so it shows in
/// machines/inspect, and records the user message in the transcript of its
/// sandbox for this chat thread (see [`push_chat_context`]).
fn note_chat_agent(
    manager: Arc<manager_rs::manager::Manager>,
    agent: Option<String>,
    thread: Option<i64>,
    message: &str,
) -> impl std::future::Future<Output = ()> + Send {
    let message = message.to_string();
    async move {
        tokio::task::spawn_blocking(move || {
            let Some(agent) = agent.as_deref().map(str::trim).filter(|a| !a.is_empty()) else {
                return;
            };
            if let Err(e) = manager.spawn(agent) {
                tracing::warn!("chat agent {agent} spawn: {e}");
                return;
            }
            push_chat_context(&manager, agent, thread, &message);
        })
        .await
        .ok();
    }
}

/// Appends the assistant reply to the transcript of the agent's sandbox for
/// this chat thread (see [`push_chat_context`]).
fn note_chat_reply(
    manager: Arc<manager_rs::manager::Manager>,
    agent: Option<String>,
    thread: Option<i64>,
    reply: &str,
) -> impl std::future::Future<Output = ()> + Send {
    let reply = format!("assistant: {reply}");
    async move {
        tokio::task::spawn_blocking(move || {
            let Some(agent) = agent.as_deref().map(str::trim).filter(|a| !a.is_empty()) else {
                return;
            };
            push_chat_context(&manager, agent, thread, &reply);
        })
        .await
        .ok();
    }
}

const IMAGE_DENIED_MSG: &str = "this agent does not accept images";

/// Enforce the per-agent `receive_images` flag: images are rejected with 403
/// for agents that must not receive them, otherwise passed to the model as a
/// multimodal content part.
async fn gate_image(
    agents: Arc<dyn AgentConfigRepo>,
    agent: Option<&str>,
    image: Option<String>,
) -> Result<Option<String>, ApiError> {
    let Some(image) = image else {
        return Ok(None);
    };
    let Some(name) = agent else {
        return Err(ApiError::bad_request("image requires an agent"));
    };
    let cfg = agents
        .by_name(name)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found("no such agent"))?;
    if !cfg.receive_images {
        return Err(ApiError::forbidden(IMAGE_DENIED_MSG));
    }
    Ok(Some(image))
}

#[utoipa::path(
    post,
    path = "/api/chat/zai",
    request_body = ZaiChatRequest,
    responses((status = 200, body = ChatReply), (status = 500, body = str))
)]
async fn chat_zai(
    Extension(manager): Extension<Arc<manager_rs::manager::Manager>>,
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    State(_state): State<Arc<SettingsState>>,
    headers: http::HeaderMap,
    Json(req): Json<ZaiChatRequest>,
) -> Result<Json<ChatReply>, ApiError> {
    let board_token = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX))
        .map(str::to_string);
    note_chat_agent(
        manager.clone(),
        req.agent.clone(),
        req.thread_id,
        &req.message,
    )
    .await;
    let engine = ZaiEngine::new(deps.settings.clone(), req.model.clone());
    let zai_deps_ = deps.clone();
    let zai = ChatUseCase::new(
        deps.searcher.clone(),
        deps.fetcher.clone(),
        deps.runner.clone(),
        Arc::new(engine),
        deps.models.clone(),
        deps.board.clone(),
        deps.agents.clone(),
    )
    .with_agent_run(zai_deps_.agent_run.clone())
    .with_thread_envs(zai_deps_.thread_envs.clone())
    .with_mem_notes(zai_deps_.mem_notes.clone())
    .with_resources(deps.resources.clone())
    .with_artifacts(deps.artifacts.clone());
    // Loaded before this turn's user message is saved.
    let history = thread_history(&deps.store, req.thread_id).await;
    let message = match build_system_message(&req.system)? {
        Some(sys) => format!("{}\n\n{}", sys.content, req.message),
        None => req.message.clone(),
    };
    let gated_image =
        gate_image(deps.agents.clone(), req.agent.as_deref(), req.image.clone()).await?;
    if let Some(data_url) = gated_image.as_deref() {
        store_chat_image(data_url);
    }
    let outcome = zai
        .execute(ChatCmd {
            message,
            mode: SearchMode::Auto,
            max_tokens: DEFAULT_MAX_TOKENS,
            think: false,
            board_token,
            agent: req.agent.clone(),
            model: None,
            image: gated_image,
            thread_id: req.thread_id.map(|id| id.to_string()),
            history,
            card_id: req.card_id,
            project_id: req.project_id,
        })
        .await
        .map_err(ApiError::internal)?;
    note_chat_reply(manager, req.agent, req.thread_id, &outcome.text).await;
    if let Some(thread_id) = req.thread_id {
        let store = deps.store.clone();
        let (user_text, reply_text) = (req.message, outcome.text.clone());
        tokio::spawn(async move {
            if let Err(e) = store.add_chat_message(thread_id, "user", &user_text).await {
                tracing::warn!("chat transcript save (user) failed: {e}");
            }
            if let Err(e) = store
                .add_chat_message(thread_id, "assistant", &reply_text)
                .await
            {
                tracing::warn!("chat transcript save (assistant) failed: {e}");
            }
        });
    }
    let tools: Vec<ToolUseDto> = outcome.tools.iter().map(ToolUseDto::from_use).collect();
    const ZERO_TPS: f64 = 0.0;
    Ok(Json(ChatReply {
        model: outcome.model,
        reply: outcome.text,
        searched: outcome.searched,
        tools,
        prompt_tokens: outcome.stats.prompt_tokens,
        prompt_tps: ZERO_TPS,
        decode_tokens: outcome.stats.decode_tokens,
        decode_tps: ZERO_TPS,
    }))
}

/// Buffer of the mpsc feeding the SSE response body.
const SSE_CHANNEL_BUFFER: usize = 64;

type SseItem = Result<Event, Infallible>;
type SseBody = ReceiverStream<SseItem>;

fn stream_event(name: &str, data: &str) -> Result<Event, Infallible> {
    Ok(Event::default().event(name).data(data))
}

/// Earlier turns of a chat thread as a prompt block (empty without a thread
/// or on a store error — the turn still runs, just without memory). Call it
/// BEFORE the new user message is saved, so that message is not in it.
async fn thread_history(store: &crate::infra::postgres::Store, thread_id: Option<i64>) -> String {
    let Some(thread_id) = thread_id else {
        return String::new();
    };
    match store.list_chat_messages(thread_id).await {
        Ok(msgs) => task_rs::history_block(&msgs, task_rs::HISTORY_MAX_CHARS),
        Err(e) => {
            tracing::warn!("chat thread {thread_id}: history not loaded: {e}");
            String::new()
        }
    }
}

async fn persist_user_message(
    store: &crate::infra::postgres::Store,
    thread_id: i64,
    user_text: &str,
) {
    if let Err(e) = store.add_chat_message(thread_id, "user", user_text).await {
        tracing::warn!("chat transcript save (user) failed: {e}");
    }
}

async fn persist_reply(store: &crate::infra::postgres::Store, thread_id: i64, reply_text: &str) {
    if let Err(e) = store
        .add_chat_message(thread_id, "assistant", reply_text)
        .await
    {
        tracing::warn!("chat transcript save (assistant) failed: {e}");
    }
}

/// Same tool loop as `chat_zai`, but generation progress is streamed to the
/// client as server-sent events: `turn` (new inference round), `delta`
/// (content chunk), then a final `done` (full reply payload, same shape as
/// the non-streamed JSON) or `error`.
async fn chat_zai_stream(
    Extension(manager): Extension<Arc<manager_rs::manager::Manager>>,
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    headers: http::HeaderMap,
    Json(req): Json<ZaiChatRequest>,
) -> Result<Sse<SseBody>, ApiError> {
    let board_token = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX))
        .map(str::to_string);
    note_chat_agent(
        manager.clone(),
        req.agent.clone(),
        req.thread_id,
        &req.message,
    )
    .await;
    let (event_tx, _) = tokio::sync::broadcast::channel::<StreamEvent>(STREAM_EVENT_CAPACITY);
    let cancel = CancelFlag::new();
    if let Some(run_id) = req.run_id.clone() {
        deps.cancels
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(run_id, cancel.clone());
    }
    let engine = ZaiEngine::new(deps.settings.clone(), req.model.clone())
        .with_events(event_tx.clone())
        .with_cancel(cancel);
    let (tool_tx, mut tool_rx) =
        tokio::sync::broadcast::channel::<ToolEvent>(STREAM_EVENT_CAPACITY);
    // "ask" verdicts become SSE `approval` events; the turn waits for
    // POST /api/approvals/{id}.
    let (approval_tx, mut approval_rx) =
        tokio::sync::mpsc::channel::<crate::app::approval::ApprovalEvent>(STREAM_EVENT_CAPACITY);
    let zai = ChatUseCase::new(
        deps.searcher.clone(),
        deps.fetcher.clone(),
        deps.runner.clone(),
        Arc::new(engine),
        deps.models.clone(),
        deps.board.clone(),
        deps.agents.clone(),
    )
    .with_agent_run(deps.agent_run.clone())
    .with_thread_envs(deps.thread_envs.clone())
    .with_mem_notes(deps.mem_notes.clone())
    .with_resources(deps.resources.clone())
    .with_artifacts(deps.artifacts.clone())
    .with_tool_events(tool_tx)
    .with_approvals(Arc::new(crate::app::approval::StreamApprovals::new(
        crate::app::approval::global(),
        approval_tx,
    )));
    // Loaded before this turn's user message is saved.
    let history = thread_history(&deps.store, req.thread_id).await;
    let message = match build_system_message(&req.system)? {
        Some(sys) => format!("{}\n\n{}", sys.content, req.message),
        None => req.message.clone(),
    };
    let gated_image =
        gate_image(deps.agents.clone(), req.agent.as_deref(), req.image.clone()).await?;
    if let Some(data_url) = gated_image.as_deref() {
        store_chat_image(data_url);
    }
    let cmd = ChatCmd {
        message,
        mode: SearchMode::Auto,
        max_tokens: DEFAULT_MAX_TOKENS,
        think: false,
        board_token,
        agent: req.agent.clone(),
        model: None,
        image: gated_image,
        thread_id: req.thread_id.map(|id| id.to_string()),
        history,
        card_id: req.card_id,
        project_id: req.project_id,
    };
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Result<ChatReply, String>>();
    let store = deps.store.clone();
    let thread_id = req.thread_id;
    let agent = req.agent.clone();
    let run_key = req.run_id;
    let cancels = deps.cancels.clone();
    // The user's message is saved now, and the reply's text is mirrored in
    // `live` while it runs, so a reloaded page still shows the turn.
    let live_turn = match thread_id {
        Some(tid) => {
            persist_user_message(&store, tid, &req.message).await;
            let live_id = deps.live.start(tid, agent.clone());
            spawn_live_mirror(deps.live.clone(), event_tx.subscribe(), tid, live_id);
            Some((tid, live_id))
        }
        None => None,
    };
    let live = deps.live.clone();
    tokio::spawn(async move {
        let result = zai.execute(cmd).await;
        if let Some((tid, live_id)) = live_turn {
            if let Ok(outcome) = &result {
                persist_reply(&store, tid, &outcome.text).await;
            }
            live.finish(tid, live_id);
        }
        let reply = match result {
            Ok(outcome) => {
                note_chat_reply(manager, agent, thread_id, &outcome.text).await;
                const ZERO_TPS: f64 = 0.0;
                let tools: Vec<ToolUseDto> =
                    outcome.tools.iter().map(ToolUseDto::from_use).collect();
                ChatReply {
                    model: outcome.model,
                    reply: outcome.text,
                    searched: outcome.searched,
                    tools,
                    prompt_tokens: outcome.stats.prompt_tokens,
                    prompt_tps: ZERO_TPS,
                    decode_tokens: outcome.stats.decode_tokens,
                    decode_tps: ZERO_TPS,
                }
            }
            Err(e) => {
                if let Some(run_key) = run_key {
                    cancels
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&run_key);
                }
                let _ = done_tx.send(Err(e));
                return;
            }
        };
        if let Some(run_key) = run_key {
            cancels
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&run_key);
        }
        let _ = done_tx.send(Ok(reply));
    });
    let mut events = event_tx.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(SSE_CHANNEL_BUFFER);
    // approval-request forwarder: ends when the use case drops its sender
    let approval_sse_tx = tx.clone();
    tokio::spawn(async move {
        while let Some(ev) = approval_rx.recv().await {
            let payload = serde_json::to_string(&ev).unwrap_or_default();
            if approval_sse_tx
                .send(stream_event("approval", &payload))
                .await
                .is_err()
            {
                return;
            }
        }
    });
    // tool-progress forwarder: ends when the use case (and its sender) drops
    let tool_sse_tx = tx.clone();
    tokio::spawn(async move {
        while let Ok(ev) = tool_rx.recv().await {
            let payload = serde_json::to_string(&ev).unwrap_or_default();
            if tool_sse_tx
                .send(stream_event("tool", &payload))
                .await
                .is_err()
            {
                return;
            }
        }
    });
    tokio::spawn(async move {
        // forward live deltas until the engine drops its sender, then relay
        // the final result
        while let Ok(ev) = events.recv().await {
            let sent = match ev {
                StreamEvent::Turn => tx.send(stream_event("turn", "")).await,
                StreamEvent::Delta(text) => {
                    let payload = serde_json::json!({ "text": text }).to_string();
                    tx.send(stream_event("delta", &payload)).await
                }
            };
            if sent.is_err() {
                return;
            }
        }
        match done_rx.await {
            Ok(Ok(reply)) => {
                let payload = serde_json::to_string(&reply).unwrap_or_default();
                let _ = tx.send(stream_event("done", &payload)).await;
            }
            Ok(Err(e)) => {
                let payload = serde_json::json!({ "error": e }).to_string();
                let _ = tx.send(stream_event("error", &payload)).await;
            }
            Err(_) => {
                let payload =
                    serde_json::json!({ "error": "chat task ended without a result" }).to_string();
                let _ = tx.send(stream_event("error", &payload)).await;
            }
        }
    });
    Ok(Sse::new(ReceiverStream::new(rx)))
}

/// Copy a turn's stream into the live registry until the engine drops it.
fn spawn_live_mirror(
    live: Arc<crate::app::live_turns::LiveTurns>,
    mut events: tokio::sync::broadcast::Receiver<StreamEvent>,
    thread_id: i64,
    live_id: u64,
) {
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(StreamEvent::Turn) => live.new_round(thread_id, live_id),
                Ok(StreamEvent::Delta(text)) => live.push(thread_id, live_id, &text),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}

/// Turns still running in a thread, with the text written so far.
async fn live_chat_turns(
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    Path(id): Path<i64>,
) -> Json<Vec<crate::app::live_turns::LiveTurn>> {
    Json(deps.live.of_thread(id))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ZaiChatCancelRequest {
    run_id: String,
}

/// Cancel an in-flight streamed chat run: sets its flag; the engine checks it
/// per delta and before each tool round and bails.
async fn chat_zai_cancel(
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    Json(req): Json<ZaiChatCancelRequest>,
) -> StatusCode {
    let cancelled = deps
        .cancels
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&req.run_id)
        .is_some_and(|flag| {
            flag.cancel();
            true
        });
    if cancelled {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn list_chat_threads(
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    Query(query): Query<ChatThreadQuery>,
) -> Result<Json<Vec<task_rs::ChatThreadRow>>, ApiError> {
    let rows = deps
        .store
        .list_chat_threads(query.project_id)
        .await
        .map_err(store_err)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct ChatThreadQuery {
    project_id: Option<i64>,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct NewChatThread {
    agent: String,
    #[serde(default)]
    title: String,
    project_id: Option<i64>,
}

async fn create_chat_thread(
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    Json(req): Json<NewChatThread>,
) -> Result<Json<task_rs::ChatThreadRow>, ApiError> {
    let row = deps
        .store
        .create_chat_thread(&req.agent, &req.title, req.project_id)
        .await
        .map_err(store_err)?;
    Ok(Json(row))
}

const COMPACT_PROMPT: &str = "Summarize the following conversation compactly for an AI assistant continuing the work: keep the goal, key decisions, facts, file paths and open questions; drop pleasantries and repetition. Reply with the summary only.";

const COMPACT_MAX_TOKENS: usize = 2048;
const COMPACT_MSG_CHARS: usize = 2000;
const COMPACT_MSGS_MAX: usize = 100;

#[derive(Serialize, utoipa::ToSchema)]
struct CompactReply {
    summary: String,
}

/// Zed-style compaction: summarize the thread transcript, then collapse the
/// stored history into that single summary so the thread continues fresh.
#[utoipa::path(
    post,
    path = "/api/chat/threads/{id}/compact",
    responses((status = 200, body = CompactReply), (status = 404, body = str))
)]
async fn compact_chat_thread(
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<CompactReply>, ApiError> {
    let msgs = deps.store.list_chat_messages(id).await.map_err(store_err)?;
    if msgs.is_empty() {
        return Ok(Json(CompactReply {
            summary: String::new(),
        }));
    }
    let transcript: String = msgs
        .iter()
        .rev()
        .take(COMPACT_MSGS_MAX)
        .rev()
        .map(|m| {
            let text: String = m.text.chars().take(COMPACT_MSG_CHARS).collect();
            format!("{}: {text}\n", m.role)
        })
        .collect();
    let engine = ZaiEngine::new(deps.settings.clone(), None);
    let zai = ChatUseCase::new(
        deps.searcher.clone(),
        deps.fetcher.clone(),
        deps.runner.clone(),
        Arc::new(engine),
        deps.models.clone(),
        deps.board.clone(),
        deps.agents.clone(),
    );
    let outcome = zai
        .execute(ChatCmd {
            message: format!("{COMPACT_PROMPT}\n\n{transcript}"),
            mode: SearchMode::Off,
            max_tokens: COMPACT_MAX_TOKENS,
            think: false,
            board_token: None,
            agent: None,
            model: None,
            image: None,
            thread_id: None,
            history: String::new(),
            card_id: None,
            project_id: None,
        })
        .await
        .map_err(ApiError::internal)?;
    let summary = outcome.text.trim().to_string();
    deps.store
        .delete_chat_messages(id)
        .await
        .map_err(store_err)?;
    deps.store
        .add_chat_message(
            id,
            task_rs::ROLE_ASSISTANT,
            &format!("[compacted] {summary}"),
        )
        .await
        .map_err(store_err)?;
    Ok(Json(CompactReply { summary }))
}

async fn list_chat_messages(
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<task_rs::ChatMessageRow>>, ApiError> {
    let rows = deps.store.list_chat_messages(id).await.map_err(store_err)?;
    Ok(Json(rows))
}

async fn delete_chat_thread(
    Extension(manager): Extension<Arc<manager_rs::manager::Manager>>,
    Extension(deps): Extension<Arc<ZaiChatDeps>>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    deps.store.delete_chat_thread(id).await.map_err(store_err)?;
    // The thread's agent sandboxes (`AGENT_RUN`) go with it.
    let _ = tokio::task::spawn_blocking(move || manager.finish_chat(&id.to_string())).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ClaudeCodeRequest {
    code: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ClaudeChatRequest {
    message: String,
}

#[utoipa::path(
    post,
    path = "/api/auth/claude/start",
    responses((status = 200, body = CodexStartReply), (status = 500, body = str))
)]
async fn claude_start(
    State(auth): State<Arc<ClaudeAuth>>,
) -> Result<Json<CodexStartReply>, ApiError> {
    let authorize_url = auth.start().map_err(ApiError::bad_request)?;
    Ok(Json(CodexStartReply { authorize_url }))
}

#[utoipa::path(
    post,
    path = "/api/auth/claude/callback",
    request_body = ClaudeCodeRequest,
    responses((status = 200, body = ()), (status = 400, body = str))
)]
async fn claude_callback(
    State(auth): State<Arc<ClaudeAuth>>,
    Json(req): Json<ClaudeCodeRequest>,
) -> Result<Json<()>, ApiError> {
    const MISSING_CODE: &str = "missing code";
    if req.code.trim().is_empty() {
        return Err(ApiError::bad_request(MISSING_CODE));
    }
    auth.callback(req.code.trim())
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(()))
}

#[utoipa::path(
    get,
    path = "/api/auth/claude/status",
    responses((status = 200, body = CodexStatusReply))
)]
async fn claude_status(State(auth): State<Arc<ClaudeAuth>>) -> Json<CodexStatusReply> {
    let (status, error) = match auth.status() {
        ClaudeLoginStatus::LoggedIn => (CodexTokenStatus::LoggedIn, None),
        ClaudeLoginStatus::Expired => (CodexTokenStatus::Expired, None),
        ClaudeLoginStatus::Missing => (CodexTokenStatus::Missing, None),
        ClaudeLoginStatus::AwaitingLogin => (CodexTokenStatus::AwaitingLogin, None),
        ClaudeLoginStatus::Failed(e) => (CodexTokenStatus::Failed, Some(e)),
    };
    let cli_available = claude_cli::check_available().is_ok();
    Json(CodexStatusReply {
        status,
        cli_available,
        error,
    })
}

#[utoipa::path(
    post,
    path = "/api/chat/claude",
    request_body = ClaudeChatRequest,
    responses((status = 200, body = ChatReply), (status = 500, body = str))
)]
async fn chat_claude(
    State(_auth): State<Arc<ClaudeAuth>>,
    Json(req): Json<ClaudeChatRequest>,
) -> Result<Json<ChatReply>, ApiError> {
    const ZERO_TPS: f64 = 0.0;
    const MODEL: &str = "claude";
    let reply = tokio::task::spawn_blocking(move || claude_chat::chat(&req.message, None))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::internal)?;
    Ok(Json(ChatReply {
        model: Some(MODEL.to_string()),
        reply,
        searched: false,
        tools: Vec::new(),
        prompt_tokens: 0,
        prompt_tps: ZERO_TPS,
        decode_tokens: 0,
        decode_tps: ZERO_TPS,
    }))
}

fn build_prompt(sections: &[PromptSectionDto]) -> Result<prompt_sys::Prompt, ApiError> {
    const UNKNOWN_ROLE: &str = "unknown prompt role: ";
    let mut builder = PromptBuilder::new();
    for section in sections {
        let role = PromptRole::parse(&section.role)
            .ok_or_else(|| ApiError::bad_request(format!("{UNKNOWN_ROLE}{}", section.role)))?;
        builder = builder.section(role, section.body.clone());
    }
    builder
        .build()
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

fn build_system_message(
    sections: &Option<Vec<PromptSectionDto>>,
) -> Result<Option<ai_interface_layer::message::Message>, ApiError> {
    let Some(sections) = sections else {
        return Ok(None);
    };
    if sections.is_empty() {
        return Ok(None);
    }
    build_prompt(sections).map(|p| Some(ai_interface_layer::message::Message::system(p.render())))
}

/// Shared handler state: the composed task app plus the raw store for auth.
struct TaskState {
    app: TaskApp,
    store: std::sync::Arc<crate::infra::postgres::Store>,
    sched: std::sync::Arc<crate::app::schedule_work::ScheduleHandle>,
    engine: Option<std::sync::Arc<dyn Inference>>,
    engines: Option<std::sync::Arc<dyn ModelEngines>>,
    wt: Option<std::sync::Arc<crate::app::card_run::WorkTree>>,
}

type TaskStore = std::sync::Arc<TaskState>;

/// State for the manager routes: the process table + where finished task
/// output is stored.
#[derive(Clone)]
struct ManagerState {
    manager: Arc<manager_rs::manager::Manager>,
    store: std::sync::Arc<crate::infra::postgres::Store>,
}

fn task_state(
    store: std::sync::Arc<crate::infra::postgres::Store>,
    sched: std::sync::Arc<crate::app::schedule_work::ScheduleHandle>,
    engine: Option<std::sync::Arc<dyn Inference>>,
    engines: Option<std::sync::Arc<dyn ModelEngines>>,
    wt: Option<std::sync::Arc<crate::app::card_run::WorkTree>>,
) -> TaskStore {
    std::sync::Arc::new(TaskState {
        app: crate::app::task::build(store.clone()),
        store,
        sched,
        engine,
        engines,
        wt,
    })
}

#[utoipa::path(get, path = "/api/workspaces", responses((status = 200, body = [WorkspaceDto])))]
async fn list_workspaces(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<WorkspaceDto>>, ApiError> {
    let rows = state.app.workspaces.list().await.map_err(store_err)?;
    Ok(Json(rows.into_iter().map(WorkspaceDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/workspaces",
    request_body = CreateWorkspaceRequest,
    responses((status = 200, body = WorkspaceDto), (status = 400, body = str))
)]
async fn create_workspace(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<CreateWorkspaceRequest>,
) -> Result<Json<WorkspaceDto>, ApiError> {
    require_edit(&user)?;
    let row = state
        .app
        .workspaces
        .create(NewWorkspace {
            name: req.name.trim().to_string(),
        })
        .await
        .map_err(workspace_err)?;
    record_activity(
        &state.store,
        "workspace",
        format!("created workspace {}", row.name),
    )
    .await;
    Ok(Json(WorkspaceDto::from(row)))
}

#[utoipa::path(delete, path = "/api/workspaces/{id}", responses((status = 200, body = str), (status = 404, body = str)))]
async fn delete_workspace(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state.app.workspaces.remove(id).await.map_err(store_err)?;
    Ok("ok")
}

#[utoipa::path(get, path = "/api/workspaces/{id}/projects", responses((status = 200, body = [ProjectDto])))]
async fn list_projects(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<Vec<ProjectDto>>, ApiError> {
    let rows = state.app.projects.list(id).await.map_err(store_err)?;
    Ok(Json(rows.into_iter().map(ProjectDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/workspaces/{id}/projects",
    request_body = CreateProjectRequest,
    responses((status = 200, body = ProjectDto), (status = 400, body = str))
)]
async fn create_project(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<CreateProjectRequest>,
) -> Result<Json<ProjectDto>, ApiError> {
    require_edit(&user)?;
    let row = state
        .app
        .projects
        .create(NewProject {
            workspace_id: id,
            name: req.name.trim().to_string(),
        })
        .await
        .map_err(workspace_err)?;
    record_activity(
        &state.store,
        "project",
        format!("created project {}", row.name),
    )
    .await;
    Ok(Json(ProjectDto::from(row)))
}

#[utoipa::path(delete, path = "/api/projects/{id}", responses((status = 200, body = str), (status = 404, body = str)))]
async fn delete_project(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state.app.projects.remove(id).await.map_err(store_err)?;
    Ok("ok")
}

#[utoipa::path(
    put,
    path = "/api/projects/{id}/repo",
    request_body = SetProjectRepoRequest,
    responses((status = 200, body = ProjectDto), (status = 400, body = str), (status = 404, body = str))
)]
/// Bind the project's git repository: every sandbox card run of the project
/// starts with it cloned.
async fn set_project_repo(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<SetProjectRepoRequest>,
) -> Result<Json<ProjectDto>, ApiError> {
    require_edit(&user)?;
    let repo = req
        .repo_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(task_rs::RepoUrl::parse)
        .transpose()
        .map_err(ApiError::bad_request)?;
    let row = state
        .app
        .projects
        .set_repo(id, repo)
        .await
        .map_err(store_err)?;
    let what = match &row.repo_url {
        Some(url) => format!("project {} now works on {url}", row.name),
        None => format!("project {} has no repository", row.name),
    };
    record_activity(&state.store, "project", what).await;
    Ok(Json(ProjectDto::from(row)))
}

#[utoipa::path(get, path = "/api/task/cards", responses((status = 200, body = [CardDto])))]
async fn list_cards(
    State(state): State<TaskStore>,
    axum::extract::Query(query): axum::extract::Query<ListCardsQuery>,
    _user: AuthUser,
) -> Result<Json<Vec<CardDto>>, ApiError> {
    let cards = state
        .app
        .cards
        .list(query.project_id)
        .await
        .map_err(task_err)?;
    Ok(Json(cards.into_iter().map(CardDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/task/cards",
    request_body = CreateCardRequest,
    responses((status = 200, body = CardDto), (status = 400, body = str))
)]
async fn create_card(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<CreateCardRequest>,
) -> Result<Json<CardDto>, ApiError> {
    require_edit(&user)?;
    let priority = req
        .priority
        .unwrap_or_else(|| task_rs::PRIORITY_NORMAL.to_string());
    let row = state
        .app
        .cards
        .create(NewCard {
            project_id: req.project_id,
            column_id: req.column_id,
            title: req.title,
            description: req.description.unwrap_or_default(),
            priority,
            labels: req.labels,
            checklist: req.checklist,
            estimate: req.estimate,
        })
        .await
        .map_err(task_err)?;
    record_activity(
        &state.store,
        "card",
        format!("created task \"{}\"", row.title),
    )
    .await;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok(Json(CardDto::from(row)))
}

#[utoipa::path(
    post,
    path = "/api/task/cards/{id}/move",
    request_body = MoveCardRequest,
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn move_card(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<MoveCardRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state
        .app
        .cards
        .move_card(CardMove {
            id,
            column_id: req.column_id.clone(),
            position: req.position,
        })
        .await
        .map_err(task_err)?;
    record_activity(
        &state.store,
        "card",
        format!("moved task {id} to {}", req.column_id),
    )
    .await;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok("ok")
}

#[utoipa::path(get, path = "/api/tasks", responses((status = 200, body = [CardDto])))]
async fn list_tasks(
    State(state): State<TaskStore>,
    axum::extract::Query(query): axum::extract::Query<ListCardsQuery>,
    user: AuthUser,
) -> Result<Json<Vec<CardDto>>, ApiError> {
    list_cards(State(state), axum::extract::Query(query), user).await
}

/// One task by id (any role) — the inbox detail pane needs its project and text.
#[utoipa::path(
    get,
    path = "/api/tasks/{id}",
    params(("id" = i64, Path, description = "task id")),
    responses((status = 200, body = CardDto), (status = 404, body = str))
)]
async fn get_task(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<CardDto>, ApiError> {
    let row = state
        .store
        .get(id)
        .await
        .map_err(store_err)?
        .ok_or_else(|| ApiError::not_found(ApiError::NOT_FOUND_MSG))?;
    Ok(Json(CardDto::from(row)))
}

/// Create a Task from the Board (or chat, or any external source).
/// Status defaults to TODO; the new task lands in the board's first column.
#[utoipa::path(
    post,
    path = "/api/tasks",
    request_body = CreateTaskRequest,
    responses((status = 200, body = CardDto), (status = 400, body = str))
)]
async fn create_task(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<CreateTaskRequest>,
) -> Result<Json<CardDto>, ApiError> {
    require_edit(&user)?;
    let status = match req.status.as_deref() {
        None => task_rs::TaskStatus::Todo,
        Some(raw) => task_rs::TaskStatus::parse(raw),
    };
    let priority = req
        .priority
        .unwrap_or_else(|| task_rs::PRIORITY_NORMAL.to_string());
    let row = state
        .app
        .cards
        .create(NewCard {
            project_id: req.project_id,
            column_id: status.column().to_owned(),
            title: req.title,
            description: req.description.unwrap_or_default(),
            priority,
            labels: None,
            checklist: None,
            estimate: None,
        })
        .await
        .map_err(task_err)?;
    record_activity(
        &state.store,
        "card",
        format!("created task \"{}\"", row.title),
    )
    .await;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok(Json(CardDto::from(row)))
}

/// Move a task between workflow statuses. The backend validates the
/// transition; the frontend is never the authority.
#[utoipa::path(
    patch,
    path = "/api/tasks/{id}/status",
    request_body = SetTaskStatusRequest,
    responses((status = 200, body = CardDto), (status = 400, body = str), (status = 404, body = str))
)]
async fn set_task_status(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<SetTaskStatusRequest>,
) -> Result<Json<CardDto>, ApiError> {
    require_edit(&user)?;
    let to = task_rs::TaskStatus::parse(&req.status);
    let row = state.app.cards.set_status(id, to).await.map_err(task_err)?;
    record_activity(
        &state.store,
        "card",
        format!("moved task {id} to {}", to.as_str()),
    )
    .await;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok(Json(CardDto::from(row)))
}

#[utoipa::path(delete, path = "/api/task/cards/{id}", responses((status = 200, body = str), (status = 404, body = str)))]
async fn remove_card(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state.app.cards.remove(id).await.map_err(task_err)?;
    let root = std::path::Path::new(crate::infra::card_workspace::CARDS_ROOT);
    if let Err(e) = crate::infra::card_workspace::forget(root, id) {
        tracing::warn!(card = id, error = %e, "files of a deleted card not removed");
    }
    let tapes = std::path::Path::new(crate::infra::run_tapes::TAPES_ROOT);
    if let Err(e) = crate::infra::run_tapes::forget(tapes, id) {
        tracing::warn!(card = id, error = %e, "tapes of a deleted card not removed");
    }
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok("ok")
}

#[utoipa::path(get, path = "/api/task/cards/{id}/agent", responses((status = 200, body = AgentDto), (status = 404, body = str)))]
async fn get_agent(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<AgentDto>, ApiError> {
    let card = state
        .app
        .cards
        .get(id)
        .await
        .map_err(task_err)?
        .ok_or(ApiError(
            ApiError::NOT_FOUND_MSG.to_string(),
            StatusCode::NOT_FOUND,
        ))?;
    let agent = state
        .app
        .cards
        .agent(id)
        .await
        .map_err(task_err)?
        .unwrap_or(task_rs::AgentState {
            name: String::new(),
            state: serde_json::Value::Null,
        });
    Ok(Json(AgentDto {
        name: agent.name,
        state: agent.state,
        runner: card.runner().as_kind().to_owned(),
        run_status: card.run_status,
        last_agent: card.last_agent,
    }))
}

#[utoipa::path(
    put,
    path = "/api/task/cards/{id}/agent",
    request_body = SetAgentRequest,
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn set_agent(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<SetAgentRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state
        .app
        .cards
        .set_agent(
            id,
            &task_rs::AgentState {
                name: req.name,
                state: req.state.unwrap_or(serde_json::Value::Null),
            },
        )
        .await
        .map_err(task_err)?;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok("ok")
}

#[utoipa::path(
    put,
    path = "/api/task/cards/{id}/image",
    request_body = SetCardImageRequest,
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn set_card_image(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<SetCardImageRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state
        .app
        .cards
        .set_card_image(id, req.image.as_deref())
        .await
        .map_err(task_err)?;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok("ok")
}

#[utoipa::path(
    get,
    path = "/api/task/cards/{id}/runs",
    responses((status = 200, body = [CardRunDto]), (status = 404, body = str))
)]
async fn list_card_runs(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<Vec<CardRunDto>>, ApiError> {
    let runs = state.app.cards.card_runs(id).await.map_err(task_err)?;
    Ok(Json(
        runs.iter().map(|r| CardRunDto::from(r.clone())).collect(),
    ))
}

#[derive(Debug, Default, serde::Deserialize)]
struct RunEventsQuery {
    after: Option<i64>,
}

/// Full agent run stream for a card (generation, tool calls, output),
/// ordered oldest-first; `?after=<id>` resumes the stream past a reconnect.
async fn list_card_events(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    axum::extract::Query(q): axum::extract::Query<RunEventsQuery>,
    _user: AuthUser,
) -> Result<Json<Vec<task_rs::RunEventRow>>, ApiError> {
    let rows = state
        .store
        .list_run_events(id, q.after.unwrap_or(0), RUN_EVENTS_LIMIT)
        .await
        .map_err(store_err)?;
    Ok(Json(rows))
}

async fn list_active_runs(State(state): State<TaskStore>, _user: AuthUser) -> impl IntoResponse {
    match state.app.cards.active_runs().await {
        Ok(runs) => Json(runs).into_response(),
        Err(e) => ApiError::internal(e.to_string()).into_response(),
    }
}

#[utoipa::path(
    get,
    path = "/api/task/cards/{id}/resources",
    responses((status = 200, body = [ResourceDto]), (status = 404, body = str))
)]
async fn list_card_resources(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<Vec<ResourceDto>>, ApiError> {
    let rows = state.app.resources.list(id).await.map_err(task_err)?;
    Ok(Json(rows.iter().map(ResourceDto::from).collect()))
}

/// The card's run slot, or 409 while its agent is working.
fn claim_run(id: i64) -> Result<crate::app::card_run::RunClaim, ApiError> {
    crate::app::card_run::RunClaim::take(id)
        .ok_or_else(|| task_err(task_rs::StoreError::RunInProgress))
}

/// Run a card on its own task: the caller waits for the record, but closing
/// the page or a proxy timeout no longer kills the run half way.
async fn run_detached(
    state: &TaskStore,
    id: i64,
    input: crate::app::card_run::RunInput,
) -> Result<crate::app::card_run::RunRecord, ApiError> {
    let claim = claim_run(id)?;
    crate::app::card_run::run_claimed_detached(
        state.app.store.clone(),
        state.engine.clone(),
        state.engines.clone(),
        claim,
        task_rs::TRIGGER_MANUAL,
        state.wt.clone(),
        input,
    )
    .await
    .map_err(task_err)
}

#[utoipa::path(
    post,
    path = "/api/task/cards/{id}/run",
    responses((status = 200, body = crate::app::card_run::RunRecord), (status = 404, body = str), (status = 400, body = str))
)]
async fn run_card(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<Json<crate::app::card_run::RunRecord>, ApiError> {
    require_edit(&user)?;
    let record = run_detached(&state, id, Default::default()).await?;
    record_activity(
        &state.store,
        "run",
        format!("started agent run for task {id}"),
    )
    .await;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok(Json(record))
}

#[utoipa::path(
    post,
    path = "/api/task/cards/{id}/retry",
    responses((status = 200, body = crate::app::card_run::RunRecord), (status = 404, body = str), (status = 400, body = str))
)]
/// Re-run the card's agent primed with the prior run's full event stream as
/// context — used after a failed run (e.g. rate limit) so the agent resumes
/// with everything it already saw.
async fn retry_card_run(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<Json<crate::app::card_run::RunRecord>, ApiError> {
    require_edit(&user)?;
    let card = state.app.cards.get(id).await.map_err(task_err)?;
    let input = crate::app::card_run::RunInput {
        context: crate::app::card_run::prior_context(&state.app, id).await,
        message: card.as_ref().and_then(crate::app::card_run::last_message),
    };
    let record = run_detached(&state, id, input).await?;
    record_activity(
        &state.store,
        "run",
        format!("retried agent run with context for task {id}"),
    )
    .await;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    Ok(Json(record))
}

#[utoipa::path(
    post,
    path = "/api/task/cards/{id}/cancel",
    responses((status = 200, body = bool))
)]
/// Ask the card's in-flight run to stop: sets its cancel flag; the run
/// notices at the next tool round, tears the slot down and posts its output
/// comment. True when a run was live.
async fn cancel_card_run(
    State(_state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<Json<bool>, ApiError> {
    require_edit(&user)?;
    Ok(Json(crate::app::card_run::cancel_run(id)))
}

#[utoipa::path(
    put,
    path = "/api/task/cards/{id}/schedule",
    request_body = SetScheduleRequest,
    responses((status = 200, body = str), (status = 404, body = str), (status = 400, body = str))
)]
async fn set_card_schedule(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<SetScheduleRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    if let Some(expr) = &req.cron {
        crate::domain::valueobject::cron::Cron::parse(expr)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    state
        .app
        .cards
        .set_cron(id, req.cron.clone())
        .await
        .map_err(task_err)?;
    crate::app::events::publish(crate::app::events::EventKind::Cron);
    Ok("ok")
}

#[derive(Serialize, utoipa::ToSchema)]
struct CronJobDto {
    card_id: i64,
    title: String,
    cron: String,
    agent_name: Option<String>,
    next_run: u64,
}

#[utoipa::path(
    get,
    path = "/api/cronjobs",
    responses((status = 200, body = [CronJobDto]))
)]
async fn list_cronjobs(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<CronJobDto>>, ApiError> {
    let next: std::collections::HashMap<i64, u64> = state
        .sched
        .entries()
        .into_iter()
        .map(|e| (e.card_id, e.next_run))
        .collect();
    let jobs = state
        .app
        .cards
        .list(None)
        .await
        .map_err(task_err)?
        .into_iter()
        .filter_map(|card| {
            let cron = card.cron.clone()?;
            Some(CronJobDto {
                card_id: card.id,
                title: card.title,
                cron,
                agent_name: card.agent_name,
                next_run: next.get(&card.id).copied().unwrap_or(0),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(jobs))
}

#[utoipa::path(
    put,
    path = "/api/task/cards/{id}",
    request_body = UpdateCardRequest,
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn update_card(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<UpdateCardRequest>,
) -> Result<Json<CardDto>, ApiError> {
    require_edit(&user)?;
    state
        .app
        .cards
        .update(CardPatch {
            id,
            title: req.title,
            description: req.description,
            assignee: req.assignee,
            deadline: req.deadline,
            priority: req.priority,
            labels: req.labels,
            checklist: req.checklist,
            estimate: req.estimate,
        })
        .await
        .map_err(task_err)?;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    let card = state
        .app
        .cards
        .get(id)
        .await
        .map_err(task_err)?
        .ok_or(ApiError(
            ApiError::NOT_FOUND_MSG.to_string(),
            StatusCode::NOT_FOUND,
        ))?;
    Ok(Json(CardDto::from(card)))
}

#[utoipa::path(
    get,
    path = "/api/task/cards/{id}/comments",
    responses((status = 200, body = [CommentDto]), (status = 404, body = str))
)]
async fn list_comments(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<Vec<CommentDto>>, ApiError> {
    let rows = state.app.comments.list(id).await.map_err(task_err)?;
    Ok(Json(rows.into_iter().map(CommentDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/task/cards/{id}/comments",
    request_body = AddCommentRequest,
    responses((status = 200, body = CommentDto), (status = 404, body = str))
)]
async fn add_comment(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<AddCommentRequest>,
) -> Result<Json<CommentDto>, ApiError> {
    require_edit(&user)?;
    let row = state
        .app
        .comments
        .add(id, user.0.username, req.body.trim().to_string())
        .await
        .map_err(task_err)?;
    Ok(Json(CommentDto::from(row)))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ApprovalAnswerRequest {
    decision: crate::app::approval::ApprovalDecision,
    /// Rule to save for "always"; defaults to the suggested rule.
    #[serde(default)]
    rule: Option<String>,
}

/// One entry of the approvals inbox: a live chat call, a parked card run
/// or a parked routine run.
#[derive(Serialize, utoipa::ToSchema)]
struct InboxItem {
    /// `chat` (answer via /api/approvals/{id}), `card` (via
    /// /api/tasks/{card_id}/approval) or `routine` (via
    /// /api/approvals/requests/{id}).
    kind: &'static str,
    /// Chat approval id; empty for cards.
    id: String,
    card_id: Option<i64>,
    routine_id: Option<i64>,
    /// The stored request a routine item answers (`routine` kind only).
    request_id: Option<i64>,
    /// Card title, routine name, or "chat with <agent>".
    title: String,
    #[schema(value_type = Object)]
    call: crate::domain::PendingCall,
}

const INBOX_KIND_CHAT: &str = "chat";
const INBOX_KIND_CARD: &str = "card";
const INBOX_KIND_ROUTINE: &str = "routine";

/// Everything waiting on a human: live chat approvals first (they time
/// out), then cards parked in review.
async fn approvals_inbox(
    State(state): State<TaskStore>,
    user: AuthUser,
) -> Result<Json<Vec<InboxItem>>, ApiError> {
    require_edit(&user)?;
    let mut items: Vec<InboxItem> = crate::app::approval::global()
        .list()
        .into_iter()
        .map(|ev| InboxItem {
            kind: INBOX_KIND_CHAT,
            title: format!(
                "chat with {}",
                ev.call.agent.as_deref().unwrap_or("an agent")
            ),
            id: ev.id,
            card_id: None,
            routine_id: None,
            request_id: None,
            call: ev.call,
        })
        .collect();
    let cards = state.app.cards.list(None).await.map_err(task_err)?;
    items.extend(cards.into_iter().filter_map(|card| {
        let call = crate::app::card_run::pending_approval(&card)?;
        Some(InboxItem {
            kind: INBOX_KIND_CARD,
            id: String::new(),
            card_id: Some(card.id),
            routine_id: None,
            request_id: None,
            title: card.title,
            call,
        })
    }));
    // Routine runs parked on an approval (stored, so they survive a restart).
    let (parked, _) = state
        .store
        .approvals_page(
            Some(task_rs::ApprovalStatus::Pending),
            Some(task_rs::ApprovalSource::Routine),
            task_rs::APPROVAL_LIST_MAX,
            0,
        )
        .await
        .map_err(store_err)?;
    let names = state.store.list_routines().await.unwrap_or_default();
    items.extend(parked.into_iter().map(|r| {
        InboxItem {
            kind: INBOX_KIND_ROUTINE,
            id: String::new(),
            card_id: None,
            routine_id: r.routine_id,
            request_id: Some(r.id),
            title: names
                .iter()
                .find(|n| Some(n.id) == r.routine_id)
                .map_or_else(|| "routine".to_owned(), |n| n.name.clone()),
            call: crate::app::routine_run::pending_call(&r),
        }
    }));
    Ok(Json(items))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct PermissionProbe {
    tool: String,
    subject: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct PermissionCheckRequest {
    #[schema(value_type = Object)]
    permissions: task_rs::PermissionsDoc,
    #[serde(default)]
    probe: Option<PermissionProbe>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct PermissionVerdictDto {
    decision: &'static str,
    reason: String,
    why: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct PermissionCheckReply {
    /// Every bad line (empty = valid).
    #[schema(value_type = Vec<Object>)]
    errors: Vec<task_rs::permission::RuleError>,
    /// What the policy would do with the probe (valid policies only).
    verdict: Option<PermissionVerdictDto>,
}

/// Validate a policy draft and optionally try one call against it — the
/// agent form's inline errors and "test a command" box. Nothing is saved.
async fn check_permissions(
    _user: AuthUser,
    Json(req): Json<PermissionCheckRequest>,
) -> Result<Json<PermissionCheckReply>, ApiError> {
    let errors = task_rs::permission::validate_doc(&req.permissions);
    let verdict = match (&req.probe, errors.is_empty()) {
        (Some(probe), true) => {
            let tool = task_rs::PermTool::parse(&probe.tool)
                .ok_or_else(|| ApiError::bad_request(format!("unknown tool {:?}", probe.tool)))?;
            let policy =
                task_rs::Permissions::from_doc(&req.permissions).map_err(ApiError::bad_request)?;
            let v = crate::domain::PermissionGate::check_raw(&policy, tool, &probe.subject, false);
            Some(PermissionVerdictDto {
                decision: v.decision.as_str(),
                why: crate::domain::PermissionGate::why(&v, tool),
                reason: v.reason,
            })
        }
        _ => None,
    };
    Ok(Json(PermissionCheckReply { errors, verdict }))
}

/// Tool calls waiting for a human answer in live chat turns.
async fn list_approvals(
    user: AuthUser,
) -> Result<Json<Vec<crate::app::approval::ApprovalEvent>>, ApiError> {
    require_edit(&user)?;
    Ok(Json(crate::app::approval::global().list()))
}

/// Answer a chat approval. "always" first saves the rule on the agent (it
/// must cover the call), then the waiting turn resumes.
async fn answer_approval(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<String>,
    user: AuthUser,
    Json(req): Json<ApprovalAnswerRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    let registry = crate::app::approval::global();
    let call = registry.get(&id).ok_or_else(|| {
        ApiError(
            format!("no pending approval {id} (answered or timed out)"),
            StatusCode::NOT_FOUND,
        )
    })?;
    if req.decision == crate::app::approval::ApprovalDecision::Always {
        let rule = approval_rule(&req, &call)?;
        crate::app::approval::save_allow_rule(&state.app.agents, &call, &rule)
            .await
            .map_err(ApiError::bad_request)?;
    }
    registry
        .answer(&id, req.decision.answer())
        .map_err(|e| ApiError(e, StatusCode::NOT_FOUND))?;
    record_activity(
        &state.store,
        "approval",
        format!("{:?} {} {}", req.decision, call.tool, call.subject),
    )
    .await;
    Ok("ok")
}

/// Answer the call a card run parked on. Allow (once/always) resumes the run
/// with its prior context; deny fails the card.
async fn answer_card_approval(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<ApprovalAnswerRequest>,
) -> Result<&'static str, ApiError> {
    use crate::app::approval::ApprovalDecision;
    require_edit(&user)?;
    // Held until the resumed run ends: a second answer is refused instead of
    // starting a second run over the first one's sandbox.
    let claim = claim_run(id)?;
    let card = state
        .app
        .cards
        .get(id)
        .await
        .map_err(task_err)?
        .ok_or_else(|| ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND))?;
    let call = crate::app::card_run::pending_approval(&card)
        .ok_or_else(|| ApiError::bad_request("this task is not waiting for an approval"))?;
    // Saved first: a refused rule leaves the question open.
    if req.decision == ApprovalDecision::Always {
        let rule = approval_rule(&req, &call)?;
        crate::app::approval::save_allow_rule(&state.app.agents, &call, &rule)
            .await
            .map_err(ApiError::bad_request)?;
    }
    // The stored request (approvals list) ends with this answer.
    if let Some(row) = state
        .store
        .card_waiting_approval(id)
        .await
        .map_err(store_err)?
    {
        let status = match req.decision {
            ApprovalDecision::Deny => task_rs::ApprovalStatus::Denied,
            ApprovalDecision::AllowOnce | ApprovalDecision::Always => {
                task_rs::ApprovalStatus::Allowed
            }
        };
        let _ = state.store.answer_approval(row.id, status).await;
    }
    record_activity(
        &state.store,
        "approval",
        format!(
            "{:?} {} {} on task {id}",
            req.decision, call.tool, call.subject
        ),
    )
    .await;
    if req.decision == ApprovalDecision::Deny {
        crate::app::card_run::deny_pending(&state.app, &card, &call)
            .await
            .map_err(task_err)?;
        return Ok("ok");
    }
    let approved = crate::app::card_run::approved_note(&call);
    // Read before the grant clears the parked run from the card.
    let message = crate::app::card_run::last_message(&card);
    crate::app::card_run::log_person(
        &state.app,
        id,
        crate::app::card_run::RUN_EVENT_ALLOWED,
        &format!("{} {}", call.tool, call.subject),
    )
    .await;
    crate::app::card_run::grant_pending(&state.app, &card, call)
        .await
        .map_err(task_err)?;
    crate::app::events::publish(crate::app::events::EventKind::Card);
    // Resume in the background: the run picks up the prior attempt's events.
    // Detached like a manual run, so a resume that dies mid-way is recorded
    // as failed instead of leaving the card "running" with no run.
    tokio::spawn(async move {
        let mut context = crate::app::card_run::prior_context(&state.app, id)
            .await
            .unwrap_or_default();
        context.push_str(&approved);
        if let Err(e) = crate::app::card_run::run_claimed_detached(
            state.app.store.clone(),
            state.engine.clone(),
            state.engines.clone(),
            claim,
            task_rs::TRIGGER_MANUAL,
            state.wt.clone(),
            crate::app::card_run::RunInput {
                context: Some(context),
                message,
            },
        )
        .await
        {
            tracing::warn!(error = %e, card = id, "resume after approval failed");
        }
    });
    Ok("ok")
}

#[derive(Deserialize, utoipa::ToSchema)]
struct FollowUpRequest {
    text: String,
}

#[utoipa::path(
    post,
    path = "/api/tasks/{id}/message",
    request_body = FollowUpRequest,
    responses((status = 202, body = str), (status = 400, body = str), (status = 404, body = str), (status = 409, body = str))
)]
/// Tell the card's agent what to do next: a new run with the card's earlier
/// events and this message as its task. Answers as soon as the run started.
/// Replaces a question the last run was waiting on.
async fn send_card_message(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<FollowUpRequest>,
) -> Result<(StatusCode, &'static str), ApiError> {
    use crate::app::card_run::{
        MESSAGE_MAX_CHARS, RUN_EVENT_ASK, RunInput, log_person, prior_context,
        run_claimed_detached,
    };
    require_edit(&user)?;
    let text = req.text.trim().to_owned();
    if text.is_empty() {
        return Err(ApiError::bad_request("the message is empty"));
    }
    if text.chars().count() > MESSAGE_MAX_CHARS {
        return Err(ApiError::bad_request(format!(
            "the message is longer than {MESSAGE_MAX_CHARS} characters"
        )));
    }
    let claim = claim_run(id)?;
    if state.app.cards.get(id).await.map_err(task_err)?.is_none() {
        return Err(ApiError(
            ApiError::NOT_FOUND_MSG.to_string(),
            StatusCode::NOT_FOUND,
        ));
    }
    let context = prior_context(&state.app, id).await;
    log_person(&state.app, id, RUN_EVENT_ASK, &text).await;
    record_activity(&state.store, "run", format!("sent a message to task {id}")).await;
    tokio::spawn(async move {
        let input = RunInput {
            context,
            message: Some(text),
        };
        if let Err(e) = run_claimed_detached(
            state.app.store.clone(),
            state.engine.clone(),
            state.engines.clone(),
            claim,
            task_rs::TRIGGER_MANUAL,
            state.wt.clone(),
            input,
        )
        .await
        {
            tracing::warn!(error = %e, card = id, "run after a message failed");
        }
    });
    Ok((StatusCode::ACCEPTED, "ok"))
}

/// The rule an "always" answer saves: the explicit one, else the suggestion.
fn approval_rule(
    req: &ApprovalAnswerRequest,
    call: &crate::domain::PendingCall,
) -> Result<String, ApiError> {
    req.rule
        .clone()
        .filter(|r| !r.trim().is_empty())
        .or_else(|| call.suggested_rule.clone())
        .ok_or_else(|| ApiError::bad_request("no rule can safely cover this call — use allow once"))
}

#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
struct ApprovalRequestsQuery {
    /// pending | allowed | denied | timed_out; omitted = every status.
    status: Option<String>,
    /// chat | card | routine; omitted = every source.
    source: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

/// One approval round as listed on the Approvals page.
#[derive(Serialize, utoipa::ToSchema)]
struct ApprovalRequestDto {
    /// 0 for a live chat call (it has no stored row).
    id: i64,
    /// The live chat approval id; null for cards and routines.
    chat_id: Option<String>,
    /// `chat` | `card` | `routine`.
    source: &'static str,
    card_id: Option<i64>,
    routine_id: Option<i64>,
    /// Card title or routine name.
    title: String,
    #[schema(value_type = Object)]
    call: crate::domain::PendingCall,
    /// `pending` | `allowed` | `denied` | `timed_out`.
    status: &'static str,
    created_at: String,
    answered_at: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ApprovalRequestsPage {
    requests: Vec<ApprovalRequestDto>,
    /// Requests matching the filters (for the pager).
    total: i64,
    /// Requests waiting right now (every source, stored rows only).
    waiting: i64,
    limit: i64,
    offset: i64,
}

/// Approval rounds, newest first. Live chat calls are listed first and only
/// when the view includes waiting requests (they have no history row).
#[utoipa::path(
    get,
    path = "/api/approvals/requests",
    params(ApprovalRequestsQuery),
    responses((status = 200, body = ApprovalRequestsPage))
)]
async fn list_approval_requests(
    State(state): State<TaskStore>,
    user: AuthUser,
    axum::extract::Query(q): axum::extract::Query<ApprovalRequestsQuery>,
) -> Result<Json<ApprovalRequestsPage>, ApiError> {
    require_edit(&user)?;
    let status = match q.status.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(s) => Some(
            task_rs::ApprovalStatus::parse(s)
                .ok_or_else(|| ApiError::bad_request(format!("unknown status {s:?}")))?,
        ),
    };
    let source = match q.source.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(s) => Some(
            task_rs::ApprovalSource::parse(s)
                .ok_or_else(|| ApiError::bad_request(format!("unknown source {s:?}")))?,
        ),
    };
    let limit = q
        .limit
        .unwrap_or(task_rs::APPROVAL_LIST_DEFAULT)
        .clamp(1, task_rs::APPROVAL_LIST_MAX);
    let offset = q.offset.unwrap_or(0).max(0);
    let (rows, total) = state
        .store
        .approvals_page(status, source, limit, offset)
        .await
        .map_err(store_err)?;
    let waiting = state.store.waiting_approvals().await.map_err(store_err)?;
    let mut requests: Vec<ApprovalRequestDto> = Vec::new();
    let live_chat = status.is_none_or(|s| s == task_rs::ApprovalStatus::Pending)
        && source.is_none_or(|s| s == task_rs::ApprovalSource::Chat);
    if live_chat {
        requests.extend(crate::app::approval::global().list().into_iter().map(|ev| {
            let title = format!(
                "chat with {}",
                ev.call.agent.as_deref().unwrap_or("an agent")
            );
            ApprovalRequestDto {
                id: 0,
                chat_id: Some(ev.id),
                source: task_rs::ApprovalSource::Chat.as_str(),
                card_id: None,
                routine_id: None,
                title,
                call: ev.call,
                status: task_rs::ApprovalStatus::Pending.as_str(),
                created_at: String::new(),
                answered_at: None,
            }
        }));
    }
    let titles = request_titles(&state, &rows).await;
    requests.extend(rows.into_iter().map(|r| {
        ApprovalRequestDto {
            id: r.id,
            chat_id: None,
            source: r.source.as_str(),
            card_id: r.card_id,
            routine_id: r.routine_id,
            title: titles
                .iter()
                .find(|(id, kind, _)| Some(*id) == r.card_id && *kind == "card")
                .or_else(|| {
                    titles
                        .iter()
                        .find(|(id, kind, _)| Some(*id) == r.routine_id && *kind == "routine")
                })
                .map_or_else(|| "routine".to_owned(), |(_, _, t)| t.clone()),
            call: crate::app::routine_run::pending_call(&r),
            status: r.status.as_str(),
            created_at: r.created_at,
            answered_at: r.answered_at,
        }
    }));
    let total = total + requests.iter().filter(|r| r.chat_id.is_some()).count() as i64;
    let waiting = waiting + requests.iter().filter(|r| r.chat_id.is_some()).count() as i64;
    Ok(Json(ApprovalRequestsPage {
        requests,
        total,
        waiting,
        limit,
        offset,
    }))
}

/// Card titles and routine names of one page of requests, as
/// `(id, kind, title)`.
async fn request_titles(
    state: &TaskStore,
    rows: &[task_rs::ApprovalRow],
) -> Vec<(i64, &'static str, String)> {
    let mut out: Vec<(i64, &'static str, String)> = Vec::new();
    if rows.iter().any(|r| r.card_id.is_some()) {
        for card in state.app.cards.list(None).await.unwrap_or_default() {
            out.push((card.id, "card", card.title));
        }
    }
    if rows.iter().any(|r| r.routine_id.is_some()) {
        for routine in state.store.list_routines().await.unwrap_or_default() {
            out.push((routine.id, "routine", routine.name));
        }
    }
    out
}

/// Answer one stored approval request (a card or routine round). Allow (once
/// or always) continues the run; deny ends it as failed. "always" is refused
/// for a routine: nobody is there to vouch for the next such call.
#[utoipa::path(
    post,
    path = "/api/approvals/requests/{id}",
    request_body = ApprovalAnswerRequest,
    responses((status = 200, body = str), (status = 404, body = str), (status = 409, body = str))
)]
async fn answer_request(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<ApprovalAnswerRequest>,
) -> Result<&'static str, ApiError> {
    use crate::app::approval::ApprovalDecision;
    require_edit(&user)?;
    let row = state
        .store
        .approval(id)
        .await
        .map_err(store_err)?
        .ok_or_else(|| ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND))?;
    if row.status != task_rs::ApprovalStatus::Pending {
        return Err(ApiError(
            "this approval request is no longer waiting".to_owned(),
            StatusCode::CONFLICT,
        ));
    }
    if row.source == task_rs::ApprovalSource::Routine && req.decision == ApprovalDecision::Always {
        return Err(ApiError::bad_request(
            "always allow is not offered for a routine run — add an allow rule on the agent instead",
        ));
    }
    // A card round is the card's own parked run: same path as the task route.
    if let Some(card_id) = row.card_id {
        return answer_card_approval(State(state), axum::extract::Path(card_id), user, Json(req))
            .await;
    }
    let Some(routine_id) = row.routine_id else {
        return Err(ApiError(
            ApiError::NOT_FOUND_MSG.to_string(),
            StatusCode::NOT_FOUND,
        ));
    };
    let call = crate::app::routine_run::pending_call(&row);
    let status = match req.decision {
        ApprovalDecision::AllowOnce => task_rs::ApprovalStatus::Allowed,
        ApprovalDecision::Always | ApprovalDecision::Deny => task_rs::ApprovalStatus::Denied,
    };
    record_activity(
        &state.store,
        "approval",
        format!(
            "{:?} {} {} on routine {routine_id}",
            req.decision, call.tool, call.subject
        ),
    )
    .await;
    if !state
        .store
        .answer_approval(id, status)
        .await
        .map_err(store_err)?
    {
        return Err(ApiError(
            "this approval request is no longer waiting".to_owned(),
            StatusCode::CONFLICT,
        ));
    }
    if req.decision == ApprovalDecision::Deny {
        crate::app::routine_run::deny_routine_approval(&state.store, &row)
            .await
            .map_err(store_err)?;
        return Ok("ok");
    }
    // Continue in the background: the allowed call runs once, then the run
    // goes on from the saved transcript.
    tokio::spawn(async move {
        let runners = crate::app::routine_run::RoutineRunners {
            engine: state.engine.as_ref(),
            engines: state.engines.as_deref(),
            wt: state.wt.as_deref(),
            web: Some(&routine_web_tools()),
        };
        if let Err(e) =
            crate::app::routine_run::resume_routine(&state.app, &state.store, runners, &row).await
        {
            tracing::warn!(error = %e, routine = routine_id, "resume after approval failed");
        }
    });
    Ok("ok")
}

#[utoipa::path(get, path = "/api/agents", responses((status = 200, body = [AgentConfigDto])))]
async fn list_agents(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<AgentConfigDto>>, ApiError> {
    let rows = state.app.agents.list().await.map_err(cfg_err)?;
    Ok(Json(rows.into_iter().map(AgentConfigDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/agents",
    request_body = AgentConfigRequest,
    responses((status = 200, body = AgentConfigDto), (status = 400, body = str))
)]
async fn create_agent(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<AgentConfigRequest>,
) -> Result<Json<AgentConfigDto>, ApiError> {
    require_edit(&user)?;
    let allowed_tools = valid_tools(&req.allowed_tools)?;
    let thinking = valid_thinking(req.thinking.as_deref())?;
    let ctx_limit = valid_ctx_limit(req.ctx_limit)?;
    let ctx_policy = valid_ctx_policy(req.ctx_policy.as_deref())?;
    // New agents start from the default policy (read-only tools run,
    // everything else needs approval) unless the request sets one.
    let permissions = valid_permissions(&user, req.permissions.as_ref())?
        .unwrap_or_default()
        .to_json();
    let row = state
        .app
        .agents
        .create(AgentConfigDraft {
            name: req.name.trim().to_string(),
            model: req.model.unwrap_or_default(),
            persona: req.persona.unwrap_or_default(),
            prompt: req.prompt.unwrap_or_default(),
            output: req.output.unwrap_or_default(),
            allowed_tools,
            receive_images: req.receive_images,
            thinking,
            ctx_limit,
            ctx_policy,
            permissions,
        })
        .await
        .map_err(cfg_err)?;
    Ok(Json(AgentConfigDto::from(row)))
}

#[utoipa::path(
    put,
    path = "/api/agents/{id}",
    request_body = AgentConfigRequest,
    responses((status = 200, body = str), (status = 404, body = str), (status = 400, body = str))
)]
async fn update_agent_cfg(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<AgentConfigRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    let allowed_tools = valid_tools(&req.allowed_tools)?;
    let thinking = valid_thinking(req.thinking.as_deref())?;
    let ctx_limit = valid_ctx_limit(req.ctx_limit)?;
    let ctx_policy = valid_ctx_policy(req.ctx_policy.as_deref())?;
    // A request without `permissions` keeps the stored policy.
    let permissions = match valid_permissions(&user, req.permissions.as_ref())? {
        Some(p) => p.to_json(),
        None => state
            .app
            .agents
            .list()
            .await
            .map_err(cfg_err)?
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND))?
            .permissions()
            .to_json(),
    };
    state
        .app
        .agents
        .update(
            id,
            AgentConfigDraft {
                name: req.name.trim().to_string(),
                model: req.model.unwrap_or_default(),
                persona: req.persona.unwrap_or_default(),
                prompt: req.prompt.unwrap_or_default(),
                output: req.output.unwrap_or_default(),
                allowed_tools,
                receive_images: req.receive_images,
                thinking,
                ctx_limit,
                ctx_policy,
                permissions,
            },
        )
        .await
        .map_err(cfg_err)?;
    Ok("ok")
}

/// One agent env var as the API shows it: a secret's value is the mask.
#[derive(Serialize, utoipa::ToSchema)]
struct AgentEnvVarDto {
    name: String,
    value: String,
    secret: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentEnvReply {
    vars: Vec<AgentEnvVarDto>,
}

impl From<&task_rs::AgentEnv> for AgentEnvReply {
    fn from(env: &task_rs::AgentEnv) -> Self {
        Self {
            vars: env
                .vars()
                .iter()
                .map(|v| AgentEnvVarDto {
                    name: v.name.clone(),
                    value: v.display_value().to_owned(),
                    secret: v.secret,
                })
                .collect(),
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentEnvVarRequest {
    name: String,
    /// Omitted (or the mask) keeps the stored value of this name, so a
    /// secret never has to be retyped.
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    secret: bool,
}

/// The whole list: variables left out are removed.
#[derive(Deserialize, utoipa::ToSchema)]
struct AgentEnvRequest {
    vars: Vec<AgentEnvVarRequest>,
}

async fn agent_cfg_by_id(state: &TaskStore, id: i64) -> Result<task_rs::AgentConfigRow, ApiError> {
    state
        .app
        .agents
        .list()
        .await
        .map_err(cfg_err)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND))
}

#[utoipa::path(
    get,
    path = "/api/agents/{id}/env",
    responses((status = 200, body = AgentEnvReply), (status = 404, body = str))
)]
async fn agent_env(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<AgentEnvReply>, ApiError> {
    let row = agent_cfg_by_id(&state, id).await?;
    Ok(Json(AgentEnvReply::from(&row.env())))
}

#[utoipa::path(
    put,
    path = "/api/agents/{id}/env",
    request_body = AgentEnvRequest,
    responses((status = 200, body = AgentEnvReply), (status = 400, body = str), (status = 404, body = str))
)]
async fn set_agent_env(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<AgentEnvRequest>,
) -> Result<Json<AgentEnvReply>, ApiError> {
    require_edit(&user)?;
    let row = agent_cfg_by_id(&state, id).await?;
    let incoming = req
        .vars
        .into_iter()
        .map(|v| task_rs::AgentEnvInput {
            name: v.name,
            value: v.value,
            secret: v.secret,
        })
        .collect();
    let env = row
        .env()
        .replaced_by(incoming)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    state
        .app
        .agents
        .set_env(id, env.to_json())
        .await
        .map_err(cfg_err)?;
    // Names only: values (secrets among them) never reach the activity log.
    record_activity(
        &state.store,
        "agent_env",
        format!("{} env: {}", row.name, env.names().join(", ")),
    )
    .await;
    Ok(Json(AgentEnvReply::from(&env)))
}

// ── GitHub sign-in for an agent (OAuth device flow, docs/github-agent.md) ──

const GITHUB_NOT_SET_UP: &str = "GitHub sign-in is not set up: the owner adds a GitHub OAuth App client id (with Device Flow enabled) in Settings → github";

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
struct GithubAppView {
    /// The OAuth App's client id; empty = not set up.
    client_id: String,
}

async fn get_github_app(_user: AuthUser) -> Json<GithubAppView> {
    Json(GithubAppView {
        client_id: crate::infra::settings::github::client_id().unwrap_or_default(),
    })
}

async fn put_github_app(
    user: AuthUser,
    Json(req): Json<GithubAppView>,
) -> Result<Json<GithubAppView>, ApiError> {
    require_owner(&user)?;
    let app = crate::infra::settings::github::GithubApp {
        client_id: req.client_id,
    };
    crate::infra::settings::github::save(&app).map_err(ApiError::bad_request)?;
    Ok(Json(GithubAppView {
        client_id: crate::infra::settings::github::client_id().unwrap_or_default(),
    }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct GithubConnectReply {
    flow_id: String,
    /// The code the user types on `verification_uri`.
    user_code: String,
    verification_uri: String,
    /// Seconds between polls.
    interval: u64,
    expires_in: u64,
}

#[utoipa::path(
    post,
    path = "/api/agents/{id}/github/connect",
    responses((status = 200, body = GithubConnectReply), (status = 400, body = str), (status = 404, body = str))
)]
async fn connect_agent_github(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<Json<GithubConnectReply>, ApiError> {
    require_edit(&user)?;
    agent_cfg_by_id(&state, id).await?;
    let client_id = crate::infra::settings::github::client_id()
        .ok_or_else(|| ApiError::bad_request(GITHUB_NOT_SET_UP))?;
    let started =
        tokio::task::spawn_blocking(move || crate::infra::github_device::start(&client_id, id))
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(|e| ApiError(e, StatusCode::BAD_GATEWAY))?;
    Ok(Json(GithubConnectReply {
        flow_id: started.flow_id,
        user_code: started.user_code,
        verification_uri: started.verification_uri,
        interval: started.interval,
        expires_in: started.expires_in,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct GithubPollRequest {
    flow_id: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum GithubPollStatus {
    Pending,
    Connected,
    Denied,
    Expired,
    Failed,
}

#[derive(Serialize, utoipa::ToSchema)]
struct GithubPollReply {
    status: GithubPollStatus,
    /// Seconds to wait before the next poll (while pending).
    interval: u64,
    /// The connected account's login.
    #[serde(skip_serializing_if = "Option::is_none")]
    login: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl GithubPollReply {
    fn of(status: GithubPollStatus, interval: u64) -> Self {
        Self {
            status,
            interval,
            login: None,
            error: None,
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/agents/{id}/github/poll",
    request_body = GithubPollRequest,
    responses((status = 200, body = GithubPollReply), (status = 404, body = str))
)]
async fn poll_agent_github(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<GithubPollRequest>,
) -> Result<Json<GithubPollReply>, ApiError> {
    require_edit(&user)?;
    let row = agent_cfg_by_id(&state, id).await?;
    let flow_id = req.flow_id;
    let polled = tokio::task::spawn_blocking(move || {
        let (outcome, interval) = crate::infra::github_device::poll(&flow_id, id)?;
        let who = match &outcome {
            task_rs::DevicePoll::Token(token) => {
                Some(crate::infra::github_device::identity(token)?)
            }
            _ => None,
        };
        Ok::<_, String>((outcome, interval, who))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let (outcome, interval, who) = match polled {
        Ok(p) => p,
        Err(e) => {
            return Ok(Json(GithubPollReply {
                error: Some(e),
                ..GithubPollReply::of(GithubPollStatus::Failed, 0)
            }));
        }
    };
    let reply = match (outcome, who) {
        (task_rs::DevicePoll::Token(token), Some(who)) => {
            let env = row
                .env()
                .upserted(who.env_vars(&token))
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            state
                .app
                .agents
                .set_env(id, env.to_json())
                .await
                .map_err(cfg_err)?;
            record_activity(
                &state.store,
                "agent_github",
                format!("{} connected to GitHub as {}", row.name, who.login),
            )
            .await;
            GithubPollReply {
                login: Some(who.login),
                ..GithubPollReply::of(GithubPollStatus::Connected, 0)
            }
        }
        (task_rs::DevicePoll::Pending | task_rs::DevicePoll::SlowDown, _) => {
            GithubPollReply::of(GithubPollStatus::Pending, interval)
        }
        (task_rs::DevicePoll::Denied, _) => GithubPollReply::of(GithubPollStatus::Denied, 0),
        (task_rs::DevicePoll::Expired, _) => GithubPollReply::of(GithubPollStatus::Expired, 0),
        (task_rs::DevicePoll::Failed(e), _) => GithubPollReply {
            error: Some(e),
            ..GithubPollReply::of(GithubPollStatus::Failed, 0)
        },
        (task_rs::DevicePoll::Token(_), None) => GithubPollReply {
            error: Some("signed in, but the account could not be read".to_owned()),
            ..GithubPollReply::of(GithubPollStatus::Failed, 0)
        },
    };
    Ok(Json(reply))
}

/// Remove the GitHub token and git identity from the agent's env. The
/// token stays valid on GitHub until revoked there (account → Settings →
/// Applications → Authorized OAuth Apps).
#[utoipa::path(
    delete,
    path = "/api/agents/{id}/github",
    responses((status = 200, body = AgentEnvReply), (status = 404, body = str))
)]
async fn disconnect_agent_github(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<Json<AgentEnvReply>, ApiError> {
    require_edit(&user)?;
    let row = agent_cfg_by_id(&state, id).await?;
    let env = row.env().without_github();
    state
        .app
        .agents
        .set_env(id, env.to_json())
        .await
        .map_err(cfg_err)?;
    record_activity(
        &state.store,
        "agent_github",
        format!("{} disconnected from GitHub", row.name),
    )
    .await;
    Ok(Json(AgentEnvReply::from(&env)))
}
#[utoipa::path(delete, path = "/api/agents/{id}", responses((status = 200, body = str), (status = 404, body = str)))]
async fn remove_agent_cfg(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state.app.agents.remove(id).await.map_err(cfg_err)?;
    Ok("ok")
}

#[utoipa::path(get, path = "/api/skills", responses((status = 200, body = [SkillDto])))]
async fn list_skills(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<SkillDto>>, ApiError> {
    let rows = state.app.skills.list().await.map_err(cfg_err)?;
    Ok(Json(rows.into_iter().map(SkillDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/skills",
    request_body = SkillRequest,
    responses((status = 200, body = SkillDto), (status = 400, body = str))
)]
async fn create_skill(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<SkillRequest>,
) -> Result<Json<SkillDto>, ApiError> {
    require_edit(&user)?;
    let row = state
        .app
        .skills
        .create(req.name.trim(), req.body.trim())
        .await
        .map_err(cfg_err)?;
    Ok(Json(SkillDto::from(row)))
}

#[utoipa::path(
    put,
    path = "/api/skills/{id}",
    request_body = SkillRequest,
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn update_skill(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<SkillRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state
        .app
        .skills
        .update(id, req.body.trim())
        .await
        .map_err(cfg_err)?;
    Ok("ok")
}

#[utoipa::path(delete, path = "/api/skills/{id}", responses((status = 200, body = str), (status = 404, body = str)))]
async fn remove_skill(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state.app.skills.remove(id).await.map_err(cfg_err)?;
    Ok("ok")
}

#[utoipa::path(
    get,
    path = "/api/agents/{id}/skills",
    responses((status = 200, body = [SkillDto]), (status = 404, body = str))
)]
async fn list_agent_skills(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<Vec<SkillDto>>, ApiError> {
    let rows = state.app.skills.list_for_agent(id).await.map_err(cfg_err)?;
    Ok(Json(rows.into_iter().map(SkillDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/agents/{id}/skills",
    request_body = AgentSkillRequest,
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn attach_agent_skill(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<AgentSkillRequest>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state
        .app
        .skills
        .attach(id, req.skill_id)
        .await
        .map_err(cfg_err)?;
    Ok("ok")
}

#[utoipa::path(
    delete,
    path = "/api/agents/{id}/skills/{skill_id}",
    responses((status = 200, body = str), (status = 404, body = str))
)]
async fn detach_agent_skill(
    State(state): State<TaskStore>,
    axum::extract::Path(ids): axum::extract::Path<(i64, i64)>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    state
        .app
        .skills
        .detach(ids.0, ids.1)
        .await
        .map_err(cfg_err)?;
    Ok("ok")
}

#[utoipa::path(get, path = "/api/activity", responses((status = 200, body = [ActivityDto])))]
async fn list_activity(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<ActivityDto>>, ApiError> {
    let rows = state
        .store
        .list_activity(task_rs::ACTIVITY_LIST_DEFAULT)
        .await
        .map_err(store_err)?;
    Ok(Json(rows.into_iter().map(ActivityDto::from).collect()))
}

// ---- Notifications: inbox finish alerts for card and routine runs ----

#[derive(Serialize, utoipa::ToSchema)]
struct NotificationDto {
    id: i64,
    /// `card_run` or `routine_run`.
    kind: &'static str,
    card_id: Option<i64>,
    routine_id: Option<i64>,
    /// Card title or routine name.
    title: String,
    /// `ok` or `failed`.
    status: &'static str,
    summary: String,
    read: bool,
    created_at: String,
}

impl From<task_rs::NotificationRow> for NotificationDto {
    fn from(r: task_rs::NotificationRow) -> Self {
        Self {
            id: r.id,
            kind: r.kind.as_str(),
            card_id: r.card_id,
            routine_id: r.routine_id,
            title: r.title,
            status: r.status.as_str(),
            summary: r.summary,
            read: r.read,
            created_at: r.created_at,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct ReadAllDto {
    marked: u64,
}

/// Newest finish notifications first (`?limit=`, default 50, max 200).
#[utoipa::path(
    get,
    path = "/api/notifications",
    responses((status = 200, body = [NotificationDto]))
)]
async fn list_notifications(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<NotificationDto>>, ApiError> {
    let limit = params
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(task_rs::NOTIFICATION_LIST_DEFAULT)
        .clamp(1, task_rs::NOTIFICATION_LIST_MAX);
    let rows = state
        .store
        .list_notifications(limit)
        .await
        .map_err(store_err)?;
    Ok(Json(rows.into_iter().map(NotificationDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/notifications/{id}/read",
    responses((status = 200, body = String))
)]
async fn read_notification(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Path(id): Path<i64>,
) -> Result<&'static str, ApiError> {
    state
        .store
        .mark_notification_read(id)
        .await
        .map_err(store_err)?;
    Ok("ok")
}

#[utoipa::path(
    post,
    path = "/api/notifications/read-all",
    responses((status = 200, body = ReadAllDto))
)]
async fn read_all_notifications(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<ReadAllDto>, ApiError> {
    let marked = state
        .store
        .mark_all_notifications_read()
        .await
        .map_err(store_err)?;
    Ok(Json(ReadAllDto { marked }))
}

// ---- Artifacts: images + HTML pages agents produced (chat + card runs) ----

#[derive(Serialize, utoipa::ToSchema)]
struct ArtifactRowDto {
    id: i64,
    /// "image" | "video" | "html"
    kind: String,
    name: String,
    /// Path inside the work tree it came from.
    path: String,
    mime: String,
    size: i64,
    /// "chat" | "card_run"
    source: String,
    agent: String,
    thread_id: Option<String>,
    card_id: Option<i64>,
    project_id: Option<i64>,
    created_at: String,
}

impl From<task_rs::ArtifactRow> for ArtifactRowDto {
    fn from(r: task_rs::ArtifactRow) -> Self {
        Self {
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
        }
    }
}

// ── agent sessions: every sandbox an agent works in (chat + card runs) ──

/// Root every session work tree and archived context lives under.
const SESSION_FILES_ROOT: &str = "work";

#[derive(Deserialize)]
struct AgentSessionQuery {
    /// running | finished | interrupted; omitted = all.
    status: Option<String>,
    limit: Option<i64>,
}

#[derive(Serialize)]
struct AgentSessionList {
    #[serde(flatten)]
    counts: task_rs::SessionCounts,
    sessions: Vec<task_rs::AgentSessionRow>,
}

/// Running count (total + per kind) and the newest sessions.
async fn list_agent_sessions(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(q): Query<AgentSessionQuery>,
) -> Result<Json<AgentSessionList>, ApiError> {
    let status = match q.status.as_deref().filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => Some(task_rs::SessionStatus::parse(s).ok_or_else(|| {
            ApiError(
                format!("unknown status {s:?} (running|finished|interrupted)"),
                StatusCode::BAD_REQUEST,
            )
        })?),
    };
    let filter = task_rs::AgentSessionFilter {
        status,
        limit: q.limit,
    };
    let sessions = state
        .store
        .list_sessions(&filter)
        .await
        .map_err(store_err)?;
    let counts = task_rs::SessionCounts::from_pairs(
        state
            .store
            .running_session_counts()
            .await
            .map_err(store_err)?,
    );
    Ok(Json(AgentSessionList { counts, sessions }))
}

/// The session's `context.md` (live while running, archived after). Only
/// files under `work/` are served, whatever the row says.
async fn agent_session_context(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Response, ApiError> {
    let row = state
        .store
        .get_session(id)
        .await
        .map_err(store_err)?
        .ok_or_else(|| ApiError::not_found(ApiError::NOT_FOUND_MSG))?;
    let gone = || ApiError::not_found("context not available (work tree removed)");
    let root = std::fs::canonicalize(SESSION_FILES_ROOT).map_err(|_| gone())?;
    let path = std::fs::canonicalize(&row.context_path).map_err(|_| gone())?;
    if !path.starts_with(&root) {
        return Err(gone());
    }
    let text = tokio::fs::read_to_string(&path).await.map_err(|_| gone())?;
    Ok((
        [(http::header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
        text,
    )
        .into_response())
}

#[derive(Deserialize)]
struct ArtifactQuery {
    project_id: Option<i64>,
    card_id: Option<i64>,
    thread_id: Option<String>,
    limit: Option<i64>,
}

/// Sandbox applied when an HTML artifact is opened as a page on its own:
/// scripts run, but in an opaque origin with no access to the app.
const ARTIFACT_HTML_CSP: &str = "sandbox allow-scripts allow-forms allow-modals allow-popups";

#[utoipa::path(
    get,
    path = "/api/artifacts",
    params(
        ("project_id" = Option<i64>, Query, description = "only this project"),
        ("card_id" = Option<i64>, Query, description = "only this card"),
        ("thread_id" = Option<String>, Query, description = "only this chat thread"),
        ("limit" = Option<i64>, Query, description = "page size (default 60, max 200)"),
    ),
    responses((status = 200, body = Vec<ArtifactRowDto>))
)]
async fn list_artifacts(
    State(state): State<TaskStore>,
    _user: AuthUser,
    Query(q): Query<ArtifactQuery>,
) -> Result<Json<Vec<ArtifactRowDto>>, ApiError> {
    let filter = task_rs::ArtifactFilter {
        project_id: q.project_id,
        card_id: q.card_id,
        thread_id: q.thread_id.filter(|t| !t.is_empty()),
        limit: q.limit,
    };
    let rows = state
        .store
        .list_artifacts(&filter)
        .await
        .map_err(store_err)?;
    Ok(Json(rows.into_iter().map(ArtifactRowDto::from).collect()))
}

#[utoipa::path(
    get,
    path = "/api/artifacts/{id}/raw",
    params(("id" = i64, Path, description = "artifact id")),
    responses((status = 200, body = Vec<u8>), (status = 404, body = str))
)]
async fn artifact_raw(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Response, ApiError> {
    let a = state
        .store
        .artifact_data(id)
        .await
        .map_err(store_err)?
        .ok_or_else(|| ApiError::not_found(ApiError::NOT_FOUND_MSG))?;
    let mut res = (
        [
            (http::header::CONTENT_TYPE, a.mime),
            (http::header::CONTENT_DISPOSITION, "inline".to_owned()),
            (http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (
                http::header::CONTENT_SECURITY_POLICY,
                ARTIFACT_HTML_CSP.to_owned(),
            ),
        ],
        a.data,
    )
        .into_response();
    if let Ok(v) =
        http::HeaderValue::from_str(&format!("inline; filename=\"{}\"", a.name.replace('"', "")))
    {
        res.headers_mut()
            .insert(http::header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

#[utoipa::path(
    delete,
    path = "/api/artifacts/{id}",
    params(("id" = i64, Path, description = "artifact id")),
    responses((status = 200, body = str), (status = 403, body = str), (status = 404, body = str))
)]
async fn delete_artifact(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    if !state.store.delete_artifact(id).await.map_err(store_err)? {
        return Err(ApiError::not_found(ApiError::NOT_FOUND_MSG));
    }
    crate::app::events::publish(crate::app::events::EventKind::Artifact);
    Ok("ok")
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ArtifactsDeleteBody {
    ids: Vec<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ArtifactsDeletedDto {
    /// Rows really removed; ids already gone are not counted.
    deleted: u64,
}

#[utoipa::path(
    post,
    path = "/api/artifacts/delete",
    request_body = ArtifactsDeleteBody,
    responses((status = 200, body = ArtifactsDeletedDto), (status = 400, body = str), (status = 403, body = str))
)]
async fn delete_artifacts(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(body): Json<ArtifactsDeleteBody>,
) -> Result<Json<ArtifactsDeletedDto>, ApiError> {
    require_edit(&user)?;
    if body.ids.is_empty() || body.ids.len() > task_rs::ARTIFACT_DELETE_MAX {
        return Err(ApiError::bad_request(format!(
            "pick 1 to {} artifacts",
            task_rs::ARTIFACT_DELETE_MAX
        )));
    }
    let deleted = state
        .store
        .delete_artifacts(&body.ids)
        .await
        .map_err(store_err)?;
    if deleted > 0 {
        crate::app::events::publish(crate::app::events::EventKind::Artifact);
    }
    Ok(Json(ArtifactsDeletedDto { deleted }))
}

// ---- Files: the workspace directory the backend runs in (see `infra::files`) ----

#[derive(Serialize, utoipa::ToSchema)]
struct FileListDto {
    /// Absolute path of the managed root, as the OS and the IDE show it.
    root: String,
    /// Folder the listing is of, relative to the root ("" = root).
    path: String,
    entries: Vec<crate::infra::files::FileEntry>,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct FileRenameDto {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct FilesQuery {
    path: Option<String>,
}

fn file_err(e: crate::infra::files::FileError) -> ApiError {
    use crate::infra::files::FileError as E;
    match e {
        E::NotFound => ApiError::not_found(ApiError::NOT_FOUND_MSG),
        E::Invalid(_) | E::TooLarge => ApiError::bad_request(e.to_string()),
        // The OS text can hold paths: it goes to the log, not the client.
        E::Io(_) => {
            tracing::error!(error = %e, "file operation failed");
            ApiError::internal("file operation failed")
        }
    }
}

fn file_root() -> std::path::PathBuf {
    crate::infra::files::root()
}

#[utoipa::path(
    get,
    path = "/api/files",
    params(("path" = Option<String>, Query, description = "folder relative to the root; omitted = root")),
    responses((status = 200, body = FileListDto), (status = 400, body = str), (status = 403, body = str), (status = 404, body = str))
)]
async fn list_files(
    _user: AuthUser,
    Query(q): Query<FilesQuery>,
) -> Result<Json<FileListDto>, ApiError> {
    let rel = q.path.unwrap_or_default();
    let entries = crate::infra::files::list(&file_root(), &rel).map_err(file_err)?;
    Ok(Json(FileListDto {
        root: crate::infra::files::root_display(),
        path: rel,
        entries,
    }))
}

#[utoipa::path(
    get,
    path = "/api/files/raw",
    params(("path" = String, Query, description = "file relative to the root")),
    responses((status = 200, body = Vec<u8>), (status = 400, body = str), (status = 404, body = str))
)]
async fn file_raw(Query(q): Query<FilesQuery>, _user: AuthUser) -> Result<Response, ApiError> {
    let (name, data) =
        crate::infra::files::read(&file_root(), &q.path.unwrap_or_default()).map_err(file_err)?;
    Ok((
        [
            (
                http::header::CONTENT_TYPE,
                attachment_mime(&name).to_owned(),
            ),
            (http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (
                http::header::CONTENT_SECURITY_POLICY,
                ARTIFACT_HTML_CSP.to_owned(),
            ),
        ],
        data,
    )
        .into_response())
}

#[utoipa::path(
    post,
    path = "/api/files/dir",
    params(("path" = String, Query, description = "new folder, relative to the root")),
    responses((status = 200, body = str), (status = 400, body = str), (status = 403, body = str))
)]
async fn create_file_dir(
    user: AuthUser,
    Query(q): Query<FilesQuery>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    let rel = q.path.unwrap_or_default();
    crate::infra::files::create_dir(&file_root(), &rel).map_err(file_err)?;
    Ok("ok")
}

#[utoipa::path(
    post,
    path = "/api/files/content",
    params(("path" = String, Query, description = "folder that receives the file")),
    responses((status = 200, body = str), (status = 400, body = str), (status = 403, body = str))
)]
async fn upload_file(
    user: AuthUser,
    Query(q): Query<FilesQuery>,
    mut form: Multipart,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    let dir = q.path.unwrap_or_default();
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        if field.name() != Some(ATTACHMENT_FIELD) {
            continue;
        }
        let name = field
            .file_name()
            .unwrap_or(ATTACHMENT_DEFAULT_NAME)
            .to_owned();
        let data = field
            .bytes()
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let rel = if dir.is_empty() {
            name.to_owned()
        } else {
            format!("{dir}/{name}")
        };
        crate::infra::files::write(&file_root(), &rel, &data).map_err(file_err)?;
    }
    Ok("ok")
}

#[utoipa::path(
    patch,
    path = "/api/files",
    request_body = FileRenameDto,
    responses((status = 200, body = str), (status = 400, body = str), (status = 403, body = str), (status = 404, body = str))
)]
async fn rename_file(
    user: AuthUser,
    Json(req): Json<FileRenameDto>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    crate::infra::files::rename(&file_root(), &req.from, &req.to).map_err(file_err)?;
    Ok("ok")
}

#[utoipa::path(
    delete,
    path = "/api/files",
    params(("path" = String, Query, description = "file or folder relative to the root")),
    responses((status = 200, body = str), (status = 400, body = str), (status = 403, body = str), (status = 404, body = str))
)]
async fn delete_file(
    user: AuthUser,
    Query(q): Query<FilesQuery>,
) -> Result<&'static str, ApiError> {
    require_edit(&user)?;
    crate::infra::files::remove(&file_root(), &q.path.unwrap_or_default()).map_err(file_err)?;
    Ok("ok")
}

// ---- Routines: recurring automation, separate from tasks (owner-handled) ----

#[derive(Serialize, utoipa::ToSchema)]
struct RoutineDto {
    id: i64,
    name: String,
    cron: String,
    agent: String,
    instruction: String,
    enabled: bool,
    discord_notify: bool,
    discord_mention: String,
    /// agent | script | script_agent.
    #[schema(value_type = String)]
    kind: task_rs::RoutineKind,
    /// Script run in the podman sandbox (script kinds).
    script: String,
    /// rust (default) | bash.
    #[schema(value_type = String)]
    script_lang: task_rs::ScriptLang,
    /// Sandbox image for the script; empty = default image.
    image: String,
    /// Outbound internet for the script.
    network: bool,
    created_at: String,
}

impl From<task_rs::RoutineRow> for RoutineDto {
    fn from(r: task_rs::RoutineRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            cron: r.cron,
            agent: r.agent,
            instruction: r.instruction,
            enabled: r.enabled,
            discord_notify: r.discord_notify,
            discord_mention: r.discord_mention,
            kind: r.kind,
            script: r.script,
            script_lang: r.script_lang,
            image: r.image,
            network: r.network,
            created_at: r.created_at,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct RoutineRunDto {
    id: i64,
    routine_id: i64,
    trigger: String,
    started_at: String,
    finished_at: Option<String>,
    ok: bool,
    summary: String,
    /// Full reply of the run.
    output: String,
    /// The run stopped on a call that needs the owner's approval; it is in
    /// the approvals list and no run row exists yet.
    #[serde(default)]
    parked: bool,
}

impl From<task_rs::RoutineRunRow> for RoutineRunDto {
    fn from(r: task_rs::RoutineRunRow) -> Self {
        Self {
            id: r.id,
            routine_id: r.routine_id,
            trigger: r.trigger,
            started_at: r.started_at,
            finished_at: r.finished_at,
            ok: r.ok,
            summary: r.summary,
            output: r.output,
            parked: false,
        }
    }
}

impl RoutineRunDto {
    /// The reply for a run parked on an approval (no run row yet).
    fn parked(routine_id: i64, note: String) -> Self {
        Self {
            id: 0,
            routine_id,
            trigger: task_rs::ROUTINE_TRIGGER_RESUME.to_owned(),
            started_at: String::new(),
            finished_at: None,
            ok: false,
            summary: note.clone(),
            output: note,
            parked: true,
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct RoutineRequest {
    name: String,
    /// 5-field UTC cron expression.
    cron: String,
    /// Agent persona to run with; empty = default engine.
    #[serde(default)]
    agent: String,
    #[serde(default)]
    instruction: String,
    #[serde(default = "default_true")]
    enabled: bool,
    /// Post finishes to the Discord alert webhook (Settings → alerts).
    #[serde(default = "default_true")]
    discord_notify: bool,
    /// Pings: @everyone, @here, user id, <@id>, <@&id>, role:id.
    #[serde(default)]
    discord_mention: String,
    /// agent (default) | script | script_agent.
    #[serde(default)]
    #[schema(value_type = String)]
    kind: task_rs::RoutineKind,
    /// Script run in the podman sandbox (required for script kinds).
    #[serde(default)]
    script: String,
    /// rust (default; one std-only file, compiled with rustc) | bash.
    #[serde(default)]
    #[schema(value_type = String)]
    script_lang: task_rs::ScriptLang,
    /// Sandbox image for the script; empty = default image.
    #[serde(default)]
    image: String,
    /// Outbound internet for the script (default off).
    #[serde(default)]
    network: bool,
}

impl RoutineRequest {
    fn draft(&self) -> task_rs::RoutineDraft {
        task_rs::RoutineDraft {
            name: self.name.clone(),
            cron: self.cron.clone(),
            agent: self.agent.clone(),
            instruction: self.instruction.clone(),
            enabled: self.enabled,
            discord_notify: self.discord_notify,
            discord_mention: self.discord_mention.trim().to_owned(),
            kind: self.kind,
            script: self.script.clone(),
            script_lang: self.script_lang,
            image: self.image.trim().to_owned(),
            network: self.network,
        }
    }
}

async fn list_routines(
    State(state): State<TaskStore>,
    _user: AuthUser,
) -> Result<Json<Vec<RoutineDto>>, ApiError> {
    let rows = state.store.list_routines().await.map_err(store_err)?;
    Ok(Json(rows.into_iter().map(RoutineDto::from).collect()))
}

async fn create_routine(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<RoutineRequest>,
) -> Result<Json<RoutineDto>, ApiError> {
    require_owner(&user)?;
    validate_routine_cron(&req.cron)?;
    validate_routine_mention(&req.discord_mention)?;
    validate_routine_script(&req)?;
    let id = state
        .store
        .add_routine(&req.draft())
        .await
        .map_err(store_err)?;
    let row = state
        .store
        .get_routine(id)
        .await
        .map_err(store_err)?
        .ok_or_else(routine_not_found)?;
    record_activity(
        &state.store,
        "routine",
        format!("created routine \"{}\"", req.name),
    )
    .await;
    Ok(Json(RoutineDto::from(row)))
}

async fn update_routine(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    Json(req): Json<RoutineRequest>,
) -> Result<Json<RoutineDto>, ApiError> {
    require_owner(&user)?;
    validate_routine_cron(&req.cron)?;
    validate_routine_mention(&req.discord_mention)?;
    validate_routine_script(&req)?;
    state
        .store
        .update_routine(id, &req.draft())
        .await
        .map_err(store_err)?;
    let row = state
        .store
        .get_routine(id)
        .await
        .map_err(store_err)?
        .ok_or_else(routine_not_found)?;
    Ok(Json(RoutineDto::from(row)))
}

async fn delete_routine(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
) -> Result<&'static str, ApiError> {
    require_owner(&user)?;
    state.store.remove_routine(id).await.map_err(store_err)?;
    crate::app::routine_run::forget_folder(id);
    record_activity(&state.store, "routine", format!("deleted routine #{id}")).await;
    Ok("ok")
}

/// Optional body of `POST /api/routines/{id}/run`: a reply from the HTML
/// page of an earlier run sends that run's output plus the reply to the agent.
#[derive(Deserialize, Default, utoipa::ToSchema)]
struct RoutineRunRequest {
    /// The earlier run the reply answers.
    run_id: Option<i64>,
    /// What the user submitted on the page (form fields as JSON text, or any text).
    reply: Option<String>,
}

/// Live web tools for routine runs (same search/fetch adapters as chat).
fn routine_web_tools() -> crate::app::routine_run::WebTools {
    crate::app::routine_run::WebTools::new(Arc::new(WebSearch), Arc::new(PageFetcher))
}

/// Run a routine right now; the run record is stored for owner review. A
/// run that parks on an approval answers 202 with `parked: true` instead.
#[utoipa::path(
    post,
    path = "/api/routines/{id}/run",
    request_body = Option<RoutineRunRequest>,
    responses((status = 200, body = RoutineRunDto), (status = 202, body = RoutineRunDto))
)]
async fn run_routine_now(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    user: AuthUser,
    body: Option<Json<RoutineRunRequest>>,
) -> Result<(StatusCode, Json<RoutineRunDto>), ApiError> {
    require_owner(&user)?;
    let routine = state
        .store
        .get_routine(id)
        .await
        .map_err(store_err)?
        .ok_or_else(routine_not_found)?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let reply = match req.reply.filter(|r| !r.trim().is_empty()) {
        Some(text) => {
            let picked = match req.run_id {
                Some(rid) => state.store.routine_run(id, rid).await.map_err(store_err)?,
                None => None,
            };
            let previous = match picked {
                Some(r) => Some(r),
                None => state
                    .store
                    .latest_routine_run(id)
                    .await
                    .map_err(store_err)?,
            }
            .map(|r| r.output)
            .unwrap_or_default();
            Some(crate::app::routine_run::RoutineReply {
                previous_output: previous,
                text,
            })
        }
        None => None,
    };
    // The run lives in its own task: a routine takes minutes, and a dropped
    // request (page left, proxy or browser gave up) must not cancel it — the
    // run is still stored, notified and posted; only this reply is lost.
    let task = state.clone();
    let (run, row) = tokio::spawn(async move {
        let web = routine_web_tools();
        crate::app::routine_run::run_routine_manual(
            &task.app,
            &task.store,
            crate::app::routine_run::RoutineRunners {
                engine: task.engine.as_ref(),
                engines: task.engines.as_deref(),
                wt: task.wt.as_deref(),
                web: Some(&web),
            },
            &routine,
            reply.as_ref(),
        )
        .await
    })
    .await
    .map_err(|e| ApiError::internal(format!("routine run task failed: {e}")))?
    .map_err(task_err)?;
    // A parked run has no run row yet; its request is in the approvals list.
    let dto = match row {
        Some(row) => RoutineRunDto::from(row),
        None => RoutineRunDto::parked(id, run.output),
    };
    let code = match dto.parked {
        true => StatusCode::ACCEPTED,
        false => StatusCode::OK,
    };
    Ok((code, Json(dto)))
}

/// Runs per page when the request names no `limit`.
const ROUTINE_RUNS_PAGE_DEFAULT: i64 = 10;
/// Largest page a client may ask for.
const ROUTINE_RUNS_PAGE_MAX: i64 = 100;

#[derive(Debug, Default, serde::Deserialize)]
struct RoutineRunsQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

/// One page of a routine's run history, newest first.
#[derive(serde::Serialize)]
struct RoutineRunsPage {
    runs: Vec<RoutineRunDto>,
    /// All runs of the routine (for the pager).
    total: i64,
    limit: i64,
    offset: i64,
}

async fn list_routine_runs(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    axum::extract::Query(q): axum::extract::Query<RoutineRunsQuery>,
    _user: AuthUser,
) -> Result<Json<RoutineRunsPage>, ApiError> {
    let limit = q
        .limit
        .unwrap_or(ROUTINE_RUNS_PAGE_DEFAULT)
        .clamp(1, ROUTINE_RUNS_PAGE_MAX);
    let offset = q.offset.unwrap_or(0).max(0);
    let (rows, total) = state
        .store
        .routine_runs_page(id, limit, offset)
        .await
        .map_err(store_err)?;
    Ok(Json(RoutineRunsPage {
        runs: rows.into_iter().map(RoutineRunDto::from).collect(),
        total,
        limit,
        offset,
    }))
}

fn validate_routine_cron(expr: &str) -> Result<(), ApiError> {
    crate::domain::valueobject::cron::Cron::parse(expr)
        .map(|_| ())
        .map_err(|e| ApiError::bad_request(format!("invalid cron: {e}")))
}

fn validate_routine_mention(raw: &str) -> Result<(), ApiError> {
    task_rs::parse_discord_mentions(raw)
        .map(|_| ())
        .map_err(ApiError::bad_request)
}

fn validate_routine_script(req: &RoutineRequest) -> Result<(), ApiError> {
    task_rs::validate_routine_script(req.kind, &req.script).map_err(ApiError::bad_request)
}

fn routine_not_found() -> ApiError {
    ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND)
}

#[derive(Deserialize)]
struct EventTokenQuery {
    token: Option<String>,
}

async fn events_ws(
    State(state): State<TaskStore>,
    axum::extract::Query(q): axum::extract::Query<EventTokenQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let token = q.token.unwrap_or_default();
    let authorized = state
        .store
        .auth(&token)
        .await
        .map(|u| u.is_some())
        .unwrap_or(false);
    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut rx = crate::app::events::subscribe();
    ws.on_upgrade(move |mut socket| async move {
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    if let Ok(ev) = ev {
                        let Ok(text) = serde_json::to_string(&ev) else { continue };
                        if socket.send(Message::text(text)).await.is_err() {
                            break;
                        }
                    }
                }
                msg = socket.recv() => {
                    if matches!(
                        msg,
                        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
                    ) {
                        break;
                    }
                }
            }
        }
    })
}

async fn record_activity(
    store: &crate::infra::postgres::Store,
    kind: &str,
    message: impl std::fmt::Display,
) {
    if let Err(e) = store.record_activity(kind, &message.to_string()).await {
        tracing::warn!(kind, error = %e, "activity log write failed");
    }
}

fn store_err(e: task_rs::StoreError) -> ApiError {
    ApiError::internal(e.to_string())
}

fn workspace_err(e: task_rs::StoreError) -> ApiError {
    match e {
        task_rs::StoreError::WorkspaceTaken => {
            ApiError::bad_request("workspace name already taken")
        }
        task_rs::StoreError::ProjectTaken => ApiError::bad_request("project name already taken"),
        other => ApiError::internal(other.to_string()),
    }
}

fn cfg_err(e: task_rs::StoreError) -> ApiError {
    match e {
        task_rs::StoreError::NoSuchCard
        | task_rs::StoreError::NoSuchAgent
        | task_rs::StoreError::NoSuchSkill => {
            ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND)
        }
        task_rs::StoreError::AgentTaken => ApiError::bad_request("agent name already taken"),
        task_rs::StoreError::SkillTaken => ApiError::bad_request("skill name already taken"),
        task_rs::StoreError::BadSpec(msg) => ApiError::bad_request(msg),
        other => ApiError::internal(other.to_string()),
    }
}

fn task_err(e: task_rs::StoreError) -> ApiError {
    match e {
        task_rs::StoreError::NoSuchCard | task_rs::StoreError::NoSuchColumn => {
            ApiError(ApiError::NOT_FOUND_MSG.to_string(), StatusCode::NOT_FOUND)
        }
        task_rs::StoreError::BadSpec(msg) => ApiError::bad_request(msg),
        task_rs::StoreError::RunInProgress => {
            ApiError(task_rs::StoreError::RunInProgress.to_string(), StatusCode::CONFLICT)
        }
        other => ApiError::internal(other.to_string()),
    }
}

async fn not_found(_req: Request) -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

#[derive(Serialize, utoipa::ToSchema)]
struct SandboxDirInfo {
    pid: u32,
    alive: bool,
    path: String,
}

#[utoipa::path(
    get,
    path = "/api/sandbox",
    responses((status = 200, body = [SandboxDirInfo]))
)]
async fn list_sandboxes() -> Json<Vec<SandboxDirInfo>> {
    Json(
        AgentSandbox::dirs()
            .iter()
            .map(|d| SandboxDirInfo {
                pid: d.pid,
                alive: d.alive,
                path: d.path.display().to_string(),
            })
            .collect(),
    )
}

#[utoipa::path(
    get,
    path = "/api/host",
    responses((status = 200, body = HostSpec))
)]
async fn host_spec_handler() -> Json<HostSpec> {
    Json(host_spec::host_spec())
}

#[derive(Serialize, utoipa::ToSchema)]
struct MachineView {
    hostname: String,
    os: String,
    arch: String,
    /// "backend" for this machine; hub clients report model|worker.
    role: String,
    /// Installed RAM in GiB (probe value for hub clients).
    ram_gib: u64,
    /// Reachability: true for this machine; a hub client is ok when its
    /// round trips through the hub succeeded.
    ok: bool,
    local: bool,
    /// Agents running on this machine: name/runs/last-command.
    agents: Vec<AgentBriefDto>,
    sandboxes: Vec<SandboxDirInfo>,
}

/// One agent slot on this machine.
#[derive(Serialize, utoipa::ToSchema)]
struct AgentBriefDto {
    name: String,
    runs: u64,
    last_cmd: Option<String>,
}

fn sandbox_info(d: &core_agent::podman::SandboxDir) -> SandboxDirInfo {
    SandboxDirInfo {
        pid: d.pid,
        alive: d.alive,
        path: d.path.display().to_string(),
    }
}

fn machine_views(manager: &manager_rs::manager::Manager) -> Vec<MachineView> {
    const GIB: u64 = 1024 * 1024 * 1024;
    let host = host_spec::host_spec();
    vec![MachineView {
        hostname: host.hostname,
        os: host.os,
        arch: host.arch,
        role: "backend".to_string(),
        ram_gib: host.memory_bytes / GIB,
        ok: true,
        local: true,
        agents: manager
            .snapshot()
            .into_iter()
            .map(|a| AgentBriefDto {
                name: a.agent,
                runs: a.runs,
                last_cmd: a.last_cmd,
            })
            .collect(),
        sandboxes: AgentSandbox::dirs().iter().map(sandbox_info).collect(),
    }]
}

/// State for the machines routes: agent inventory of this backend.
#[derive(Clone)]
struct MachinesState {
    manager: std::sync::Arc<manager_rs::manager::Manager>,
}

#[utoipa::path(
    get,
    path = "/api/machines",
    responses((status = 200, body = [MachineView]))
)]
async fn machines(State(state): State<MachinesState>) -> Json<Vec<MachineView>> {
    let manager = state.manager;
    Json(
        tokio::task::spawn_blocking(move || machine_views(&manager))
            .await
            .unwrap_or_default(),
    )
}

#[derive(Serialize, utoipa::ToSchema)]
struct SandboxLogEntry {
    role: String,
    content: String,
}

/// Transcript of the workspace sandbox at `path`, read from its persisted
/// state file (works even if the owning process is gone).
#[utoipa::path(
    get,
    path = "/api/sandbox/logs",
    params(("path" = String, Query)),
    responses((status = 200, body = [SandboxLogEntry]), (status = 400, body = str))
)]
async fn sandbox_logs(
    Query(req): Query<SandboxLogsRequest>,
) -> Result<Json<Vec<SandboxLogEntry>>, ApiError> {
    let path = std::path::PathBuf::from(&req.path);
    // Only ever serve persisted sandbox dirs under the temp sandbox prefix —
    // never arbitrary host paths.
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if !file_name.starts_with(core_agent::podman::SANDBOX_PREFIX) {
        return Err(ApiError::bad_request("not a sandbox directory"));
    }
    let history = tokio::task::spawn_blocking(move || core_agent::podman::load_transcript(&path))
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(
        history
            .into_iter()
            .map(|h| SandboxLogEntry {
                role: format!("{:?}", h.role).to_lowercase(),
                content: h.content,
            })
            .collect(),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SandboxLogsRequest {
    path: String,
}

#[utoipa::path(
    post,
    path = "/api/sandbox/purge",
    request_body = SandboxPurgeRequest,
    responses((status = 200, body = SandboxSweepReply), (status = 400, body = str))
)]
async fn purge_sandbox(
    Json(req): Json<SandboxPurgeRequest>,
) -> Result<Json<SandboxSweepReply>, ApiError> {
    let removed = AgentSandbox::purge_dir(req.pid).map_err(ApiError::bad_request)?;
    Ok(Json(SandboxSweepReply {
        removed: removed as usize,
    }))
}

#[utoipa::path(
    post,
    path = "/api/sandbox/sweep",
    responses((status = 200, body = SandboxSweepReply))
)]
async fn sweep_sandboxes() -> Json<SandboxSweepReply> {
    Json(SandboxSweepReply {
        removed: AgentSandbox::sweep(),
    })
}

#[derive(Serialize)]
pub struct AgentListReply {
    agents: Vec<serde_json::Value>,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentSpawnRequest {
    agent: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentSpawnReply {
    agent: String,
    work_tree: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentRunRequest {
    cmd: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentRunReply {
    agent: String,
    output: String,
}

async fn manager_list_agents(State(state): State<ManagerState>) -> Json<AgentListReply> {
    Json(AgentListReply {
        agents: state
            .manager
            .snapshot()
            .iter()
            .map(|a| serde_json::to_value(a).unwrap_or_default())
            .collect(),
    })
}

async fn spawn_agent(
    State(state): State<ManagerState>,
    Json(req): Json<AgentSpawnRequest>,
) -> Result<Json<AgentSpawnReply>, ApiError> {
    let work_tree = state
        .manager
        .spawn(&req.agent)
        .map_err(ApiError::bad_request)?;
    Ok(Json(AgentSpawnReply {
        agent: req.agent,
        work_tree: work_tree.display().to_string(),
    }))
}

async fn run_agent_command(
    State(state): State<ManagerState>,
    Path(agent): Path<String>,
    Json(req): Json<AgentRunRequest>,
) -> Result<Json<AgentRunReply>, ApiError> {
    let manager = Arc::clone(&state.manager);
    let cmd_agent = agent.clone();
    let output = tokio::task::spawn_blocking(move || manager.run(&cmd_agent, &req.cmd))
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(AgentRunReply { agent, output }))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentTokenRequest {
    project_id: Option<i64>,
    card_id: Option<i64>,
    thread_id: Option<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentTokenReply {
    token: String,
    agent: String,
    project_id: Option<i64>,
    card_id: Option<i64>,
    thread_id: Option<i64>,
    expires_at: String,
}

/// Issue a one-shot run ticket so an agent can post results back without a
/// human session. The plaintext token is shown once; only its SHA-256 hash is
/// stored, and it expires after `TOKEN_TTL_SECS`.
async fn issue_agent_run_token(
    State(state): State<ManagerState>,
    headers: http::HeaderMap,
    Path(agent): Path<String>,
    Json(req): Json<AgentTokenRequest>,
) -> Result<Json<AgentTokenReply>, ApiError> {
    let user = auth_user_from_store(&state.store, &headers).await?;
    require_edit(&AuthUser(user))?;
    let issued = state
        .store
        .issue_agent_token(&task_rs::NewAgentRunToken {
            agent: &agent,
            project_id: req.project_id,
            card_id: req.card_id,
            thread_id: req.thread_id,
            machine: &host_spec::host_spec().hostname,
        })
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(AgentTokenReply {
        token: issued.token,
        agent: issued.row.agent,
        project_id: issued.row.project_id,
        card_id: issued.row.card_id,
        thread_id: issued.row.thread_id,
        expires_at: issued.row.expires_at.to_rfc3339(),
    }))
}

async fn auth_user_from_store(
    store: &std::sync::Arc<crate::infra::postgres::Store>,
    headers: &http::HeaderMap,
) -> Result<task_rs::UserRow, ApiError> {
    let token = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX))
        .filter(|t| !t.starts_with(task_rs::TOKEN_PREFIX))
        .ok_or_else(|| ApiError(UNAUTHORIZED_MSG.to_string(), StatusCode::UNAUTHORIZED))?;
    store
        .auth(token)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError(UNAUTHORIZED_MSG.to_string(), StatusCode::UNAUTHORIZED))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentResultRequest {
    result: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentResultReply {
    card_comment: bool,
    thread_message: bool,
}

/// Agent callback authenticated by a run ticket: routes the result to the
/// card and/or thread bound to the ticket, then consumes the ticket.
async fn agent_results(
    State(state): State<TaskStore>,
    AuthAgent(ticket): AuthAgent,
    Json(req): Json<AgentResultRequest>,
) -> Result<Json<AgentResultReply>, ApiError> {
    let mut card_comment = false;
    let mut thread_message = false;
    if let Some(card_id) = ticket.card_id {
        state
            .store
            .add_comment(card_id, &ticket.agent, &req.result)
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        card_comment = true;
    }
    if let Some(thread_id) = ticket.thread_id {
        state
            .store
            .add_chat_message(thread_id, task_rs::ROLE_ASSISTANT, &req.result)
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        thread_message = true;
    }
    state
        .store
        .consume_agent_token(&ticket.token_hash)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(AgentResultReply {
        card_comment,
        thread_message,
    }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct ProjectAgentDto {
    name: String,
    card_ids: Vec<i64>,
    threads: i64,
    running: bool,
    machine: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ProjectAgentsReply {
    agents: Vec<ProjectAgentDto>,
}

/// Who works in this project: agents attached to cards, agents owning chat
/// threads, and agents currently holding a live run ticket.
async fn project_agents(
    State(state): State<TaskStore>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    _user: AuthUser,
) -> Result<Json<ProjectAgentsReply>, ApiError> {
    let cards = state
        .store
        .list(Some(id))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let threads = state
        .store
        .list_chat_threads(Some(id))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let runs = state
        .store
        .list_active_agent_tokens()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut merged: std::collections::BTreeMap<String, ProjectAgentDto> =
        std::collections::BTreeMap::new();
    for card in &cards {
        if let Some(name) = card.agent_name.as_deref() {
            let entry = merged
                .entry(name.to_owned())
                .or_insert_with(|| ProjectAgentDto {
                    name: name.to_owned(),
                    card_ids: Vec::new(),
                    threads: 0,
                    running: false,
                    machine: None,
                });
            entry.card_ids.push(card.id);
        }
        // A run record (last_agent) also surfaces the agent on the project,
        // without being a preference on the card.
        if let Some(name) = card.last_agent.as_deref()
            && card.run_status == task_rs::RUN_STATUS_RUNNING
        {
            let entry = merged
                .entry(name.to_owned())
                .or_insert_with(|| ProjectAgentDto {
                    name: name.to_owned(),
                    card_ids: Vec::new(),
                    threads: 0,
                    running: false,
                    machine: None,
                });
            entry.running = true;
        }
    }
    for thread in &threads {
        let entry = merged
            .entry(thread.agent.clone())
            .or_insert_with(|| ProjectAgentDto {
                name: thread.agent.clone(),
                card_ids: Vec::new(),
                threads: 0,
                running: false,
                machine: None,
            });
        entry.threads += 1;
    }
    for run in &runs {
        if run.project_id != Some(id) {
            continue;
        }
        let entry = merged
            .entry(run.agent.clone())
            .or_insert_with(|| ProjectAgentDto {
                name: run.agent.clone(),
                card_ids: Vec::new(),
                threads: 0,
                running: false,
                machine: None,
            });
        entry.running = true;
        if !run.machine.is_empty() {
            entry.machine = Some(run.machine.clone());
        }
    }
    Ok(Json(ProjectAgentsReply {
        agents: merged.into_values().collect(),
    }))
}

async fn agent_logs(
    State(state): State<ManagerState>,
    Path(agent): Path<String>,
) -> Result<Json<AgentLogsReply>, ApiError> {
    let manager = state.manager;
    let logs_agent = agent.clone();
    let logs = tokio::task::spawn_blocking(move || manager.logs(&logs_agent))
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(AgentLogsReply {
        agent: logs.agent,
        work_tree: logs.work_tree.display().to_string(),
        runs: logs.runs,
        transcript: logs.transcript,
        last_result: logs.last_result,
        machine: host_spec::host_spec().hostname,
    }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct JailResetReply {
    agent: String,
    /// Sandboxes (slots) that were torn down.
    finished: usize,
    /// Whether the browser profile volume existed and is now gone.
    profile_removed: bool,
}

/// Resets an agent's jail: every sandbox slot of the agent is torn down and
/// its browser profile volume deleted. The next run starts from a clean one.
async fn reset_agent_jail(
    State(state): State<ManagerState>,
    headers: http::HeaderMap,
    axum::extract::Path(agent): axum::extract::Path<String>,
) -> Result<Json<JailResetReply>, ApiError> {
    let user = bearer_user(&headers, "", &state.store).await?;
    require_edit(&user)?;
    let manager = Arc::clone(&state.manager);
    let name = agent.clone();
    let (finished, profile_removed) = tokio::task::spawn_blocking(move || {
        let finished = manager.finish_agent_slots(&name);
        (
            finished,
            core_agent::podman::Sandbox::remove_browser_profile(&name),
        )
    })
    .await
    .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(JailResetReply {
        agent,
        finished,
        profile_removed,
    }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentCacheView {
    agent: String,
    build: Option<String>,
    /// Built on the current default image: the agent's next run uses it.
    current: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SandboxImageReply {
    image: String,
    exists: bool,
    created: Option<String>,
    /// Build id label of the image.
    build: Option<String>,
    /// Build id of the sandbox build files the backend sees.
    context_build: Option<String>,
    /// The build files changed since the image was built.
    outdated: bool,
    caches: Vec<AgentCacheView>,
    job: crate::infra::sandbox_image::BuildJob,
}

/// The default sandbox image: is it current with its build files, which
/// agent caches will still be used, and the last rebuild.
async fn sandbox_image_status(
    State(state): State<ManagerState>,
    headers: http::HeaderMap,
) -> Result<Json<SandboxImageReply>, ApiError> {
    bearer_user(&headers, "", &state.store).await?;
    let report = tokio::task::spawn_blocking(core_agent::podman::image_build::report)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(SandboxImageReply {
        outdated: report.outdated(),
        image: report.image,
        exists: report.exists,
        created: report.created,
        build: report.build,
        context_build: report.context_build,
        caches: report
            .caches
            .into_iter()
            .map(|c| AgentCacheView {
                agent: c.agent,
                build: c.build,
                current: c.current,
            })
            .collect(),
        job: crate::infra::sandbox_image::job(),
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SandboxRebuildRequest {
    /// `--pull --no-cache`: new base images and fresh packages.
    #[serde(default)]
    fresh: bool,
}

/// Rebuilds the default sandbox image (owner only). Runs in the background;
/// poll `GET /api/sandbox/image`. Running sandboxes keep their old image.
async fn sandbox_image_rebuild(
    State(state): State<ManagerState>,
    headers: http::HeaderMap,
    Json(req): Json<SandboxRebuildRequest>,
) -> Result<Json<crate::infra::sandbox_image::BuildJob>, ApiError> {
    let user = bearer_user(&headers, "", &state.store).await?;
    require_owner(&user)?;
    use crate::infra::sandbox_image::{StartError, start};
    start(req.fresh).map(Json).map_err(|e| match e {
        StartError::AlreadyRunning => ApiError(e.message().to_owned(), StatusCode::CONFLICT),
        StartError::NoBuildFiles => ApiError::bad_request(e.message()),
    })
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentLogsReply {
    agent: String,
    work_tree: String,
    runs: u64,
    transcript: Vec<String>,
    last_result: Option<String>,
    /// Hostname of the machine holding this agent's sandbox.
    machine: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentWhereReply {
    agent: String,
    /// Hostname of the machine the agent runs on.
    machine: String,
    local: bool,
}

/// Which machine holds `agent` (this backend, when its manager has the
/// slot). 404 when nowhere.
async fn agent_whereis(
    State(state): State<MachinesState>,
    Path(agent): Path<String>,
) -> Result<Json<AgentWhereReply>, ApiError> {
    if agent.is_empty() {
        return Err(ApiError::bad_request("agent name required"));
    }
    let manager = state.manager;
    let agent_name = agent.clone();
    let found = tokio::task::spawn_blocking(move || {
        manager
            .snapshot()
            .iter()
            .any(|a| a.agent == agent_name)
            .then(|| (host_spec::host_spec().hostname, true))
    })
    .await
    .map_err(|e| ApiError::bad_request(e.to_string()))?;
    match found {
        Some((machine, local)) => Ok(Json(AgentWhereReply {
            agent,
            machine,
            local,
        })),
        None => Err(ApiError::not_found(format!(
            "agent {agent} is not running on any machine"
        ))),
    }
}

async fn finish_agent(
    State(state): State<ManagerState>,
    Path(agent): Path<String>,
) -> Result<Json<StoredOutcome>, ApiError> {
    const STATUS_FINISHED: &str = "finished";
    const STATUS_ERROR: &str = "error";
    let settings = Arc::new(SettingsState::load());
    let finish_agent_name = agent.clone();
    let manager = Arc::clone(&state.manager);
    let outcome = tokio::task::spawn_blocking(move || manager.finish(&finish_agent_name))
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    match &outcome {
        Ok(out) => {
            let (settings, agent, status) =
                (Arc::clone(&settings), out.agent.clone(), STATUS_FINISHED);
            let _ = tokio::task::spawn_blocking(move || {
                crate::infra::alerts::notify_agent_finished(&settings, &agent, status)
            })
            .await;
        }
        Err(_) => {
            let (settings, agent, status) = (Arc::clone(&settings), agent.clone(), STATUS_ERROR);
            let _ = tokio::task::spawn_blocking(move || {
                crate::infra::alerts::notify_agent_finished(&settings, &agent, status)
            })
            .await;
        }
    }
    let outcome = outcome.map_err(ApiError::bad_request)?;
    // Terminal output lands on the linked card as a comment; the manager slot
    // key is `agent#<card_id>`, so the card is recoverable from the slot name.
    if let Some(card_id) = slot_card_id(&agent) {
        let transcript = outcome
            .state
            .history
            .iter()
            .map(|e| format!("{:?}: {}", e.role, e.content))
            .collect::<Vec<_>>()
            .join("\n");
        state
            .store
            .add_comment(
                card_id,
                &outcome.agent,
                &output_comment(outcome.result.as_deref(), &transcript),
            )
            .await
            .map_err(store_err)?;
    }
    Ok(Json(StoredOutcome {
        agent: outcome.agent,
        result: outcome.result,
    }))
}

/// Card id from a manager slot key `agent#<card_id>`, if the slot is a card
/// run. Chat-only slots have no card and their output is not stored.
fn slot_card_id(slot: &str) -> Option<i64> {
    slot.rsplit_once(manager_rs::manager::TASK_KEY_SEP)?
        .1
        .parse()
        .ok()
}

const OUTPUT_COMMENT_MAX: usize = 8000;

fn output_comment(result: Option<&str>, transcript: &str) -> String {
    let mut body = result.unwrap_or_default().to_owned();
    if !transcript.is_empty() {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str("terminal:\n");
        body.push_str(&tail_chars(transcript, OUTPUT_COMMENT_MAX));
    }
    body
}

fn tail_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    s.chars().skip(n.saturating_sub(max)).collect()
}

#[derive(Serialize, utoipa::ToSchema)]
struct StoredOutcome {
    agent: String,
    result: Option<String>,
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "susutaku backend",
        license(name = "MIT", url = "https://opensource.org/licenses/MIT")
    ),
    paths(
        health,
        models,
        select_model,
        chat,
        codex_start,
        codex_status,
        codex_models,
        chat_codex,
        claude_start,
        claude_callback,
        claude_status,
        chat_claude,
        get_zai_settings,
        set_zai_settings,
        zai_quota,
        quota_board,
        zai_hi,
        get_system_prompt,
        set_system_prompt,
        get_client_env,
        set_client_env,
        get_task,
        list_artifacts,
        artifact_raw,
        delete_artifact,
        delete_artifacts,
        list_files,
        file_raw,
        create_file_dir,
        upload_file,
        rename_file,
        delete_file,
        get_alert_settings,
        set_alert_settings,
        get_local_endpoint,
        set_local_endpoint,
        chat_zai,
        render_prompt,
        list_sandboxes,
        host_spec_handler,
        purge_sandbox,
        sweep_sandboxes,
        list_cards,
        create_card,
        update_card,
        move_card,
        remove_card,
        get_agent,
        set_agent,
        list_card_runs,
        run_card,
        set_card_image,
        set_card_schedule,
        list_cronjobs,
        list_comments,
        add_comment,
        cancel_card_run,
        list_activity,
        list_notifications,
        read_notification,
        read_all_notifications,
        list_approval_requests,
        answer_request,
        login,
        logout,
        bootstrap,
        list_users,
        list_usernames,
        create_user,
        list_workspaces,
        create_workspace,
        delete_workspace,
        list_projects,
        create_project,
        delete_project,
        set_project_repo,
    ),
    components(schemas(
        ModelInfo,
        SelectRequest,
        SelectReply,
        ChatRequest,
        ChatReply,
        CodexStartReply,
        CodexStatusReply,
        CodexModelInfo,
        CodexChatRequest,
        ArtifactDto,
        ClaudeCodeRequest,
        ClaudeChatRequest,
        ZaiSettingsReply,
        ZaiSettingsRequest,
        ZaiQuotaReply,
        QuotaBoard,
        crate::infra::provider_quota::PlatformQuota,
        ZaiHiReply,
        ZaiModelReply,
        ZaiModelAction,
        SystemPromptReply,
        SystemPromptRequest,
        ClientEnvReply,
        ClientEnvRequest,
        AlertSettingsReply,
        AlertSettingsRequest,
        LocalEndpointReply,
        LocalEndpointRequest,
        ZaiChatRequest,
        PromptSectionDto,
        RenderPromptRequest,
        RenderPromptReply,
        SandboxDirInfo,
        HostSpec,
        SandboxPurgeRequest,
        SandboxSweepReply,
        CardDto,
        AgentDto,
        crate::app::card_run::RunRecord,
        CreateCardRequest,
        ListCardsQuery,
        MoveCardRequest,
        SetAgentRequest,
        SetScheduleRequest,
        CronJobDto,
        crate::app::schedule_work::CronJobState,
        UpdateCardRequest,
        CommentDto,
        ActivityDto,
        NotificationDto,
        ApprovalRequestsPage,
        ReadAllDto,
        AddCommentRequest,
        LoginRequest,
        LoginReply,
        ChangePasswordRequest,
        BootstrapReply,
        CreateUserRequest,
        UserDto,
        WorkspaceDto,
        ProjectDto,
        CreateWorkspaceRequest,
        CreateProjectRequest,
    ))
)]
struct ApiDoc;

#[derive(Deserialize, utoipa::ToSchema)]
struct ChatRequest {
    message: String,
    max_tokens: Option<usize>,
    /// "on" | "off" | "auto" (default: model decides, Zed-style).
    search: Option<String>,
    /// Emit a reasoning block (default: off — closed thinking).
    think: Option<bool>,
    /// Agent name from the chat modal; registers the exchange with the
    /// manager so the agent shows in machines with its transcript.
    agent: Option<String>,
    /// Model override for this turn: `provider:model` (e.g. `claude:sonnet`).
    #[serde(default)]
    model: Option<String>,
    /// Chat thread id; keeps the thread's own work tree across turns.
    thread_id: Option<i64>,
    /// Target task card: tool artifacts produced this turn (written files,
    /// images, text output) are attached to it as card resources.
    card_id: Option<i64>,
    /// Chat's project: with a bound agent, a no-tool answer to a work request
    /// is escalated to an opened card + run in this project.
    project_id: Option<i64>,
}
/// One tool call the agent made, for display in the chat UI.
#[derive(Serialize, utoipa::ToSchema)]
struct ToolUseDto {
    tool: String,
    input: String,
    ok: bool,
    summary: String,
    /// Files the call produced (also attached to the turn's target card).
    artifacts: Vec<ArtifactDto>,
}

impl ToolUseDto {
    fn from_use(u: &ToolUse) -> Self {
        Self {
            tool: TOOL_KIND_NAMES
                .iter()
                .find(|(_, k)| *k == u.kind)
                .map_or("unknown", |(n, _)| *n)
                .to_string(),
            input: u.input.clone(),
            ok: u.ok,
            summary: u.summary.clone(),
            artifacts: u
                .artifacts
                .iter()
                .map(|a| ArtifactDto {
                    kind: a.kind.as_str().to_string(),
                    path: a.path.clone(),
                    id: a.stored_id,
                })
                .collect(),
        }
    }
}

/// One file a tool call produced; also attached to the turn's target card.
#[derive(Serialize, utoipa::ToSchema)]
struct ArtifactDto {
    /// "image" | "text" | "file"
    kind: String,
    /// Workspace-relative path.
    path: String,
    /// Stored artifact (`/api/artifacts/{id}/raw`) for images and HTML pages.
    id: Option<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ChatReply {
    model: Option<String>,
    reply: String,
    searched: bool,
    /// Tool calls made this turn, in order (shell, search, fetch, board).
    tools: Vec<ToolUseDto>,
    prompt_tokens: usize,
    prompt_tps: f64,
    decode_tokens: usize,
    decode_tps: f64,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ModelInfo {
    name: String,
    loadable: bool,
    bytes: u64,
    engine: String,
    selected: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SelectRequest {
    name: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SelectReply {
    selected: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct CodexStartReply {
    authorize_url: String,
}

#[derive(Serialize, utoipa::ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum CodexTokenStatus {
    LoggedIn,
    Expired,
    Missing,
    AwaitingLogin,
    Failed,
}

#[derive(Serialize, utoipa::ToSchema)]
struct CodexStatusReply {
    status: CodexTokenStatus,
    cli_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct CodexModelInfo {
    id: String,
    label: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CodexChatRequest {
    message: String,
    /// "gpt-5-codex" | "gpt-5" | "gpt-5-mini" (default: gpt-5-codex).
    model: Option<String>,
    /// Server-side thread id; when set, prior turns are replayed into the
    /// prompt and the exchange is persisted to Postgres.
    thread_id: Option<i64>,
    /// Mentioned task card; its snapshot grounds the codex turn.
    card_id: Option<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ZaiSettingsReply {
    api_key_set: bool,
    model: String,
    models: Vec<ZaiModelReply>,
    /// Daily automatic z.ai ping time, `HH:MM` in the configured timezone.
    say_hi_time: Option<String>,
    /// When set, the ping repeats every N minutes after the start time.
    say_hi_interval_mins: Option<u64>,
    /// IANA timezone used for the schedule and quota reset display.
    timezone: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ZaiModelReply {
    model: String,
    api_key_set: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
enum ZaiModelAction {
    /// Create a model entry; it must carry its own api key.
    Add {
        model: String,
        api_key: String,
    },
    /// Replace the stored key of an existing model.
    SetKey {
        model: String,
        api_key: String,
    },
    Remove {
        model: String,
    },
    SetActive {
        model: String,
    },
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ZaiSettingsRequest {
    /// Omit or send empty to keep the saved key; the saved key is never returned.
    api_key: Option<String>,
    model: Option<String>,
    /// `HH:MM` daily say-hi schedule. Omit to leave unchanged, null to clear.
    say_hi_time: Option<Option<String>>,
    /// Repeat interval in minutes. Omit to leave unchanged, null for once a day.
    say_hi_interval_mins: Option<Option<u64>>,
    /// IANA timezone name. Omit to leave unchanged, null for server-local time.
    timezone: Option<Option<String>>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ClientEnvReply {
    reported: bool,
    user_agent: String,
    platform: String,
    language: String,
    timezone: String,
    screen: String,
    workspace_path: String,
    hostname: String,
    os: String,
    arch: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ClientEnvRequest {
    user_agent: String,
    platform: String,
    language: String,
    timezone: String,
    screen: String,
    workspace_path: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ZaiChatRequest {
    message: String,
    model: Option<String>,
    system: Option<Vec<PromptSectionDto>>,
    /// Agent name from the chat modal; registers the exchange with the
    /// manager so the agent shows in machines with its transcript.
    agent: Option<String>,
    /// Server-side thread id; when set, the turn is stored in Postgres.
    thread_id: Option<i64>,
    /// Optional image as a data URL (`data:image/png;base64,…`). Gated by the
    /// agent's `receive_images` flag.
    #[serde(default)]
    image: Option<String>,
    /// Target task card: tool artifacts produced this turn are attached to
    /// it as card resources.
    #[serde(default)]
    card_id: Option<i64>,
    /// Chat's project: with a bound agent, a no-tool answer to a work request
    /// is escalated to an opened card + run in this project.
    #[serde(default)]
    project_id: Option<i64>,
    /// Client-generated id for this run; when set, the run can be cancelled
    /// via `/api/chat/zai/cancel`.
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct PromptSectionDto {
    role: String,
    body: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct RenderPromptRequest {
    sections: Vec<PromptSectionDto>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct RenderPromptReply {
    rendered: String,
    chars: usize,
    max_chars: usize,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SandboxPurgeRequest {
    pid: u32,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SandboxSweepReply {
    removed: usize,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CreateCardRequest {
    column_id: String,
    title: String,
    description: Option<String>,
    /// "low" | "normal" | "high" | "critical" (default: normal).
    priority: Option<String>,
    /// Owning project — a task lives in exactly one project.
    project_id: Option<i64>,
    /// JSON array of label strings, e.g. ["bug","infra"].
    labels: Option<String>,
    /// JSON array of {text, done} objects.
    checklist: Option<String>,
    /// Story points.
    estimate: Option<i32>,
}

#[derive(Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
struct ListCardsQuery {
    /// Only cards of this project; omit for all cards.
    project_id: Option<i64>,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct MoveCardRequest {
    column_id: String,
    position: i32,
}

/// Create-task body for `POST /api/tasks`; `status` defaults to todo.
#[derive(Deserialize, utoipa::ToSchema)]
struct CreateTaskRequest {
    title: String,
    description: Option<String>,
    /// "low" | "normal" | "high" | "critical" (default: normal).
    priority: Option<String>,
    /// Owning project — a task lives in exactly one project.
    project_id: Option<i64>,
    /// todo | in_progress | review | conflict | done | failed (default: todo).
    status: Option<String>,
}

/// Body of `PATCH /api/tasks/{id}/status`.
#[derive(Deserialize, utoipa::ToSchema)]
struct SetTaskStatusRequest {
    /// todo | in_progress | review | conflict | done | failed.
    status: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SetAgentRequest {
    name: String,
    /// Arbitrary JSON state saved with the agent on the card.
    state: Option<serde_json::Value>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct CardDto {
    id: i64,
    column_id: String,
    project_id: Option<i64>,
    title: String,
    description: String,
    priority: String,
    position: i32,
    agent_name: Option<String>,
    /// JSON-encoded agent state, if an agent is attached.
    agent_state: Option<serde_json::Value>,
    /// Last recorded run status; a record, not a preference.
    run_status: String,
    /// Agent that executed the most recent run.
    last_agent: Option<String>,
    assignee: Option<String>,
    /// Sandbox image used by the card's runs; null = default.
    image: Option<String>,
    cron: Option<String>,
    deadline: Option<String>,
    /// JSON array of label strings.
    labels: Option<String>,
    /// JSON array of {text, done} objects.
    checklist: Option<String>,
    estimate: Option<i32>,
    /// Canonical workflow status (todo | in_progress | review | conflict | done | failed).
    status: String,
}

impl From<task_rs::CardRow> for CardDto {
    fn from(r: task_rs::CardRow) -> Self {
        let status = task_rs::TaskStatus::parse(&r.column_id);
        Self {
            id: r.id,
            column_id: r.column_id,
            project_id: r.project_id,
            title: r.title,
            description: r.description,
            priority: r.priority,
            position: r.position,
            agent_name: r.agent_name,
            agent_state: r.agent_state.and_then(|s| serde_json::from_str(&s).ok()),
            run_status: r.run_status,
            last_agent: r.last_agent,
            assignee: r.assignee,
            image: r.image,
            cron: r.cron,
            deadline: r.deadline,
            labels: r.labels,
            checklist: r.checklist,
            estimate: r.estimate,
            status: status.as_str().to_owned(),
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct UpdateCardRequest {
    title: String,
    description: String,
    /// Person assigned to this card; null to unassign.
    assignee: Option<String>,
    /// Target date (ISO `YYYY-MM-DD`); empty string clears it.
    deadline: Option<String>,
    /// "low" | "normal" | "high" | "critical"; null leaves unchanged.
    priority: Option<String>,
    /// JSON array of label strings; null leaves unchanged, empty string clears.
    labels: Option<String>,
    /// JSON array of {text, done} objects; null leaves unchanged, empty string clears.
    checklist: Option<String>,
    /// Story points; null leaves unchanged.
    estimate: Option<i32>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct CommentDto {
    id: i64,
    card_id: i64,
    author: String,
    body: String,
    created_at: String,
}

impl From<task_rs::CommentRow> for CommentDto {
    fn from(c: task_rs::CommentRow) -> Self {
        Self {
            id: c.id,
            card_id: c.card_id,
            author: c.author,
            body: c.body,
            created_at: c.created_at.to_rfc3339(),
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct ActivityDto {
    id: i64,
    kind: String,
    message: String,
    created_at: String,
}

impl From<task_rs::ActivityRow> for ActivityDto {
    fn from(r: task_rs::ActivityRow) -> Self {
        Self {
            id: r.id,
            kind: r.kind,
            message: r.message,
            created_at: r.created_at.to_rfc3339(),
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AddCommentRequest {
    body: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SetCardImageRequest {
    /// Sandbox image name, or null to clear.
    image: Option<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SetScheduleRequest {
    /// 5-field cron expression (UTC), or null to unschedule the card.
    cron: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ResourceDto {
    id: i64,
    card_id: i64,
    name: String,
    content: String,
    created_at: String,
}

impl From<&task_rs::ResourceRow> for ResourceDto {
    fn from(r: &task_rs::ResourceRow) -> Self {
        Self {
            id: r.id,
            card_id: r.card_id,
            name: r.name.clone(),
            content: r.content.clone(),
            created_at: r.created_at.to_rfc3339(),
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentConfigRequest {
    name: String,
    model: Option<String>,
    persona: Option<String>,
    prompt: Option<String>,
    output: Option<String>,
    /// Tool allow-list (search|fetch|shell|board); empty = all tools.
    #[serde(default)]
    allowed_tools: Vec<String>,
    /// False = the agent must never receive images. Defaults to true.
    #[serde(default = "default_true")]
    receive_images: bool,
    /// Reasoning depth: "off" (default) | "low" | "medium" | "high".
    #[serde(default)]
    thinking: Option<String>,
    /// Context-window budget in tokens (default 128000).
    ctx_limit: Option<i64>,
    /// Full-context behaviour: "warn" (default) | "new_thread" | "keep_going".
    #[serde(default)]
    ctx_policy: Option<String>,
    /// Claude Code-style policy `{mode, allow, ask, deny}`. Omitted on
    /// create = default policy; omitted on update = keep the stored one.
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    permissions: Option<task_rs::PermissionsDoc>,
}

/// Strict policy validation: bad rules/modes are a 400, and only the owner
/// may put an agent in bypass or auto mode.
fn valid_permissions(
    user: &AuthUser,
    doc: Option<&task_rs::PermissionsDoc>,
) -> Result<Option<task_rs::Permissions>, ApiError> {
    let Some(doc) = doc else {
        return Ok(None);
    };
    let policy = task_rs::Permissions::from_doc(doc).map_err(ApiError::bad_request)?;
    if policy.mode.is_owner_only() && parse_role(&user.0.role)? != task_rs::Role::Owner {
        return Err(ApiError(
            format!("only the owner may set {} mode", policy.mode.as_str()),
            StatusCode::FORBIDDEN,
        ));
    }
    Ok(Some(policy))
}

fn default_true() -> bool {
    true
}

const DEFAULT_CTX_TOKENS: i64 = 128000;

fn valid_ctx_policy(policy: Option<&str>) -> Result<String, ApiError> {
    let Some(policy) = policy.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(task_rs::CtxPolicy::default().as_str().to_owned());
    };
    task_rs::CtxPolicy::parse(policy)
        .map(|p| p.as_str().to_owned())
        .ok_or_else(|| ApiError::bad_request(format!("unknown ctx policy: {policy}")))
}

fn valid_ctx_limit(limit: Option<i64>) -> Result<i64, ApiError> {
    match limit {
        None => Ok(DEFAULT_CTX_TOKENS),
        Some(v) if v > 0 => Ok(v),
        Some(v) => Err(ApiError::bad_request(format!("invalid ctx limit: {v}"))),
    }
}

fn valid_thinking(level: Option<&str>) -> Result<String, ApiError> {
    let Some(level) = level.map(str::trim).filter(|l| !l.is_empty()) else {
        return Ok(task_rs::ThinkLevel::default().as_str().to_owned());
    };
    task_rs::ThinkLevel::parse(level)
        .map(|l| l.as_str().to_owned())
        .ok_or_else(|| ApiError::bad_request(format!("unknown thinking level: {level}")))
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentConfigDto {
    id: i64,
    name: String,
    model: String,
    persona: String,
    prompt: String,
    output: String,
    allowed_tools: Vec<String>,
    receive_images: bool,
    thinking: String,
    ctx_limit: i64,
    ctx_policy: String,
    /// Claude Code-style policy `{mode, allow, ask, deny}`.
    #[schema(value_type = Object)]
    permissions: task_rs::PermissionsDoc,
}

impl From<task_rs::AgentConfigRow> for AgentConfigDto {
    fn from(r: task_rs::AgentConfigRow) -> Self {
        let permissions = r.permissions().to_doc();
        Self {
            id: r.id,
            name: r.name,
            model: r.model,
            persona: r.persona,
            prompt: r.prompt,
            output: r.output,
            allowed_tools: r.allowed_tools,
            receive_images: r.receive_images,
            thinking: r.thinking,
            ctx_limit: r.ctx_limit,
            permissions,
            ctx_policy: r.ctx_policy,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct SkillDto {
    id: i64,
    name: String,
    body: String,
}

impl From<task_rs::SkillRow> for SkillDto {
    fn from(s: task_rs::SkillRow) -> Self {
        Self {
            id: s.id,
            name: s.name,
            body: s.body,
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SkillRequest {
    name: String,
    body: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AgentSkillRequest {
    skill_id: i64,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AgentDto {
    name: String,
    state: serde_json::Value,
    /// Runner kind: "human" | "pinned".
    runner: String,
    run_status: String,
    last_agent: Option<String>,
}

impl From<task_rs::AgentState> for AgentDto {
    fn from(a: task_rs::AgentState) -> Self {
        Self {
            name: a.name,
            state: a.state,
            runner: task_rs::RUNNER_HUMAN.into(),
            run_status: task_rs::RUN_STATUS_IDLE.into(),
            last_agent: None,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct CardRunDto {
    id: i64,
    trigger: String,
    agent: String,
    ok: bool,
    summary: String,
    started_at: String,
    finished_at: Option<String>,
}

impl From<task_rs::RunRecordRow> for CardRunDto {
    fn from(r: task_rs::RunRecordRow) -> Self {
        Self {
            id: r.id,
            trigger: r.trigger,
            agent: r.agent,
            ok: r.ok,
            summary: r.summary,
            started_at: r.started_at.to_rfc3339(),
            finished_at: r.finished_at.map(|t| t.to_rfc3339()),
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct LoginReply {
    token: String,
    username: String,
    /// "owner" | "super_admin" | "admin" | "editor" | "viewer"
    role: String,
    /// True when the account must change its password before any other call.
    must_change_password: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ChangePasswordRequest {
    old_password: String,
    new_password: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct BootstrapReply {
    needs_setup: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CreateUserRequest {
    username: String,
    /// Minimum 8 chars — hashed with argon2, never stored in plain text.
    password: String,
    /// "owner" | "super_admin" | "admin" | "editor" | "viewer"
    role: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct UserDto {
    id: i64,
    username: String,
    role: String,
    must_change_password: bool,
}

impl From<task_rs::UserRow> for UserDto {
    fn from(u: task_rs::UserRow) -> Self {
        Self {
            id: u.id,
            username: u.username,
            role: u.role,
            must_change_password: u.must_change_password,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct WorkspaceDto {
    id: i64,
    name: String,
}

impl From<task_rs::WorkspaceRow> for WorkspaceDto {
    fn from(w: task_rs::WorkspaceRow) -> Self {
        Self {
            id: w.id,
            name: w.name,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct ProjectDto {
    id: i64,
    workspace_id: i64,
    name: String,
    /// Bound git repository; card runs start with it cloned.
    repo_url: Option<String>,
}

impl From<task_rs::ProjectRow> for ProjectDto {
    fn from(p: task_rs::ProjectRow) -> Self {
        Self {
            id: p.id,
            workspace_id: p.workspace_id,
            name: p.name,
            repo_url: p.repo_url,
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CreateWorkspaceRequest {
    name: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CreateProjectRequest {
    name: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SetProjectRepoRequest {
    /// `https://…` URL or GitHub `owner/name`; null or blank unbinds.
    repo_url: Option<String>,
}

struct ApiError(String, StatusCode);

impl ApiError {
    const NOT_FOUND_MSG: &'static str = "not found";

    fn internal(msg: impl Into<String>) -> Self {
        Self(msg.into(), StatusCode::INTERNAL_SERVER_ERROR)
    }

    fn bad_request(msg: impl Into<String>) -> Self {
        Self(msg.into(), StatusCode::BAD_REQUEST)
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self(msg.into(), StatusCode::NOT_FOUND)
    }

    fn forbidden(msg: impl Into<String>) -> Self {
        Self(msg.into(), StatusCode::FORBIDDEN)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let Self(msg, status) = self;
        let status = match &*msg {
            m if m.starts_with("no loadable model") => StatusCode::NOT_FOUND,
            m if m == Self::NOT_FOUND_MSG => StatusCode::NOT_FOUND,
            m if m == UNAUTHORIZED_MSG => StatusCode::UNAUTHORIZED,
            m if m == FORBIDDEN_MSG => StatusCode::FORBIDDEN,
            _ => status,
        };
        tracing::debug!(status = status.as_u16(), error = %msg, "api error");
        (status, msg).into_response()
    }
}

// ── MCP connections (owner only: stdio servers run on the backend host) ──

/// One configured server with secrets masked, plus its live status.
#[derive(Serialize)]
struct McpServerView {
    #[serde(flatten)]
    server: crate::infra::settings::mcp::McpServer,
    #[serde(flatten)]
    status: crate::infra::mcp::ServerStatus,
}

fn mcp_view(
    reg: &crate::infra::mcp::McpRegistry,
    s: &crate::infra::settings::mcp::McpServer,
) -> McpServerView {
    McpServerView {
        server: s.masked(),
        status: reg.status(&s.name),
    }
}

fn mcp_list(reg: &crate::infra::mcp::McpRegistry) -> Json<Vec<McpServerView>> {
    Json(reg.servers().iter().map(|s| mcp_view(reg, s)).collect())
}

async fn list_mcp_servers(user: AuthUser) -> Result<Json<Vec<McpServerView>>, ApiError> {
    require_owner(&user)?;
    Ok(mcp_list(&crate::infra::mcp::registry()))
}

/// Save a server, then connect it so the reply shows its tools or error.
async fn put_mcp_server(
    user: AuthUser,
    Json(server): Json<crate::infra::settings::mcp::McpServer>,
) -> Result<Json<Vec<McpServerView>>, ApiError> {
    require_owner(&user)?;
    let reg = crate::infra::mcp::registry();
    let saved = reg
        .upsert(server)
        .map_err(|e| ApiError(e, StatusCode::BAD_REQUEST))?;
    if saved.enabled {
        let r = Arc::clone(&reg);
        let _ = tokio::task::spawn_blocking(move || r.refresh(&saved.name)).await;
    }
    Ok(mcp_list(&reg))
}

async fn delete_mcp_server(
    user: AuthUser,
    Path(name): Path<String>,
) -> Result<Json<Vec<McpServerView>>, ApiError> {
    require_owner(&user)?;
    let reg = crate::infra::mcp::registry();
    reg.remove(&name)
        .map_err(|e| ApiError(e, StatusCode::NOT_FOUND))?;
    Ok(mcp_list(&reg))
}

/// Reconnect and list tools: the "test connection" button.
async fn test_mcp_server(
    user: AuthUser,
    Path(name): Path<String>,
) -> Result<Json<McpServerView>, ApiError> {
    require_owner(&user)?;
    let reg = crate::infra::mcp::registry();
    let r = Arc::clone(&reg);
    let n = name.clone();
    tokio::task::spawn_blocking(move || r.refresh(&n))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError(e, StatusCode::NOT_FOUND))?;
    let server = reg
        .servers()
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| {
            ApiError(
                format!("MCP server {name:?} not found"),
                StatusCode::NOT_FOUND,
            )
        })?;
    Ok(Json(mcp_view(&reg, &server)))
}

// ── MCP OAuth sign-in (owner starts it; the provider redirects the browser back) ──

/// The redirect URI registered at the provider ends in this route.
pub const MCP_OAUTH_CALLBACK_ROUTE: &str = "/api/mcp/oauth/callback";
const OAUTH_PAGE_OK: &str = "Signed in";
const OAUTH_PAGE_FAILED: &str = "Sign-in failed";
const OAUTH_PAGE_CLOSE: &str = "You can close this tab and go back to susutaku.";

#[derive(Serialize)]
struct McpOAuthStart {
    /// The provider's consent page: open it in the owner's browser.
    url: String,
}

/// Start a sign-in for one server.
async fn start_mcp_oauth(
    user: AuthUser,
    Path(name): Path<String>,
) -> Result<Json<McpOAuthStart>, ApiError> {
    require_owner(&user)?;
    crate::infra::mcp::registry()
        .oauth_begin(&name)
        .map(|url| Json(McpOAuthStart { url }))
        .map_err(|e| ApiError(e, StatusCode::BAD_REQUEST))
}

/// Trade the provider's redirect for tokens and connect. Blocking work.
async fn finish_oauth(redirected: String) -> Result<String, String> {
    let reg = crate::infra::mcp::registry();
    tokio::task::spawn_blocking(move || {
        let callback = crate::infra::mcp_oauth::parse_callback(&redirected)?;
        reg.oauth_finish(&callback)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|inner| inner)
}

#[derive(Deserialize)]
struct McpOAuthFinish {
    /// The address the browser landed on after consent (or its query).
    url: String,
}

/// Paste-back: for a browser that cannot reach the redirect URI itself.
async fn finish_mcp_oauth(
    user: AuthUser,
    Json(body): Json<McpOAuthFinish>,
) -> Result<Json<Vec<McpServerView>>, ApiError> {
    require_owner(&user)?;
    finish_oauth(body.url)
        .await
        .map_err(|e| ApiError(e, StatusCode::BAD_REQUEST))?;
    Ok(mcp_list(&crate::infra::mcp::registry()))
}

fn html_escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

/// The provider's redirect. No login here: the browser arrives without the
/// bearer token, and the single-use `state` of a sign-in the owner started
/// is what authorizes it.
async fn mcp_oauth_callback(parts: axum::extract::RawQuery) -> Response {
    let (status, title, detail) = match finish_oauth(parts.0.unwrap_or_default()).await {
        Ok(server) => (
            StatusCode::OK,
            OAUTH_PAGE_OK,
            format!("{server} is connected."),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, OAUTH_PAGE_FAILED, e),
    };
    let page = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><main><h1>{title}</h1><p>{}</p><p>{OAUTH_PAGE_CLOSE}</p></main></body></html>",
        html_escape(&detail)
    );
    (status, axum::response::Html(page)).into_response()
}

/// Sign out of one server (forget its refresh token).
async fn disconnect_mcp_oauth(
    user: AuthUser,
    Path(name): Path<String>,
) -> Result<Json<Vec<McpServerView>>, ApiError> {
    require_owner(&user)?;
    let reg = crate::infra::mcp::registry();
    reg.oauth_disconnect(&name)
        .map_err(|e| ApiError(e, StatusCode::BAD_REQUEST))?;
    Ok(mcp_list(&reg))
}

// ── sandbox resource limits (owner only: they guard the host) ──

/// Saved overrides plus the limits now in force (sizes in MiB, 0 = none).
#[derive(Serialize)]
struct SandboxLimitsView {
    saved: crate::infra::settings::sandbox::SandboxLimitsSetting,
    effective: crate::infra::settings::sandbox::SandboxLimitsSetting,
}

fn sandbox_limits_view() -> SandboxLimitsView {
    use crate::infra::settings::sandbox::{SandboxLimitsSetting, setting};
    SandboxLimitsView {
        saved: setting(),
        effective: SandboxLimitsSetting::from_limits(&core_agent::podman::SandboxLimits::default()),
    }
}

async fn get_sandbox_limits(user: AuthUser) -> Result<Json<SandboxLimitsView>, ApiError> {
    require_owner(&user)?;
    Ok(Json(sandbox_limits_view()))
}

/// Replace the saved overrides (an omitted field = built-in default).
async fn put_sandbox_limits(
    user: AuthUser,
    Json(req): Json<crate::infra::settings::sandbox::SandboxLimitsSetting>,
) -> Result<Json<SandboxLimitsView>, ApiError> {
    require_owner(&user)?;
    crate::infra::settings::sandbox::save(&req)
        .map_err(|e| ApiError(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(sandbox_limits_view()))
}

// ── default agent: runs cards / routines / chat turns that name none ──

#[derive(Serialize, Deserialize)]
struct DefaultAgentView {
    /// `None` = no default (agentless cards fail as before).
    agent: Option<String>,
}

async fn get_default_agent(_user: AuthUser) -> Json<DefaultAgentView> {
    Json(DefaultAgentView {
        agent: crate::infra::settings::default_agent::get(),
    })
}

async fn put_default_agent(
    State(state): State<TaskStore>,
    user: AuthUser,
    Json(req): Json<DefaultAgentView>,
) -> Result<Json<DefaultAgentView>, ApiError> {
    require_owner(&user)?;
    let name = req
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(name) = name {
        let known = state
            .app
            .agents
            .by_name(name)
            .await
            .map_err(cfg_err)?
            .is_some();
        if !known {
            return Err(ApiError(
                format!("no such agent {name:?}"),
                StatusCode::BAD_REQUEST,
            ));
        }
    }
    crate::infra::settings::default_agent::save(name)
        .map_err(|e| ApiError(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(DefaultAgentView {
        agent: name.map(str::to_owned),
    }))
}

// ── web search engine (owner only: it holds an API key) ──

/// The saved engine; the Brave key never leaves the backend.
#[derive(Serialize)]
struct SearchEngineView {
    engine: &'static str,
    url: String,
    api_key_set: bool,
}

fn search_view(e: &core_agent::toolcall::web_search::SearchEngine) -> SearchEngineView {
    use core_agent::toolcall::web_search::SearchEngine as E;
    SearchEngineView {
        engine: e.id(),
        url: match e {
            E::Searxng { url } => url.clone(),
            _ => String::new(),
        },
        api_key_set: matches!(e, E::Brave { api_key } if !api_key.is_empty()),
    }
}

#[derive(Deserialize)]
struct SearchEngineRequest {
    engine: String,
    /// Brave key; omitted keeps the stored one.
    api_key: Option<String>,
    url: Option<String>,
}

async fn get_search_engine(user: AuthUser) -> Result<Json<SearchEngineView>, ApiError> {
    require_owner(&user)?;
    Ok(Json(search_view(&crate::infra::settings::search::engine())))
}

async fn put_search_engine(
    user: AuthUser,
    Json(req): Json<SearchEngineRequest>,
) -> Result<Json<SearchEngineView>, ApiError> {
    use core_agent::toolcall::web_search::SearchEngine as E;
    require_owner(&user)?;
    let bad = |e: String| ApiError(e, StatusCode::BAD_REQUEST);
    let current = crate::infra::settings::search::engine();
    let engine = match req.engine.as_str() {
        "duckduckgo" => E::DuckDuckGo,
        "brave" => E::Brave {
            api_key: match (req.api_key, &current) {
                (Some(k), _) => k.trim().to_owned(),
                (None, E::Brave { api_key }) => api_key.clone(),
                (None, _) => String::new(),
            },
        },
        "searxng" => E::Searxng {
            url: req.url.unwrap_or_default().trim().to_owned(),
        },
        other => {
            return Err(bad(format!(
                "unknown engine {other:?} (duckduckgo|brave|searxng)"
            )));
        }
    };
    crate::infra::settings::search::save(&engine).map_err(bad)?;
    Ok(Json(search_view(&engine)))
}

#[derive(Deserialize)]
struct SearchTestRequest {
    query: String,
}

#[derive(Serialize)]
struct SearchHitView {
    title: String,
    url: String,
    snippet: String,
}

/// Run one search with the saved engine: the "test search" button.
async fn test_search_engine(
    user: AuthUser,
    Json(req): Json<SearchTestRequest>,
) -> Result<Json<Vec<SearchHitView>>, ApiError> {
    require_owner(&user)?;
    let engine = crate::infra::settings::search::engine();
    let hits = tokio::task::spawn_blocking(move || engine.search(req.query.trim()))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError(e, StatusCode::BAD_GATEWAY))?;
    Ok(Json(
        hits.into_iter()
            .map(|h| SearchHitView {
                title: h.title,
                url: h.url,
                snippet: h.snippet,
            })
            .collect(),
    ))
}
