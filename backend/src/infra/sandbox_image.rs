//! One rebuild of the default sandbox image at a time, started from the
//! Sandbox page. The build runs on its own thread; the page polls the job
//! (state + the last lines of podman's output).

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use core_agent::podman::image_build::{self, BuildMode};

/// Lines of build output kept for the page.
pub const LOG_TAIL_LINES: usize = 200;

/// Where the last (or current) rebuild is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BuildState {
    /// No rebuild since the backend started.
    Idle,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct BuildJob {
    pub state: BuildState,
    /// `fresh` (--pull --no-cache) or `cached`.
    pub fresh: bool,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// Build id of a finished build, or why it failed.
    pub result: Option<String>,
    pub log: Vec<String>,
}

impl BuildJob {
    const fn idle() -> Self {
        Self {
            state: BuildState::Idle,
            fresh: false,
            started_at: None,
            finished_at: None,
            result: None,
            log: Vec::new(),
        }
    }
}

struct Job {
    job: BuildJob,
    tail: VecDeque<String>,
}

fn slot() -> &'static Mutex<Job> {
    static JOB: OnceLock<Mutex<Job>> = OnceLock::new();
    JOB.get_or_init(|| {
        Mutex::new(Job {
            job: BuildJob::idle(),
            tail: VecDeque::new(),
        })
    })
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// The current job, with its log tail.
pub fn job() -> BuildJob {
    let guard = slot().lock().unwrap_or_else(|p| p.into_inner());
    let mut job = guard.job.clone();
    job.log = guard.tail.iter().cloned().collect();
    job
}

/// Why a rebuild could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    AlreadyRunning,
    NoBuildFiles,
}

impl StartError {
    pub fn message(self) -> &'static str {
        match self {
            Self::AlreadyRunning => "a sandbox image build is already running",
            Self::NoBuildFiles => {
                "sandbox build files not found (set SUSUTAKU_SANDBOX_CONTEXT to the folder with the Containerfile)"
            }
        }
    }
}

/// Starts a rebuild on its own thread.
pub fn start(fresh: bool) -> Result<BuildJob, StartError> {
    let context = image_build::build_context().ok_or(StartError::NoBuildFiles)?;
    {
        let mut guard = slot().lock().unwrap_or_else(|p| p.into_inner());
        if guard.job.state == BuildState::Running {
            return Err(StartError::AlreadyRunning);
        }
        guard.tail.clear();
        guard.job = BuildJob {
            state: BuildState::Running,
            fresh,
            started_at: Some(now()),
            ..BuildJob::idle()
        };
    }
    let mode = if fresh { BuildMode::Fresh } else { BuildMode::Cached };
    std::thread::spawn(move || {
        let outcome = image_build::rebuild(&context, mode, |line| {
            let mut guard = slot().lock().unwrap_or_else(|p| p.into_inner());
            if guard.tail.len() == LOG_TAIL_LINES {
                guard.tail.pop_front();
            }
            guard.tail.push_back(line.to_owned());
        });
        let mut guard = slot().lock().unwrap_or_else(|p| p.into_inner());
        guard.job.finished_at = Some(now());
        match outcome {
            Ok(id) => {
                guard.job.state = BuildState::Done;
                guard.job.result = Some(id);
            }
            Err(e) => {
                guard.job.state = BuildState::Failed;
                guard.job.result = Some(e);
            }
        }
    });
    Ok(job())
}
