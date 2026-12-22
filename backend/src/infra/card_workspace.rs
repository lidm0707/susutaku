//! A card's files between its runs.
//!
//! Every run works in a new sandbox folder that is deleted with it. A run
//! that stops for an approval, fails or gets a follow-up message goes on in
//! a later run, so the workspace is moved aside when a run ends and moved
//! back when the card runs again — commits that were not pushed included.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Kept workspaces, one folder per card; on the same volume as the agents'
/// work trees, so keeping one is a rename.
pub const CARDS_ROOT: &str = "work/cards";
/// A card nobody ran for this long loses its files (they can be large).
pub const KEEP_DAYS: u64 = 14;
const DAY_SECS: u64 = 24 * 60 * 60;
/// Signing requests belong to one run and are never answered later.
const RUN_ONLY: &str = ".wallet";

fn kept_dir(root: &Path, card_id: i64) -> PathBuf {
    root.join(card_id.to_string())
}

/// Move the workspace of a finished run aside, replacing what was kept
/// before; an empty workspace keeps nothing. `workspace` stays, empty.
pub fn keep(root: &Path, card_id: i64, workspace: &Path) -> io::Result<()> {
    remove(&workspace.join(RUN_ONLY))?;
    let kept = kept_dir(root, card_id);
    remove(&kept)?;
    if fs::read_dir(workspace)?.next().is_none() {
        return Ok(());
    }
    fs::create_dir_all(root)?;
    fs::rename(workspace, &kept)?;
    fs::create_dir(workspace)?;
    // the age counts from now, not from the last file made at the top level
    fs::File::open(&kept)?.set_modified(SystemTime::now())
}

/// Whether files of this card are kept.
pub fn has(root: &Path, card_id: i64) -> bool {
    kept_dir(root, card_id).is_dir()
}

/// Move the card's kept files into the workspace of its new run. True when
/// there were any. All or nothing: on an error every file is kept as before.
pub fn restore(root: &Path, card_id: i64, workspace: &Path) -> io::Result<bool> {
    let kept = kept_dir(root, card_id);
    let entries = match fs::read_dir(&kept) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let names = entries
        .map(|e| e.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    for (done, name) in names.iter().enumerate() {
        if let Err(e) = fs::rename(kept.join(name), workspace.join(name)) {
            for back in &names[..done] {
                fs::rename(workspace.join(back), kept.join(back))?;
            }
            return Err(e);
        }
    }
    fs::remove_dir(&kept)?;
    Ok(!names.is_empty())
}

/// Drop the files of a deleted card.
pub fn forget(root: &Path, card_id: i64) -> io::Result<()> {
    remove(&kept_dir(root, card_id))
}

/// Drop the files of cards that did not run for `max_age`.
pub fn sweep(root: &Path, max_age: Duration) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > max_age));
        if old && let Err(e) = remove(&entry.path()) {
            tracing::warn!(path = %entry.path().display(), error = %e, "old card files not removed");
        }
    }
}

/// How long a card's files are kept.
pub const fn keep_for() -> Duration {
    Duration::from_secs(KEEP_DAYS * DAY_SECS)
}

/// Remove a folder, file or link (never what a link points to), if present.
fn remove(path: &Path) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
