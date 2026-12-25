//! Small shared helpers (byte draining, truncation, cwd mapping).

use std::io::Read;

const CONTAINER_WORKSPACE: &str = "/workspace";
const OUTPUT_HEADROOM: usize = 2;
/// The start gets one part in this many, the end the rest.
const HEAD_SHARE: usize = 3;
const DROPPED_MARK: &str = "\n[… output left out …]\n";

/// Reads what is there into `into`, which never grows far past `cap`: the
/// start and the END are kept (the end says how a command went).
pub(crate) fn drain<R: Read>(rd: &mut R, cap: usize, into: &mut Vec<u8>) {
    let mut buf = [0u8; 8192];
    loop {
        match rd.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                into.extend_from_slice(&buf[..n]);
                if into.len() >= cap.saturating_mul(OUTPUT_HEADROOM) {
                    let half = cap / OUTPUT_HEADROOM;
                    let tail = into.len() - half;
                    into.splice(half..tail, DROPPED_MARK.bytes());
                }
            }
        }
    }
}

/// `text` within `max_bytes` (plus a short mark), cut in the MIDDLE: a
/// command's first lines say what ran, its last lines how it ended.
pub fn clip_middle(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut head = max_bytes / HEAD_SHARE;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (max_bytes - head);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    let left_out = tail - head;
    format!(
        "{}\n[… {left_out} bytes left out …]\n{}",
        &text[..head],
        &text[tail..]
    )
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
