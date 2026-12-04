use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use backend::api;
use backend::app::ChatUseCase;
use backend::app::board::BoardService;
use backend::infra::model_client::RemoteModel;
use backend::infra::podman::AgentSandbox;
use backend::infra::postgres::connect;
use backend::infra::qdant::chat_memory;
use backend::infra::search::{PageFetcher, WebSearch};
use backend::infra::settings::local;
use backend::port::outbound::ChatMemory;
use manager_rs::manager::Manager;
use tracing_subscriber::EnvFilter;

const PORT: u16 = 8991;
const DEFAULT_LOG_LEVEL: &str = "info";
/// Local OpenAI-compatible server (llama.cpp `llama-server` default port;
/// LM Studio uses :1234). Overridden by the saved Local provider endpoint.
const SERVER_URL: &str = "http://127.0.0.1:8080";
const SERVER_URL_ENV: &str = "SUSUTAKU_LOCAL_MODEL_URL";
const HEALTH_INTERVAL: Duration = Duration::from_secs(5 * 60);

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

/// The Local provider: saved endpoint (else env/default) and saved key.
fn local_model() -> RemoteModel {
    let saved = local::read_saved().unwrap_or_default();
    let url = Some(saved.endpoint)
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| env_or(SERVER_URL_ENV, SERVER_URL));
    RemoteModel::new(&url).with_api_key(&saved.api_key)
}

fn chat_memory() -> Option<Arc<dyn ChatMemory>> {
    chat_memory::from_env().map(|m| Arc::new(m) as Arc<dyn ChatMemory>)
}

fn init_tracing() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_LEVEL));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn spawn_health_log(manager: Arc<Manager>) {
    tokio::spawn(async move {
        let start = tokio::time::Instant::now() + HEALTH_INTERVAL;
        let mut tick = tokio::time::interval_at(start, HEALTH_INTERVAL);
        loop {
            tick.tick().await;
            let agents = manager.snapshot();
            if agents.is_empty() {
                tracing::info!("health: no agents");
            }
            for a in agents {
                tracing::info!(
                    "health: agent {} runs {} work_tree {}",
                    a.agent,
                    a.runs,
                    a.work_tree.display()
                );
            }
        }
    });
}

#[tokio::main]
async fn main() {
    init_tracing();
    let task_store = Arc::new(connect().await);
    match task_store.reset_stale_runs().await {
        Ok(n) if n > 0 => tracing::info!("recovered {n} stale run(s) after restart"),
        Ok(_) => {}
        Err(err) => tracing::warn!("stale run recovery failed: {err}"),
    }
    let model = Arc::new(local_model());
    let sandbox = Arc::new(AgentSandbox::restore().expect("agent sandbox init"));
    let codex_workspace = sandbox.root();
    let manager = Manager::new();
    // One registry turns an agent's `provider:model` into an engine.
    let providers = Arc::new(backend::infra::providers::ProviderRegistry::new(
        model.clone(),
        codex_workspace.clone(),
    ));
    let board = Arc::new(BoardService::new(
        task_store.clone(),
        Some(model.clone()),
        Some(providers.clone()),
        Some(Arc::new(backend::app::card_run::WorkTree::new(
            manager.clone(),
        ))),
    ));
    api::seed_project_skill(&task_store).await;
    let skills = Arc::new(backend::domain::SkillService::new(Arc::new(
        backend::infra::postgres::PgTask::new(task_store.clone()),
    )));
    let agents: Arc<dyn backend::port::outbound::AgentConfigRepo> =
        Arc::new(backend::infra::postgres::PgTask::new(task_store.clone()));
    let resources = std::sync::Arc::new(backend::domain::ResourceService::new(Arc::new(
        backend::infra::postgres::PgTask::new(task_store.clone()),
    )));
    let use_case = Arc::new(
        ChatUseCase::new(
            Arc::new(WebSearch),
            Arc::new(PageFetcher),
            sandbox.clone(),
            model.clone(),
            model.clone(),
            chat_memory(),
            board,
            agents,
        )
        .with_resources(resources)
        .with_agent_run(Arc::new(backend::infra::manager_run::ManagerRun::new(
            manager.clone(),
        )))
        .with_thread_envs(Arc::new(backend::infra::thread_env::ThreadEnvManager::new()))
        .with_mem_notes(Arc::new(backend::infra::mem_notes::MemNotes::new()))
        .with_skills(skills)
        // plain /api/chat turns wait for answers the UI finds by polling
        .with_approvals(Arc::new(backend::app::approval::StreamApprovals::polled(
            backend::app::approval::global(),
        )))
        .with_engines(providers.clone()),
    );

    spawn_health_log(manager.clone());
    let addr = SocketAddr::from(([0, 0, 0, 0], PORT));
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind");
    // MCP connections: agents call their tools as `TOOL: MCP server.tool {..}`
    let mcp = backend::infra::mcp::registry();
    mcp.refresh_all();
    backend::port::outbound::install_mcp(mcp);
    tracing::info!("backend listening on http://{addr}");
    axum::serve(
        listener,
        api::router(
            use_case,
            model.clone(),
            codex_workspace,
            sandbox.clone(),
            task_store,
            manager,
            model.clone(),
            providers,
        ),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .expect("serve");
}
