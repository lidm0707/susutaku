//! Manager-backed agent-run adapter: routes a chat toolcall to the named
//! agent's podman sandbox for that chat (manager slot `agent#chat-<chat>`).

use crate::port::outbound::AgentRun;
use manager_rs::manager::Manager;
use std::sync::Arc;

pub struct ManagerRun {
    manager: Arc<Manager>,
}

impl ManagerRun {
    pub fn new(manager: Arc<Manager>) -> Self {
        Self { manager }
    }
}

impl AgentRun for ManagerRun {
    fn run_for(
        &self,
        agent: &str,
        chat: &str,
        cmd: &str,
        env: Vec<(String, String)>,
    ) -> Result<String, String> {
        let slot = self.manager.spawn_chat(agent, chat)?;
        self.manager.set_env(&slot, env)?;
        self.manager.run(&slot, cmd)
    }

    fn end_chat(&self, chat: &str) {
        self.manager.finish_chat(chat);
    }
}
