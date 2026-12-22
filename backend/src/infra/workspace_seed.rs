//! Seed a card run's workspace with the files a chat already wrote.
//!
//! A card run starts in a fresh, empty sandbox. When the card came from a
//! chat thread (`card_threads`), the code that chat wrote lives in the
//! thread's own work tree (chat SHELL / CODING) or in the agent's slot for
//! that chat (AGENT_RUN) — never in the card's. Without a copy the agent
//! could not see the code it was asked to push.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Most files copied into one card workspace.
pub const SEED_MAX_FILES: usize = 5_000;
/// Most bytes copied into one card workspace (200 MiB).
pub const SEED_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Build output and secrets that are never copied: rebuildable, huge, or
/// the chat's own memory / wallet requests.
pub const SEED_SKIP_DIRS: &[&str] = &["target", "node_modules", ".mem", ".wallet"];

/// What one seed copied.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SeedReport {
    pub files: usize,
    pub bytes: u64,
    /// A cap was hit: some files were left behind.
    pub capped: bool,
}

impl SeedReport {
    fn add(&mut self, other: SeedReport) {
        self.files += other.files;
        self.bytes += other.bytes;
        self.capped |= other.capped;
    }
}

/// The workspaces a chat thread wrote files in, for a card run by `agent`:
/// the thread's own env, then the agent's AGENT_RUN slot for that chat.
pub fn chat_workspaces(thread_id: i64, agent: &str) -> Vec<PathBuf> {
    let thread = thread_id.to_string();
    [
        crate::infra::thread_env::thread_work_tree(&thread),
        manager_rs::manager::slot_work_tree(&manager_rs::manager::chat_slot_key(agent, &thread)),
    ]
    .iter()
    .map(|tree| core_agent::podman::workspace_in(tree))
    .filter(|ws| ws.is_dir())
    .collect()
}

/// Copy every source into `dst`, earlier sources first; a file already in
/// `dst` is kept. Symlinks and [`SEED_SKIP_DIRS`] are skipped.
pub fn seed(sources: &[PathBuf], dst: &Path) -> io::Result<SeedReport> {
    let mut report = SeedReport::default();
    for src in sources {
        let budget = Budget {
            files: SEED_MAX_FILES.saturating_sub(report.files),
            bytes: SEED_MAX_BYTES.saturating_sub(report.bytes),
        };
        report.add(copy_tree(src, dst, budget)?);
    }
    Ok(report)
}

#[derive(Clone, Copy)]
struct Budget {
    files: usize,
    bytes: u64,
}

fn copy_tree(src: &Path, dst: &Path, budget: Budget) -> io::Result<SeedReport> {
    let mut report = SeedReport::default();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(entries) = fs::read_dir(src.join(&rel)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let rel_path = rel.join(&name);
            match Entry::of(kind, &name.to_string_lossy()) {
                Entry::Skip => {}
                Entry::Dir => {
                    fs::create_dir_all(dst.join(&rel_path))?;
                    stack.push(rel_path);
                }
                Entry::File => {
                    let target = dst.join(&rel_path);
                    if target.exists() {
                        continue;
                    }
                    let size = entry.metadata().map(|m| m.len()).unwrap_or_default();
                    if report.files >= budget.files || report.bytes + size > budget.bytes {
                        report.capped = true;
                        continue;
                    }
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(entry.path(), &target)?;
                    report.files += 1;
                    report.bytes += size;
                }
            }
        }
    }
    Ok(report)
}

/// How one directory entry is treated.
enum Entry {
    Dir,
    File,
    /// Symlinks (could point anywhere on the host), sockets, skipped dirs.
    Skip,
}

impl Entry {
    fn of(kind: fs::FileType, name: &str) -> Self {
        match (kind.is_dir(), kind.is_file()) {
            (true, _) if SEED_SKIP_DIRS.contains(&name) => Self::Skip,
            (true, _) => Self::Dir,
            (_, true) => Self::File,
            _ => Self::Skip,
        }
    }
}
