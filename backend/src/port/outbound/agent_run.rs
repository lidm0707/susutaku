//! Agent-run port: run a command inside a named agent's sandbox for one chat.

pub trait AgentRun: Send + Sync + 'static {
    /// Runs `cmd` as `agent` inside the sandbox it has for `chat` (spawned
    /// on demand): one sandbox per (agent, chat), so two chats never share
    /// files or context. Output becomes the slot's pending result; the
    /// command joins its transcript and the run counter advances. `env` is
    /// the agent's sandbox variables, applied before the command.
    fn run_for(
        &self,
        agent: &str,
        chat: &str,
        cmd: &str,
        env: Vec<(String, String)>,
    ) -> Result<String, String>;

    /// The chat is over (one-turn chat finished): tear its sandboxes down.
    fn end_chat(&self, chat: &str);
}
