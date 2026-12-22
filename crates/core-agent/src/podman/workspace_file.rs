//! Host-side writes into a sandbox workspace. The sandbox can plant symlinks
//! there, and the host would follow them out of the workspace — so no path
//! component may be one.

use std::fs;
use std::io::{Error, ErrorKind};
use std::path::{Component, Path};

const TMP_SUFFIX: &str = ".susutaku-tmp";

/// Create or replace `rel` under `root`, making missing folders. Only plain
/// relative paths; a symlinked folder is refused, a symlinked file is
/// replaced by a real one (written beside it, then renamed over it).
pub fn write_inside(root: &Path, rel: &str, content: &str) -> Result<(), Error> {
    let refuse = |why: &str| Error::new(ErrorKind::InvalidInput, format!("{why}: {rel}"));
    let mut parts = Vec::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => parts.push(part),
            _ => return Err(refuse("path leaves the work tree")),
        }
    }
    let name = parts.pop().ok_or_else(|| refuse("empty path"))?;
    let mut dir = root.to_path_buf();
    for part in parts {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(refuse("a folder in the path is a link or a file")),
            Err(e) if e.kind() == ErrorKind::NotFound => fs::create_dir(&dir)?,
            Err(e) => return Err(e),
        }
    }
    let target = dir.join(name);
    let mode = match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() => return Err(refuse("path is a folder")),
        Ok(meta) if meta.is_file() => Some(meta.permissions()),
        _ => None,
    };
    let mut tmp_name = name.to_owned();
    tmp_name.push(TMP_SUFFIX);
    let tmp = dir.join(tmp_name);
    // never write through a planted temp file
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    std::io::Write::write_all(&mut file, content.as_bytes())?;
    // keep the executable bit of a file being replaced
    if let Some(mode) = mode {
        file.set_permissions(mode)?;
    }
    fs::rename(&tmp, &target)
}
