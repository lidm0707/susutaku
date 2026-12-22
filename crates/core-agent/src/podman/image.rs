//! Sandbox image selection and the per-agent image cache.
//!
//! Each spawned agent runs from an image (enum [`AgentImage`]; coding agents
//! get the toolchain image built by `make sandbox-image`). After every run
//! the container is committed to a per-agent cache tag on the host podman
//! storage, so toolchains/packages installed by the agent survive its
//! teardown and the next spawn of the same agent starts from that image.

use std::io::Error;
use std::process::{Command, Stdio};

const PODMAN_BIN: &str = "podman";
const CODING_IMAGE: &str = "localhost/susutaku-sandbox:latest";
const CODING_IMAGE_ENV: &str = "SUSUTAKU_SANDBOX_IMAGE";
const CACHE_REPO: &str = "localhost/susutaku-agent-cache";
const COMMIT_MSG: &str = "susutaku agent image cache";
const LAYERS_FORMAT: &str = "{{range .RootFS.Layers}}{{.}} {{end}}";

/// Image an agent sandbox runs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentImage {
    /// Default coding image (toolchain baked in via `make sandbox-image`).
    Coding,
    /// Explicit image reference.
    Custom(String),
}

impl AgentImage {
    pub fn reference(&self) -> String {
        match self {
            Self::Coding => {
                std::env::var(CODING_IMAGE_ENV).unwrap_or_else(|_| CODING_IMAGE.to_owned())
            }
            Self::Custom(image) => image.clone(),
        }
    }
}

/// Host-side cache tag for `agent` (sanitized into a valid tag).
pub fn cached_tag(agent: &str) -> String {
    let tag: String = agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{CACHE_REPO}:{tag}")
}

/// Whether an image reference already exists in host podman storage.
pub fn exists(reference: &str) -> bool {
    Command::new(PODMAN_BIN)
        .args(["image", "exists", reference])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Pull `reference` from its registry when it is not in host podman storage.
pub fn ensure(reference: &str) -> Result<(), String> {
    if exists(reference) {
        return Ok(());
    }
    let status = Command::new(PODMAN_BIN)
        .args(["pull", reference])
        .status()
        .map_err(|e| format!("podman pull {reference}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("podman pull {reference} failed"))
    }
}

/// The image a fresh sandbox for `agent` should run from: the cached image
/// when it was built on the current default image, otherwise the default. A
/// cache from an older default (or from a card-pinned image) would hide tools
/// the default ships — an agent that first ran before `git` was added never
/// got it.
pub fn resolve(agent: &str) -> String {
    let cached = cached_tag(agent);
    let base = AgentImage::Coding.reference();
    if !exists(&cached) {
        return base;
    }
    match (layers(&base), layers(&cached)) {
        (Some(b), Some(c)) if !built_on(&c, &b) => base,
        _ => cached,
    }
}

/// Whether an image with layers `image` was built on one with layers `base`.
pub fn built_on(image: &[String], base: &[String]) -> bool {
    image.starts_with(base)
}

/// Layer digests of a local image, oldest first; `None` when unreadable.
fn layers(reference: &str) -> Option<Vec<String>> {
    let out = Command::new(PODMAN_BIN)
        .args(["image", "inspect", "--format", LAYERS_FORMAT, reference])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let found: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    (!found.is_empty()).then_some(found)
}

/// Commit container `name` into `tag`, then remove it. Best-effort removal:
/// a failed commit is reported, a failed cleanup is not.
pub(crate) fn commit_and_remove(name: &str, tag: &str) -> Result<(), Error> {
    let status = Command::new(PODMAN_BIN)
        .args(["commit", "-m", COMMIT_MSG, name, tag])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(Error::other(format!(
            "podman commit {name} -> {tag} failed"
        )));
    }
    let _ = Command::new(PODMAN_BIN)
        .args(["rm", "-f", "-t", "0", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}
