//! Workspace file manager: the directory the backend runs in — the same tree
//! the OS file manager and the IDE show. Every operation takes the root and a
//! root-relative path, and only ever touches files inside the root.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// Env var that moves the managed root somewhere else than the working dir.
pub const ENV_FILES_ROOT: &str = "SUSUTAKU_FILES_ROOT";
const DEFAULT_ROOT: &str = ".";
/// Longest accepted file or folder name.
const NAME_MAX_LEN: usize = 255;
/// Largest file that is read back or uploaded.
pub const FILE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Files holding secrets: never listed, never reachable through a path.
const SECRET_FILES: [&str; 1] = ["setting.json"];
/// Extension of files shown as text in a preview.
const TEXT_EXTS: [&str; 17] = [
    "txt", "md", "json", "toml", "yaml", "yml", "rs", "ts", "tsx", "js", "jsx", "py", "sh", "html",
    "css", "csv", "xml",
];

/// Why a file operation was refused.
#[derive(Debug)]
pub enum FileError {
    NotFound,
    /// Bad path (escapes, hidden, secret, symlink) or not a file/folder.
    Invalid(&'static str),
    TooLarge,
    Io(String),
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "not found"),
            Self::Invalid(why) => write!(f, "{why}"),
            Self::TooLarge => write!(f, "file is too large"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// One row of a folder listing.
#[derive(Serialize, utoipa::ToSchema)]
pub struct FileEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// RFC 3339, `None` when the OS gives no modified time.
    pub modified: Option<String>,
}

/// The managed root: `SUSUTAKU_FILES_ROOT`, else the working dir.
pub fn root() -> PathBuf {
    std::env::var_os(ENV_FILES_ROOT).map_or_else(|| PathBuf::from(DEFAULT_ROOT), PathBuf::from)
}

/// The root as shown in the UI: its absolute path.
pub fn root_display() -> String {
    std::fs::canonicalize(root())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| root().to_string_lossy().into_owned())
}

/// True when a file of this name opens as text in the UI.
pub fn is_text(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| TEXT_EXTS.iter().any(|t| t.eq_ignore_ascii_case(ext)))
}

/// Turn an OS error into `NotFound` when that is all it says, and into a
/// refused request when the caller's path is at fault (a file where a folder
/// is needed, a name that is already taken).
fn io(e: std::io::Error) -> FileError {
    const TAKEN: &str = "that name is already taken";
    match e.kind() {
        std::io::ErrorKind::NotFound => FileError::NotFound,
        std::io::ErrorKind::NotADirectory => FileError::Invalid("not a folder"),
        std::io::ErrorKind::AlreadyExists => FileError::Invalid(TAKEN),
        _ => FileError::Io(e.to_string()),
    }
}

/// `rel` under `root`, guaranteed inside it. Empty or `.` is the root itself.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, FileError> {
    if rel.is_empty() || rel == "." {
        return Ok(root.to_path_buf());
    }
    let mut path = root.to_path_buf();
    for seg in rel.split('/') {
        let bad = seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.starts_with('.')
            || seg.contains(['\\', '\0'])
            || seg.len() > NAME_MAX_LEN
            || SECRET_FILES.contains(&seg);
        if bad {
            return Err(FileError::Invalid("invalid path"));
        }
        path.push(seg);
    }
    // The parent is checked on disk (canonicalize follows symlinks), so a
    // symlinked folder cannot lead out of the root.
    let canon_root = root.canonicalize().map_err(io)?;
    let parent = path.parent().unwrap_or(root).canonicalize().map_err(io)?;
    if !parent.starts_with(&canon_root) {
        return Err(FileError::Invalid("invalid path"));
    }
    let name = path.file_name().ok_or(FileError::Invalid("invalid path"))?;
    let full = parent.join(name);
    match std::fs::symlink_metadata(&full) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(FileError::Invalid("symlinks are not managed"))
        }
        Ok(_) => Ok(full),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(full),
        Err(e) => Err(io(e)),
    }
}

fn is_dir(root: &Path, rel: &str) -> bool {
    rel.is_empty() || rel == "." || resolve(root, rel).is_ok_and(|p| p.is_dir())
}

fn modified(meta: &std::fs::Metadata) -> Option<String> {
    meta.modified().ok().map(|t| {
        chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    })
}

/// Entries of the folder `rel`, folders first, then case-insensitive by name.
pub fn list(root: &Path, rel: &str) -> Result<Vec<FileEntry>, FileError> {
    let dir = resolve(root, rel)?;
    let meta = std::fs::metadata(&dir).map_err(io)?;
    if !meta.is_dir() {
        return Err(FileError::Invalid("not a folder"));
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(io)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Hidden and secret names are filtered here: `resolve` would refuse them.
        if name.starts_with('.') || SECRET_FILES.contains(&name.as_str()) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        let (dir, size) = if ft.is_dir() {
            (true, 0)
        } else if ft.is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            (false, size)
        } else {
            continue;
        };
        let modified = entry.metadata().ok().and_then(|m| modified(&m));
        out.push(FileEntry {
            name,
            dir,
            size,
            modified,
        });
    }
    out.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

/// Bytes of the file `rel` and its name.
pub fn read(root: &Path, rel: &str) -> Result<(String, Vec<u8>), FileError> {
    let path = resolve(root, rel)?;
    let meta = std::fs::metadata(&path).map_err(io)?;
    if !meta.is_file() {
        return Err(FileError::Invalid("not a file"));
    }
    if meta.len() > FILE_MAX_BYTES as u64 {
        return Err(FileError::TooLarge);
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let data = std::fs::read(&path).map_err(io)?;
    Ok((name, data))
}

/// New folder `rel`; its parent must exist.
pub fn create_dir(root: &Path, rel: &str) -> Result<(), FileError> {
    std::fs::create_dir(resolve(root, rel)?).map_err(io)
}

/// Write `data` to the file `rel` (an existing file is replaced).
pub fn write(root: &Path, rel: &str, data: &[u8]) -> Result<(), FileError> {
    if data.len() > FILE_MAX_BYTES {
        return Err(FileError::TooLarge);
    }
    std::fs::write(resolve(root, rel)?, data).map_err(io)
}

/// Rename or move `from` to `to` (both root-relative).
pub fn rename(root: &Path, from: &str, to: &str) -> Result<(), FileError> {
    if from.is_empty() || from == "." {
        return Err(FileError::Invalid("cannot rename the root folder"));
    }
    let target = resolve(root, to)?;
    if target.exists() {
        return Err(FileError::Invalid("that name is already taken"));
    }
    std::fs::rename(resolve(root, from)?, target).map_err(io)
}

/// Delete the file or folder `rel` with everything in it. The root stays.
pub fn remove(root: &Path, rel: &str) -> Result<(), FileError> {
    if rel.is_empty() || rel == "." {
        return Err(FileError::Invalid("cannot delete the root folder"));
    }
    let path = resolve(root, rel)?;
    if is_dir(root, rel) {
        std::fs::remove_dir_all(&path).map_err(io)
    } else {
        std::fs::remove_file(&path).map_err(io)
    }
}
