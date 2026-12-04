//! Port: Markdown memory notes (MEMORY tool) — shared per project, or own
//! per work tree.

use std::path::{Path, PathBuf};

use crate::domain::valueobject::{MemName, MemScope};

pub trait MemNoteStore: Send + Sync + 'static {
    /// Save (create or replace) one note. `work_tree` is required for
    /// [`MemScope::Own`]; `project` picks the shared folder.
    fn save(
        &self,
        scope: MemScope,
        project: Option<i64>,
        work_tree: Option<&Path>,
        name: &MemName,
        text: &str,
    ) -> Result<PathBuf, String>;

    /// Shared then own notes as prompt text; empty when there are none.
    fn prompt_context(&self, project: Option<i64>, work_tree: Option<&Path>) -> String;
}

