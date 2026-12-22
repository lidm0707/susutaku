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
/// Label the default sandbox image carries: a hash of its build files
/// (set by `make sandbox-image` and the backend entrypoint).
pub const BUILD_LABEL: &str = "susutaku.sandbox.build";
/// What a Go template prints for a missing map key.
const NO_VALUE: &str = "<no value>";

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
/// when present and committed from the current default image, otherwise the
/// default. A cache from an older default (built before new tools such as
/// the wallet CLI were added) is skipped; the next run commits over it.
pub fn resolve(agent: &str) -> String {
    let cached = cached_tag(agent);
    let default = AgentImage::Coding.reference();
    if exists(&cached) && cache_is_current(label(&cached).as_deref(), label(&default).as_deref()) {
        return cached;
    }
    default
}

/// Whether an agent cache built on `cache_build` may still be used when the
/// default image is `base_build` (both the [`BUILD_LABEL`] value). Commits
/// inherit the label, so a cache carries the build of the image it grew
/// from. Unlabelled on both sides (a hand-built image) keeps the cache.
pub fn cache_is_current(cache_build: Option<&str>, base_build: Option<&str>) -> bool {
    cache_build == base_build
}

/// The [`BUILD_LABEL`] of a local image, when it has one.
pub(crate) fn label(reference: &str) -> Option<String> {
    let out = Command::new(PODMAN_BIN)
        .args([
            "image",
            "inspect",
            "--format",
            &format!("{{{{ index .Labels \"{BUILD_LABEL}\" }}}}"),
            reference,
        ])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!value.is_empty() && value != NO_VALUE).then_some(value)
}

/// Layers an agent cache may reach; the commit that would pass it writes one
/// flat layer instead (slow, but overlay storage refuses very deep images).
const CACHE_LAYERS_MAX: usize = 40;
/// Paths every session touches; a container that changed nothing else has
/// nothing worth caching.
const RUN_PATHS: [&str; 5] = ["/workspace", "/context.md", "/tmp", "/run", "/var/tmp"];

/// Commit container `name` into `tag` when it changed something, then remove
/// it. Best-effort removal: a failed commit is reported, a failed cleanup is
/// not. No `-m`: podman refuses a message on its default (OCI) image format.
pub(crate) fn commit_and_remove(name: &str, tag: &str) -> Result<(), Error> {
    if podman_out(&["diff", name]).is_none_or(|diff| changes_image(&diff)) {
        commit(name, tag)?;
    }
    let _ = Command::new(PODMAN_BIN)
        .args(["rm", "-f", "-t", "0", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

fn commit(name: &str, tag: &str) -> Result<(), Error> {
    let deep = podman_out(&["inspect", "--format", "{{.Image}}", name])
        .and_then(|image| {
            podman_out(&[
                "image",
                "inspect",
                "--format",
                "{{len .RootFS.Layers}}",
                image.trim(),
            ])
        })
        .and_then(|layers| layers.trim().parse::<usize>().ok())
        .is_some_and(|layers| layers >= CACHE_LAYERS_MAX);
    let replaced = deep
        .then(|| podman_out(&["image", "inspect", "--format", "{{.Id}}", tag]))
        .flatten();
    let mut args = vec!["commit", "-q"];
    if deep {
        args.push("--squash");
    }
    args.extend([name, tag]);
    if podman_out(&args).is_none() {
        return Err(Error::other(format!(
            "podman commit {name} -> {tag} failed"
        )));
    }
    // the flat image shares nothing with the old chain
    if let Some(old) = replaced {
        let _ = podman_out(&["rmi", "-f", old.trim()]);
    }
    Ok(())
}

/// Whether `podman diff` output names anything besides [`RUN_PATHS`]. A
/// folder is listed as changed (`C`) when something below it is, so such a
/// line alone says nothing.
pub fn changes_image(diff: &str) -> bool {
    let paths: Vec<&str> = diff
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(_, path)| path)
        .collect();
    let below = |path: &str, dir: &str| {
        path.strip_prefix(dir.trim_end_matches('/'))
            .is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'))
    };
    paths.iter().any(|path| {
        let of_the_run = RUN_PATHS.iter().any(|run| path == run || below(path, run));
        let parent = paths.iter().any(|other| below(other, path));
        !of_the_run && !parent
    })
}

/// Stdout of a podman command that succeeded.
fn podman_out(args: &[&str]) -> Option<String> {
    let out = Command::new(PODMAN_BIN)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}
