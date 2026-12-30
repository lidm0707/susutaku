//! Application layer: compound services (use cases). Each orchestrates domain
//! services through ports, never touching infrastructure directly.

pub mod approval;
pub mod artifact;
pub mod board;
pub mod card_run;
pub mod chat;
pub mod dot;
pub mod events;
pub mod experience;
pub mod lesson;
pub mod live_turns;
pub mod routine_run;
pub mod run_tape;
pub mod say_hi;
pub mod schedule_work;
pub mod score_loop;
pub mod task;
pub mod wallet_resume;
pub mod work_loop;

pub use board::BoardService;
pub use chat::ChatUseCase;
