//! Value object: a Markdown memory note an agent saves with the MEMORY tool.
//!
//! Two homes, chosen by [`MemScope`]:
//! - `Share` — `mem_share/<project>/<name>.md`, kept and read by every later
//!   run in the project;
//! - `Own` — `<work tree>/.mem/<name>.md`, scratch for this work only; it
//!   disappears when the temporary work tree is cleaned up.

/// Longest note name (before `.md`).
pub const MEM_NAME_MAX: usize = 64;
/// Longest note body accepted by the tool.
pub const MEM_TEXT_MAX: usize = 16 * 1024;
/// File extension every note gets.
pub const MEM_EXT: &str = "md";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemScope {
    /// Kept in the project's `mem_share` folder; outlives the work tree.
    Share,
    /// Kept in the run's own work tree; gone when the work tree is.
    Own,
}

impl MemScope {
    pub const ALL: [Self; 2] = [Self::Share, Self::Own];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Share => "share",
            Self::Own => "own",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(s))
    }

    /// Heading the prompt shows above this scope's notes.
    pub const fn prompt_heading(&self) -> &'static str {
        match self {
            Self::Share => "SHARED MEMORY (mem_share, kept for the whole project):\n",
            Self::Own => "OWN MEMORY (this work tree only, temporary):\n",
        }
    }
}

/// A validated note name: lowercase `[a-z0-9_-]`, 1..=[`MEM_NAME_MAX`]
/// chars. Safe as a file stem — it can never escape its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemName(String);

impl MemName {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let name = raw.trim().trim_end_matches(".md").to_ascii_lowercase();
        if name.is_empty() {
            return Err("memory name is empty".to_owned());
        }
        if name.len() > MEM_NAME_MAX {
            return Err(format!("memory name longer than {MEM_NAME_MAX} chars"));
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(format!(
                "memory name {raw:?} may only use letters, digits, '_' and '-'"
            ));
        }
        Ok(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `<name>.md`
    pub fn file_name(&self) -> String {
        format!("{}.{MEM_EXT}", self.0)
    }
}
