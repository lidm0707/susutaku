//! Small shared helpers (byte draining, truncation, cwd mapping).

use std::io::Read;

const CONTAINER_WORKSPACE: &str = "/workspace";
const OUTPUT_HEADROOM: usize = 2;

pub(crate) fn drain<R: Read>(rd: &mut R, cap: usize, into: &mut Vec<u8>) {
    let mut buf = [0u8; 8192];
    let mut dropped = false;
    loop {
        match rd.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if dropped {
                    continue;
                }
                into.extend_from_slice(&buf[..n]);
                if into.len() >= cap.saturating_mul(OUTPUT_HEADROOM) {
                    dropped = true;
                }
            }
        }
    }
}

pub(crate) fn truncate_bytes(text: &mut String, max_bytes: usize) {
    if text.len() <= max_bytes {
        return;
    }
    let mut cut = max_bytes;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
}

/// Map the stored relative cwd to its path inside the container.
pub(crate) fn cwd_mount_path(rel: &str) -> String {
    let rel = rel.trim();
    if rel.is_empty() || rel == "." {
        CONTAINER_WORKSPACE.to_string()
    } else {
        format!("{CONTAINER_WORKSPACE}/{}", rel.trim_start_matches('/'))
    }
}

/// Total bytes of regular files under `root`. Symlinks are never followed
/// (a link to `/` must not count the host); unreadable entries are skipped.
pub fn dir_size(root: &std::path::Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file()
                && let Ok(meta) = entry.metadata()
            {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}
