//! Where the tapes of card runs are kept (see `app::run_tape`): one folder
//! per card, one JSON file per run, the newest [`TAPES_PER_CARD`] only.
//! A tape holds what the commands of a run printed, like `context.md`.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

pub const TAPES_ROOT: &str = "work/tapes";
pub const TAPES_PER_CARD: usize = 5;
const TAPE_EXT: &str = "json";

fn card_dir(root: &Path, card_id: i64) -> PathBuf {
    root.join(card_id.to_string())
}

/// The card's tape files, oldest first (their names are the save times).
fn tapes(root: &Path, card_id: i64) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(card_dir(root, card_id)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut stamped: Vec<(u128, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == TAPE_EXT))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.parse().ok()?, p)))
        .collect();
    stamped.sort();
    Ok(stamped.into_iter().map(|(_, path)| path).collect())
}

/// Keep a run's tape; `stamp` (when it was saved) orders the card's tapes.
/// Older ones beyond [`TAPES_PER_CARD`] are removed.
pub fn save(root: &Path, card_id: i64, stamp: u128, json: &str) -> io::Result<PathBuf> {
    let dir = card_dir(root, card_id);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{stamp}.{TAPE_EXT}"));
    fs::write(&path, json)?;
    let all = tapes(root, card_id)?;
    for old in &all[..all.len().saturating_sub(TAPES_PER_CARD)] {
        fs::remove_file(old)?;
    }
    Ok(path)
}

/// The tape of the card's newest recorded run.
pub fn latest(root: &Path, card_id: i64) -> io::Result<Option<String>> {
    match tapes(root, card_id)?.last() {
        Some(path) => fs::read_to_string(path).map(Some),
        None => Ok(None),
    }
}

/// Drop every tape of a card (it was deleted).
pub fn forget(root: &Path, card_id: i64) -> io::Result<()> {
    match fs::remove_dir_all(card_dir(root, card_id)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
