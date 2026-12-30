//! Task board: columns, cards, id-based moves. Pure data + ops, no I/O.
//! Persistence (SQL) lives in the backend's postgres adapter.

pub mod agent_cfg;
pub mod agent_env;
pub mod agent_session;
pub mod agent_token;
pub mod approval;
pub mod artifact;
pub mod attachment;
pub mod board;
pub mod card;
pub mod chat;
pub mod experience;
pub mod github;
pub mod lesson;
pub mod notification;
pub mod permission;
pub mod repo_url;
pub mod resource;
pub mod routine;
pub mod score_loop;
pub mod skill;
pub mod store;
pub mod user;
pub mod wallet;
pub mod workspace;

pub use agent_cfg::{AgentConfigRow, AgentConfigUpdate, CtxPolicy, ThinkLevel};
pub use agent_env::{
    AgentEnv, AgentEnvError, AgentEnvInput, AgentEnvVar, ENV_EMPTY_JSON, ENV_MAX_VARS,
    ENV_SECRET_MASK, validate_env_name,
};
pub use agent_session::{
    AgentSessionFilter, AgentSessionNew, AgentSessionRow, SessionCounts, SessionStatus,
    last_cmd_summary,
};
pub use agent_token::{
    ActiveAgentRun, AgentRunTokenRow, IssuedAgentToken, NewAgentRunToken, TOKEN_BYTES,
    TOKEN_PREFIX, TOKEN_TTL_SECS,
};
pub use approval::{
    APPROVAL_LIST_DEFAULT, APPROVAL_LIST_MAX, APPROVAL_TTL_HOURS, ApprovalCall, ApprovalNew,
    ApprovalRow, ApprovalSource, ApprovalStatus,
};
pub use artifact::{
    ARTIFACT_DELETE_MAX, ARTIFACT_LIST_DEFAULT, ARTIFACT_LIST_MAX, ARTIFACT_MAX_BYTES,
    ARTIFACT_MAX_PER_RUN, ARTIFACT_VIDEO_MAX_BYTES, ArtifactDisplay, ArtifactFilter, ArtifactMedia,
    ArtifactNew, ArtifactRow, ArtifactSource,
};
pub use attachment::AttachmentLinkRow;
pub use board::{Board, BoardError, Column};
pub use card::{
    Card, CardId, PRIORITY_CRITICAL, PRIORITY_HIGH, PRIORITY_LOW, PRIORITY_NORMAL, Priority,
    RUN_STATUS_ERROR, RUN_STATUS_FINISHED, RUN_STATUS_IDLE, RUN_STATUS_QUEUED, RUN_STATUS_RUNNING,
    RUNNER_HUMAN, RUNNER_PINNED, RunStatus, Runner, STATUS_CONFLICT, STATUS_DONE, STATUS_FAILED,
    STATUS_IN_PROGRESS, STATUS_REVIEW, STATUS_TODO, TRIGGER_AUTOPILOT, TRIGGER_CRON, TRIGGER_DOT, TRIGGER_LOOP,
    TRIGGER_MANUAL, TaskStatus,
    transition_allowed,
};
pub use chat::{
    ChatMessageRow, ChatThreadRow, HISTORY_CUT_MARK, HISTORY_HEADER, HISTORY_MAX_CHARS,
    HISTORY_MSG_MAX_CHARS, ROLE_ASSISTANT, ROLE_USER, history_block,
};
pub use experience::{
    AUTOPILOT_FAILS_MAX, AUTOPILOT_PAUSE_MINS, AgentStatRow, ApprovalCountRow,
    EXPERIENCE_DAYS_DEFAULT, EXPERIENCE_DAYS_MAX, MODEL_SUGGEST_CHANCE,
    MODEL_SUGGEST_MIN_EVIDENCE, NEXT_LIST_DEFAULT, NEXT_LIST_MAX, OUTCOMES_MAX, RULE_SUGGEST_DAYS,
    RULE_SUGGEST_MIN, RUN_END_UNKNOWN, RuleUseRow, RunEnd, RunFacts, RunOutcomeRow, RunTailRow,
    autopilot_resumes,
};
pub use github::{
    DEVICE_GRANT_TYPE, DevicePoll, GITHUB_SCOPES, GitEnv, GithubIdentity, SLOW_DOWN_STEP_SECS,
};
pub use lesson::{
    LESSON_LIST_DEFAULT, LESSON_LIST_MAX, LESSON_MAX_CHARS, LESSON_NONE, LESSON_PROMPT,
    LESSONS_IN_PROMPT, LESSONS_PENDING_MAX, LessonRow, LessonStatus, clean_lesson, lessons_block,
};
pub use notification::{
    NOTIFICATION_LIST_DEFAULT, NOTIFICATION_LIST_MAX, NOTIFICATION_SUMMARY_MAX_CHARS,
    NotificationKind, NotificationNew, NotificationRow, NotificationStatus,
};
pub use permission::{
    Decision, PermTool, PermissionMode, Permissions, PermissionsDoc, Request as PermRequest, Rule,
    Verdict,
};
pub use repo_url::RepoUrl;
pub use resource::{ResourceRow, UpsertResource};
pub use routine::{
    DISCORD_CONTENT_MAX_CHARS, DISCORD_MENTION_MAX_CHARS, DiscordMention, ROUTINE_SCRIPT_MAX_BYTES,
    ROUTINE_SUMMARY_CHARS, ROUTINE_TRIGGER_CRON, ROUTINE_TRIGGER_MANUAL, ROUTINE_TRIGGER_REPLY,
    ROUTINE_TRIGGER_RESUME, RoutineDraft, RoutineId, RoutineKind, RoutineRow, RoutineRunRow,
    SCRIPT_HEREDOC_END, SCRIPT_RUST_BIN, SCRIPT_RUST_EDITION, ScriptLang, extract_html,
    parse_discord_mentions, routine_finish_message, routine_summary, text_without_html,
    validate_routine_script,
};
pub use score_loop::{
    CardLoop, LOOP_SCORES_SHOWN, LoopScoreRow, LoopStep, LoopType, LoopTypeDraft, Score,
    clean_refs, read_score,
};
pub use skill::{NewSkill, SkillRow};
pub use store::{
    ACTIVITY_LIST_DEFAULT, ACTIVITY_LIST_MAX, ACTIVITY_MESSAGE_MAX_CHARS, ActivityRow, AddCard,
    AgentState, CardRow, CommentRow, MoveCard, RunEventRow, RunRecordNew, RunRecordRow, StoreError,
    UpdateCard, validate_card_json,
};
pub use user::{
    DEFAULT_ADMIN_PASSWORD, DEFAULT_ADMIN_USER, MIN_PASSWORD_LEN, NewUser, Role, UserRow,
    hash_password, verify_password,
};
pub use workspace::{DEFAULT_PROJECT_NAME, DEFAULT_WORKSPACE_NAME, ProjectRow, WorkspaceRow};

pub const COLUMN_TODO: &str = "todo";
pub const COLUMN_DOING: &str = "doing";
pub const COLUMN_DONE: &str = "done";
pub const COLUMN_FAILED: &str = "failed";

pub const DEFAULT_COLUMNS: [(&str, &str); 4] = [
    (COLUMN_TODO, "To Do"),
    (COLUMN_DOING, "Doing"),
    (COLUMN_DONE, "Done"),
    (COLUMN_FAILED, "Failed"),
];
