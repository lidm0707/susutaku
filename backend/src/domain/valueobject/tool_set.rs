//! Tool permission set: which tools one chat agent may use.

/// Tools an agent can be granted. Order matters only for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Search,
    Fetch,
    Shell,
    Board,
    Card,
    Routine,
    Coding,
    Agent,
    Mcp,
    /// Save memory notes (own work tree or shared project folder).
    Memory,
}

impl ToolKind {
    pub const ALL: [Self; 10] = [
        Self::Search,
        Self::Fetch,
        Self::Shell,
        Self::Board,
        Self::Card,
        Self::Routine,
        Self::Coding,
        Self::Agent,
        Self::Mcp,
        Self::Memory,
    ];
}

pub const TOOL_KIND_NAMES: [(&str, ToolKind); 10] = [
    ("search", ToolKind::Search),
    ("fetch", ToolKind::Fetch),
    ("shell", ToolKind::Shell),
    ("board", ToolKind::Board),
    ("card", ToolKind::Card),
    ("routine", ToolKind::Routine),
    ("coding", ToolKind::Coding),
    ("agent", ToolKind::Agent),
    ("mcp", ToolKind::Mcp),
    ("memory", ToolKind::Memory),
];

/// Legacy allow-list entries from removed tools (pipeline, math, lsp, git);
/// parsed but grant nothing so old agent rows keep loading.
const LEGACY_TOOL_NAMES: [&str; 4] = ["pipeline", "math", "lsp", "git"];

/// Allow-list of tools for one agent. An empty allow-list means every tool
/// is permitted; a non-empty list permits only the listed kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToolSet {
    pub search: bool,
    pub fetch: bool,
    pub shell: bool,
    pub board: bool,
    pub card: bool,
    pub routine: bool,
    pub coding: bool,
    pub agent: bool,
    pub mcp: bool,
    pub memory: bool,
}

impl ToolSet {
    /// Everything allowed (no per-agent restriction).
    pub const fn all() -> Self {
        Self {
            search: true,
            fetch: true,
            shell: true,
            board: true,
            card: true,
            routine: true,
            coding: true,
            agent: true,
            mcp: true,
            memory: true,
        }
    }

    /// Build from tool names. Empty = all. Unknown names are an error so
    /// typos never silently widen or narrow permissions.
    pub fn from_names(names: &[String]) -> Result<Self, String> {
        if names.is_empty() {
            return Ok(Self::all());
        }
        let mut set = Self::default();
        for name in names {
            let name = name.trim();
            if LEGACY_TOOL_NAMES.contains(&name) {
                continue;
            }
            let (_, kind) = TOOL_KIND_NAMES
                .iter()
                .find(|(n, _)| *n == name)
                .ok_or_else(|| {
                    format!(
                        "unknown tool {name:?} (use search|fetch|shell|board|card|routine|coding|agent|mcp|memory)"
                    )
                })?;
            set.grant(*kind);
        }
        Ok(set)
    }

    pub const fn allows(&self, kind: ToolKind) -> bool {
        match kind {
            ToolKind::Search => self.search,
            ToolKind::Fetch => self.fetch,
            ToolKind::Shell => self.shell,
            ToolKind::Board => self.board,
            ToolKind::Card => self.card,
            ToolKind::Routine => self.routine,
            ToolKind::Coding => self.coding,
            ToolKind::Agent => self.agent,
            ToolKind::Mcp => self.mcp,
            ToolKind::Memory => self.memory,
        }
    }

    /// Any task-family permission (board, card, routine).
    pub const fn any_board(&self) -> bool {
        self.board || self.card || self.routine
    }

    pub fn grant(&mut self, kind: ToolKind) {
        match kind {
            ToolKind::Search => self.search = true,
            ToolKind::Fetch => self.fetch = true,
            ToolKind::Shell => self.shell = true,
            ToolKind::Board => self.board = true,
            ToolKind::Card => self.card = true,
            ToolKind::Routine => self.routine = true,
            ToolKind::Coding => self.coding = true,
            ToolKind::Agent => self.agent = true,
            ToolKind::Mcp => self.mcp = true,
            ToolKind::Memory => self.memory = true,
        }
    }
}
