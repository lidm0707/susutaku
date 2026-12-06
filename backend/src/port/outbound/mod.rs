//! Outbound ports: interfaces the application core needs from the outside
//! world. Implemented by infrastructure adapters. Traits only — all data
//! types live in the domain layer.
mod agent_run;
mod approvals;
mod board;
mod inference;
mod mcp;
mod mem_notes;
mod model;
mod runner;
mod search;
mod task;
mod thread_envs;

pub use agent_run::AgentRun;
pub use approvals::Approvals;
pub use board::BoardOps;
pub use inference::Inference;
pub use mcp::{McpTools, install_mcp, mcp_tools};
pub use mem_notes::MemNoteStore;
pub use model::{ModelEndpoint, ModelEngines, ModelSwitch};
pub use runner::Runner;
pub use search::{Fetcher, Searcher};
pub use task::{
    AgentConfigRepo, CardRepo, CardTx, CommentRepo, CommentTx, MockAgentConfigRepo, MockCardRepo,
    MockCardTx, MockCommentRepo, MockCommentTx, MockProjectRepo, MockArtifactRepo, MockResourceRepo, MockSkillRepo,
    MockWorkspaceRepo, ArtifactRepo, ProjectRepo, ResourceRepo, SkillRepo, WorkspaceRepo,
};
pub use thread_envs::ThreadEnvs;
