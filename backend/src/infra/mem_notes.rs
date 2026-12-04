//! Markdown memory notes on disk (MEMORY tool).
//!
//! - **share** → `mem_share/<project id>/<name>.md` (or `mem_share/global/`
//!   when the run has no project). Kept across runs; every later chat turn
//!   and card run in that project reads it.
//! - **own** → `<work tree>/.mem/<name>.md`. The work tree is temporary, so
//!   these notes go when it does (thread idle sweep, card run teardown).
//!
//! The work tree is also mounted into the agent's sandbox, so the agent can
//! plant symlinks there. Own notes therefore refuse any symlinked `.mem`
//! folder or note file, both on write and on read — a note must never be a
//! way to write or read a host path outside the work tree.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::valueobject::{MemName, MemScope};
use crate::port::outbound::MemNoteStore;

/// Folder (relative to the backend's working dir) holding shared notes.
pub const MEM_SHARE_ROOT: &str = "mem_share";
/// Folder inside a work tree holding that work tree's own notes.
pub const OWN_MEM_DIR: &str = ".mem";
/// Shared-notes folder for runs without a project.
pub const GLOBAL_DIR: &str = "global";
/// Cap on the memory text one prompt carries (per scope).
pub const MEM_PROMPT_MAX_CHARS: usize = 6 * 1024;
/// Marker appended when a scope's notes were cut to fit the prompt.
pub const MEM_TRUNCATED: &str = "\n[… more notes not shown]\n";
const TMP_SUFFIX: &str = ".tmp";

pub const ERR_NO_WORK_TREE: &str =
    "own memory needs a work tree, and this run has none — use share, or run with a sandbox";
pub const ERR_SYMLINK: &str = "refused: memory path is a symlink";

pub struct MemNotes {
    share_root: PathBuf,
}

impl Default for MemNotes {
    fn default() -> Self {
        Self::new()
    }
}

impl MemNotes {
    pub fn new() -> Self {
        Self::at(MEM_SHARE_ROOT)
    }

    /// A store whose shared notes live under `share_root` (tests).
    pub fn at(share_root: impl Into<PathBuf>) -> Self {
        Self {
            share_root: share_root.into(),
        }
    }

    /// `mem_share/<project>` or `mem_share/global`.
    pub fn share_dir(&self, project: Option<i64>) -> PathBuf {
        match project {
            Some(id) => self.share_root.join(id.to_string()),
            None => self.share_root.join(GLOBAL_DIR),
        }
    }

    /// `<work tree>/.mem`
    pub fn own_dir(work_tree: &Path) -> PathBuf {
        work_tree.join(OWN_MEM_DIR)
    }

    /// Folder a scope writes to, or why it cannot.
    pub fn dir_for(
        &self,
        scope: MemScope,
        project: Option<i64>,
        work_tree: Option<&Path>,
    ) -> Result<PathBuf, String> {
        match scope {
            MemScope::Share => Ok(self.share_dir(project)),
            MemScope::Own => work_tree
                .map(Self::own_dir)
                .ok_or_else(|| ERR_NO_WORK_TREE.to_owned()),
        }
    }
}

impl MemNoteStore for MemNotes {
    /// Save (create or replace) one note; returns its path.
    fn save(
        &self,
        scope: MemScope,
        project: Option<i64>,
        work_tree: Option<&Path>,
        name: &MemName,
        text: &str,
    ) -> Result<PathBuf, String> {
        let dir = self.dir_for(scope, project, work_tree)?;
        refuse_symlink(&dir)?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let target = dir.join(name.file_name());
        refuse_symlink(&target)?;
        // write-then-rename: a reader never sees half a note
        let tmp = dir.join(format!("{}{TMP_SUFFIX}", name.file_name()));
        refuse_symlink(&tmp)?;
        let mut file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.write_all(b"\n"))
            .map_err(|e| e.to_string())?;
        fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// The notes a prompt should start with: shared first, then own, each
    /// under its heading and capped at [`MEM_PROMPT_MAX_CHARS`]. Empty when
    /// there are none.
    fn prompt_context(&self, project: Option<i64>, work_tree: Option<&Path>) -> String {
        let mut out = String::new();
        for scope in MemScope::ALL {
            let Ok(dir) = self.dir_for(scope, project, work_tree) else {
                continue;
            };
            let body = read_notes(&dir);
            if body.is_empty() {
                continue;
            }
            out.push_str(scope.prompt_heading());
            out.push_str(&body);
        }
        out
    }
}

/// `Err` when `path` exists and is a symlink.
fn refuse_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(ERR_SYMLINK.to_owned()),
        _ => Ok(()),
    }
}

/// Every `<name>.md` in `dir` (sorted, regular files only) as
/// `## <name>\n<text>`, capped. Missing / symlinked folder → empty.
fn read_notes(dir: &Path) -> String {
    if refuse_symlink(dir).is_err() {
        return String::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return String::new();
    };
    let mut notes: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let path = e.path();
            let stem = path.file_stem()?.to_str()?.to_owned();
            let is_note = path.extension().is_some_and(|x| x == "md")
                && MemName::parse(&stem).is_ok_and(|n| n.as_str() == stem);
            is_note.then_some((stem, path))
        })
        .collect();
    notes.sort();
    let mut out = String::new();
    for (name, path) in notes {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let block = format!("## {name}\n{}\n", text.trim_end());
        if out.len() + block.len() > MEM_PROMPT_MAX_CHARS {
            out.push_str(MEM_TRUNCATED);
            break;
        }
        out.push_str(&block);
    }
    out
}
