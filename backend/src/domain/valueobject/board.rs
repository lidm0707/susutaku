//! Board operation value objects exchanged over the BoardOps port.

/// One board operation requested by the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardOp {
    /// Create a card in the default todo column; returns the new card id.
    CreateCard {
        project_id: i64,
        title: String,
        description: Option<String>,
    },
    /// Pin an agent to a card: the card runs this agent.
    AssignAgent { card_id: i64, agent: String },
    /// Set (or clear with None) the card's sandbox image.
    SetImage { card_id: i64, image: Option<String> },
    /// Create a routine: recurring automation, separate from cards (no card
    /// link). 5-field UTC cron; agent `default`/empty = the saved default
    /// agent. Owner only.
    CreateRoutine {
        name: String,
        cron: String,
        agent: String,
        instruction: String,
    },
    /// Change a routine's cron by its routine id. Owner only.
    SetRoutineCron { routine_id: i64, cron: String },
    /// Change the agent of a routine by its routine id. Owner only.
    SetRoutineAgent { routine_id: i64, agent: String },
    /// Delete a routine by its routine id. Owner only.
    DeleteRoutine { routine_id: i64 },
    /// One routine in full: instruction, settings, latest runs. Read-only.
    ShowRoutine { routine_id: i64 },
    /// Run a routine once, right now (manual trigger). Owner only.
    RunRoutine { routine_id: i64 },
    /// Replace a routine's instruction by its routine id. Owner only.
    SetRoutineInstruction { routine_id: i64, instruction: String },
    /// Run the card's assigned agent once, right now.
    RunCard { card_id: i64 },
    /// Projects/cards summary with ids.
    Summary,
    /// Cards whose title or description contains the query (case-insensitive).
    FindCards { query: String },
}

/// A board operation plus the caller's bearer token (authorization input).
#[derive(Debug, Clone)]
pub struct BoardRequest {
    pub token: Option<String>,
    pub op: BoardOp,
    /// The chat thread asking: a card it creates or runs is linked to it, so
    /// the card's sandbox starts with the files that chat wrote.
    pub thread_id: Option<i64>,
}

/// Result of a board operation, formatted for the tool-result context.
pub type BoardResult = Result<String, String>;
