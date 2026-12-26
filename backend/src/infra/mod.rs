//! Infrastructure adapters: model/chat providers, persistence, client nodes,
//! sandbox, web search, settings and alerts.

pub mod agent_sessions;
pub mod alerts;
pub mod screenshot;
pub mod claude;
pub mod card_workspace;
pub mod cli_child;
pub mod client;
pub mod codex;
pub mod files;

pub mod manager_run;
pub mod mcp;
pub mod github_device;
pub mod mcp_oauth;
pub mod mem_notes;
pub mod model_client;
pub mod podman;
pub mod postgres;
pub mod providers;
pub mod provider_quota;
pub mod run_tapes;
pub mod sandbox_image;
pub mod search;
pub mod settings;
pub mod thread_env;
pub mod wallet;
pub mod workspace_seed;
pub mod zai;
