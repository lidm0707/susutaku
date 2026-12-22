//! Rebuilding the default sandbox image from its build files, and reading
//! how current the image and the per-agent caches are.
//!
//! The build id is a hash of the files in the build context, computed the
//! same way as the backend entrypoint and `make sandbox-image`
//! (`find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -c1-16`),
//! so a build started here is not rebuilt again at the next container start.

use std::io::{BufRead, BufReader, Error};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use super::image::{AgentImage, BUILD_LABEL, cache_is_current, label};

const PODMAN_BIN: &str = "podman";
/// Overrides where the sandbox build files live.
pub const CONTEXT_ENV: &str = "SUSUTAKU_SANDBOX_CONTEXT";
/// Where the backend image copies `docker/sandbox/`.
const CONTAINER_CONTEXT: &str = "/usr/share/susutaku/sandbox";
/// The build files in a source checkout (host-run backend, repo root CWD).
const REPO_CONTEXT: &str = "docker/sandbox";
const CONTAINERFILE: &str = "Containerfile";
/// Length of the build id (hex chars), as `cut -c1-16`.
const BUILD_ID_LEN: usize = 16;
/// Repository of the per-agent cache tags (`image::cached_tag`).
const CACHE_REPO_PREFIX: &str = "localhost/susutaku-agent-cache:";
/// Image creation time as RFC 3339 (Go time layout).
const CREATED_FORMAT: &str = "{{.Created.Format \"2006-01-02T15:04:05Z07:00\"}}";

/// The directory holding the sandbox `Containerfile`, if one is found:
/// `SUSUTAKU_SANDBOX_CONTEXT`, then the backend image's copy, then the
/// checkout's `docker/sandbox`.
pub fn build_context() -> Option<PathBuf> {
    let candidates = std::env::var(CONTEXT_ENV)
        .ok()
        .map(PathBuf::from)
        .into_iter()
        .chain([PathBuf::from(CONTAINER_CONTEXT), PathBuf::from(REPO_CONTEXT)]);
    candidates
        .into_iter()
        .find(|dir| dir.join(CONTAINERFILE).is_file())
}

/// Build id of the files under `dir` (see the module docs).
pub fn context_build_id(dir: &Path) -> Result<String, Error> {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files.sort();
    let mut listing = String::new();
    for rel in files {
        let bytes = std::fs::read(dir.join(rel.trim_start_matches("./")))?;
        listing.push_str(&format!("{}  {rel}\n", hex(&Sha256::digest(&bytes))));
    }
    let mut id = hex(&Sha256::digest(listing.as_bytes()));
    id.truncate(BUILD_ID_LEN);
    Ok(id)
}

/// Relative paths (`./a/b`, as `find .` prints them) of every regular file.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect_files(root, &path, out)?;
        } else if kind.is_file() {
            let rel = path.strip_prefix(root).map_err(Error::other)?;
            out.push(format!("./{}", rel.to_string_lossy()));
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One per-agent cache image.
#[derive(Debug, Clone)]
pub struct AgentCache {
    pub agent: String,
    pub build: Option<String>,
    /// Built on the current default image: the next run uses it.
    pub current: bool,
}

/// The default image as it is now.
#[derive(Debug, Clone)]
pub struct ImageReport {
    pub image: String,
    pub exists: bool,
    pub created: Option<String>,
    /// [`BUILD_LABEL`] of the image.
    pub build: Option<String>,
    /// Build id of the build files the backend can see, if it can see them.
    pub context_build: Option<String>,
    pub caches: Vec<AgentCache>,
}

impl ImageReport {
    /// The build files changed since the image was built (or it is missing).
    pub fn outdated(&self) -> bool {
        !self.exists
            || self
                .context_build
                .as_ref()
                .is_some_and(|want| self.build.as_ref() != Some(want))
    }
}

/// Reads the default image, its build files and every agent cache.
pub fn report() -> ImageReport {
    let image = AgentImage::Coding.reference();
    let build = label(&image);
    let created = inspect(&image, CREATED_FORMAT);
    let caches = agent_caches()
        .into_iter()
        .map(|tag| {
            let cache_build = label(&tag);
            AgentCache {
                agent: tag.trim_start_matches(CACHE_REPO_PREFIX).to_owned(),
                current: cache_is_current(cache_build.as_deref(), build.as_deref()),
                build: cache_build,
            }
        })
        .collect();
    ImageReport {
        exists: created.is_some(),
        created,
        build,
        context_build: build_context().and_then(|dir| context_build_id(&dir).ok()),
        image,
        caches,
    }
}

fn inspect(reference: &str, format: &str) -> Option<String> {
    let out = Command::new(PODMAN_BIN)
        .args(["image", "inspect", "--format", format, reference])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !value.is_empty()).then_some(value)
}

fn agent_caches() -> Vec<String> {
    let Ok(out) = Command::new(PODMAN_BIN)
        .args(["images", "--format", "{{.Repository}}:{{.Tag}}"])
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let mut tags: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.starts_with(CACHE_REPO_PREFIX))
        .map(str::to_owned)
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

/// How much of the old image a rebuild keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    /// Reuse cached layers: only steps after a changed file run again.
    Cached,
    /// `--pull --no-cache`: new base images and fresh apt / npm packages.
    Fresh,
}

impl BuildMode {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Cached => &[],
            Self::Fresh => &["--pull", "--no-cache"],
        }
    }
}

/// Builds the default image from `context`, labelled with its build id;
/// every output line goes to `on_line`. Returns the build id.
pub fn rebuild(
    context: &Path,
    mode: BuildMode,
    mut on_line: impl FnMut(&str),
) -> Result<String, String> {
    let id = context_build_id(context).map_err(|e| format!("hash build files: {e}"))?;
    let image = AgentImage::Coding.reference();
    let mut child = Command::new(PODMAN_BIN)
        .arg("build")
        .args(mode.args())
        .arg("-f")
        .arg(context.join(CONTAINERFILE))
        .arg("--label")
        .arg(format!("{BUILD_LABEL}={id}"))
        .arg("-t")
        .arg(&image)
        .arg(context)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("podman build: {e}"))?;
    // stderr on its own thread so neither pipe fills up and blocks podman.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let stderr = child.stderr.take();
    let err_tx = tx.clone();
    let err_reader = std::thread::spawn(move || {
        if let Some(err) = stderr {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = err_tx.send(line);
            }
        }
    });
    let stdout = child.stdout.take();
    std::thread::spawn(move || {
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        }
    });
    for line in rx {
        on_line(&line);
    }
    let _ = err_reader.join();
    let status = child.wait().map_err(|e| format!("podman build: {e}"))?;
    if status.success() {
        Ok(id)
    } else {
        Err(format!("podman build failed ({status})"))
    }
}
