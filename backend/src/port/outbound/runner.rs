//! Port: runs shell commands inside the agent sandbox.

pub trait Runner: Send + Sync + 'static {
    fn run(&self, cmd: &str) -> Result<String, String>;
    /// Write a whole file into the agent work tree (coding tool). `path` is
    /// workspace-relative; escaping the work tree is rejected.
    fn write_file(&self, path: &str, content: &str) -> Result<(), String>;
    /// Absolute host path of the agent work tree (coding tool resolves against it).
    fn workspace_root(&self) -> std::path::PathBuf;
}
