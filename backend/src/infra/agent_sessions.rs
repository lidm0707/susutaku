//! Session registry writer: turns manager / thread-env lifecycle events
//! into `agent_sessions` rows. Owners call from blocking threads, so events
//! go through one unbounded queue drained by a single task — writes keep
//! their order (start before its commands) and never block a sandbox.

use std::path::PathBuf;

use manager_rs::session::{SessionObserver, SessionStart};
use task_rs::{AgentSessionNew, last_cmd_summary};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::infra::postgres::Store;

enum SessionEvent {
    Started(SessionStart),
    Ran { key: String, cmd: String },
    Finished { key: String, archived: Option<PathBuf> },
}

/// The observer handed to the manager and the thread environments.
pub struct DbSessionObserver {
    tx: UnboundedSender<SessionEvent>,
}

impl DbSessionObserver {
    /// Start the writer task on the current runtime. Call inside tokio.
    pub fn spawn(store: Store) -> Self {
        let (tx, rx) = unbounded_channel();
        tokio::spawn(drain(store, rx));
        Self { tx }
    }
}

fn path_text(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

async fn drain(store: Store, mut rx: UnboundedReceiver<SessionEvent>) {
    while let Some(event) = rx.recv().await {
        let result = match event {
            SessionEvent::Started(s) => store
                .session_start(&AgentSessionNew {
                    kind: s.kind.as_str().to_owned(),
                    key: s.key,
                    agent: s.agent,
                    work_tree: path_text(&s.work_tree),
                    context_path: path_text(&s.context),
                })
                .await
                .map(|_| ()),
            SessionEvent::Ran { key, cmd } => store.session_ran(&key, &cmd).await,
            SessionEvent::Finished { key, archived } => {
                let path = archived.as_deref().map(path_text);
                store.session_finish(&key, path.as_deref()).await
            }
        };
        if let Err(e) = result {
            tracing::warn!("agent session not recorded: {e}");
        }
    }
}

impl SessionObserver for DbSessionObserver {
    fn started(&self, start: SessionStart) {
        let _ = self.tx.send(SessionEvent::Started(start));
    }

    fn ran(&self, key: &str, cmd: &str) {
        let _ = self.tx.send(SessionEvent::Ran {
            key: key.to_owned(),
            cmd: last_cmd_summary(cmd),
        });
    }

    fn finished(&self, key: &str, archived: Option<PathBuf>) {
        let _ = self.tx.send(SessionEvent::Finished {
            key: key.to_owned(),
            archived,
        });
    }
}
