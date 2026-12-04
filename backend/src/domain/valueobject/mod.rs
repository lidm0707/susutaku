//! Value objects: immutable domain data with no identity.

pub mod approval;
pub mod board;
pub mod chat;
pub mod cron;
pub mod gen_reply;
pub mod gen_stats;
pub mod mcp_tool;
pub mod memory_hit;
pub mod memory_note;
pub mod model_ref;
pub mod search_mode;
pub mod search_result;
pub mod tool_set;
pub mod tool_use;

pub use approval::{ApprovalAnswer, PendingCall};
pub use board::{BoardOp, BoardRequest, BoardResult};
pub use chat::{CancelFlag, ChatCmd, ChatOutcome, INTERRUPTED_NOTE};
pub use gen_reply::{GenReply, ReplyRx};
pub use gen_stats::GenStats;
pub use mcp_tool::McpToolEntry;
pub use memory_hit::MemoryHit;
pub use memory_note::{MEM_NAME_MAX, MEM_TEXT_MAX, MemName, MemScope};
pub use model_ref::{ModelRef, ProviderKind};
pub use search_mode::SearchMode;
pub use search_result::SearchResult;
pub use tool_set::{TOOL_KIND_NAMES, ToolKind, ToolSet};
pub use tool_use::{Artifact, ArtifactKind, TOOL_SUMMARY_MAX, ToolEvent, ToolUse};
