use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Model selection flag of the claude CLI.
const MODEL_FLAG: &str = "--model";
const CLAUDE_BIN: &str = "claude";
const CLAUDE_HOME_ENV: &str = "CLAUDE_CONFIG_DIR";

#[derive(Debug)]
pub enum ExecError {
    Spawn(std::io::Error),
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecError::Spawn(e) => write!(f, "spawn `{CLAUDE_BIN}`: {e}"),
        }
    }
}

impl std::error::Error for ExecError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ExecError::Spawn(e) => Some(e),
        }
    }
}

impl From<std::io::Error> for ExecError {
    fn from(e: std::io::Error) -> Self {
        ExecError::Spawn(e)
    }
}

/// Spawn `claude -p` with streaming JSON events under the sandbox
/// `CLAUDE_CONFIG_DIR`. `model` (`sonnet`, `opus`, `haiku` or a full id)
/// is passed as `--model`; `None` keeps the CLI default.
pub fn exec_json(
    prompt: &str,
    claude_home: &Path,
    model: Option<&str>,
) -> Result<Child, ExecError> {
    let mut cmd = Command::new(CLAUDE_BIN);
    cmd.args(["-p", prompt, "--output-format", "stream-json", "--verbose"]);
    if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
        cmd.args([MODEL_FLAG, m]);
    }
    cmd.env(CLAUDE_HOME_ENV, claude_home)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(ExecError::Spawn)
}

/// Blocking drain of the child's newline-delimited JSON events.
pub fn drain_events(child: &mut Child, mut on_event: impl FnMut(&str)) -> std::io::Result<()> {
    let Some(stdout) = child.stdout.take() else {
        return Ok(());
    };
    for line in BufReader::new(stdout).lines() {
        on_event(line?.as_str());
    }
    child.wait()?;
    Ok(())
}

pub fn check_available() -> std::io::Result<()> {
    Command::new(CLAUDE_BIN)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(drop)
}
