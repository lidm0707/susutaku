//! Keep images and HTML pages an agent made, before its work tree is gone.
//! Shared by chat turns (tool artifacts) and card runs (work tree scan).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use task_rs::{ARTIFACT_MAX_BYTES, ARTIFACT_MAX_PER_RUN, ArtifactMedia, ArtifactNew, ArtifactSource};

/// Directories never scanned for artifacts (deps, VCS, private notes).
const SKIP_DIRS: [&str; 6] = [".git", "node_modules", "target", ".mem", ".venv", "__pycache__"];
/// How deep the card-run scan descends below the work tree root.
const SCAN_MAX_DEPTH: usize = 6;

/// Where a stored artifact belongs.
#[derive(Debug, Clone, Default)]
pub struct ArtifactOrigin {
    pub agent: String,
    pub thread_id: Option<String>,
    pub card_id: Option<i64>,
    pub project_id: Option<i64>,
}

/// Read `rel` under `root` as an artifact. `None` when it is not an
/// image/HTML file, is too big, is a symlink, or escapes the root.
pub fn read_artifact(
    root: &Path,
    rel: &str,
    source: ArtifactSource,
    origin: &ArtifactOrigin,
) -> Option<ArtifactNew> {
    let media = ArtifactMedia::from_path(rel)?;
    let full = root.join(rel);
    let meta = std::fs::symlink_metadata(&full).ok()?;
    if !meta.is_file() || meta.len() > ARTIFACT_MAX_BYTES {
        return None;
    }
    let canon_root = root.canonicalize().ok()?;
    if !full.canonicalize().ok()?.starts_with(&canon_root) {
        return None;
    }
    let data = std::fs::read(&full).ok()?;
    let name = full.file_name()?.to_str()?.to_owned();
    Some(ArtifactNew {
        media,
        name,
        path: rel.to_owned(),
        data,
        source,
        agent: origin.agent.clone(),
        thread_id: origin.thread_id.clone(),
        card_id: origin.card_id,
        project_id: origin.project_id,
    })
}

/// Image/HTML files under `root` modified at or after `since`, as paths
/// relative to `root`, oldest first, capped at `ARTIFACT_MAX_PER_RUN`.
pub fn scan_tree(root: &Path, since: SystemTime) -> Vec<String> {
    let mut found: Vec<(SystemTime, String)> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if ft.is_dir() {
                if depth < SCAN_MAX_DEPTH && !SKIP_DIRS.contains(&name.as_ref()) {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !ft.is_file() || ArtifactMedia::from_path(&name).is_none() {
                continue;
            }
            let Some(modified) = entry.metadata().ok().and_then(|m| m.modified().ok()) else {
                continue;
            };
            if modified < since {
                continue;
            }
            if let Ok(rel) = path.strip_prefix(root) {
                found.push((modified, rel.to_string_lossy().into_owned()));
            }
        }
    }
    found.sort();
    found
        .into_iter()
        .map(|(_, p)| p)
        .take(ARTIFACT_MAX_PER_RUN)
        .collect()
}
