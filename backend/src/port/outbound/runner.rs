//! Port: runs shell commands inside the agent sandbox.

pub trait Runner: Send + Sync + 'static {
    fn run(&self, cmd: &str) -> Result<String, String>;
    /// Like [`run`](Self::run), with outbound internet for the command —
    /// only called when the agent's policy has a `Network` allow rule.
    /// Runners that cannot open the network fall back to an offline run.
    fn run_online(&self, cmd: &str) -> Result<String, String> {
        self.run(cmd)
    }
    /// Replaces the env vars handed to every later command (the turn's
    /// agent variables). Runners without a sandbox ignore it.
    fn set_env(&self, _env: Vec<(String, String)>) {}
    /// Write a whole file into the agent work tree (coding tool). `path` is
    /// workspace-relative; escaping the work tree is rejected.
    fn write_file(&self, path: &str, content: &str) -> Result<(), String>;
    /// Absolute host path of the agent work tree (coding tool resolves against it).
    fn workspace_root(&self) -> std::path::PathBuf;
}
