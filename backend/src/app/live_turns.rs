//! In-flight chat turns per thread, so a reloaded page can show what an
//! agent is still writing. The turn itself runs detached from the HTTP
//! stream; this registry only mirrors its latest text until it is saved.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// One running turn: who is answering and the current round's text.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct LiveTurn {
    pub id: u64,
    pub agent: Option<String>,
    pub text: String,
}

/// Thread id → its running turns (several agents can answer one message).
#[derive(Debug, Default)]
pub struct LiveTurns {
    next: AtomicU64,
    by_thread: RwLock<HashMap<i64, Vec<LiveTurn>>>,
}

impl LiveTurns {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Register a turn that just started; returns its id.
    pub fn start(&self, thread_id: i64, agent: Option<String>) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.write()
            .entry(thread_id)
            .or_default()
            .push(LiveTurn { id, agent, text: String::new() });
        id
    }

    /// A new inference round started: the visible text starts over.
    pub fn new_round(&self, thread_id: i64, id: u64) {
        self.edit(thread_id, id, String::clear);
    }

    pub fn push(&self, thread_id: i64, id: u64, delta: &str) {
        self.edit(thread_id, id, |t| t.push_str(delta));
    }

    /// The turn ended (saved or failed): drop it.
    pub fn finish(&self, thread_id: i64, id: u64) {
        let mut map = self.write();
        if let Some(turns) = map.get_mut(&thread_id) {
            turns.retain(|t| t.id != id);
            if turns.is_empty() {
                map.remove(&thread_id);
            }
        }
    }

    pub fn of_thread(&self, thread_id: i64) -> Vec<LiveTurn> {
        self.by_thread
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&thread_id)
            .cloned()
            .unwrap_or_default()
    }

    fn edit(&self, thread_id: i64, id: u64, f: impl FnOnce(&mut String)) {
        if let Some(turn) = self
            .write()
            .get_mut(&thread_id)
            .and_then(|ts| ts.iter_mut().find(|t| t.id == id))
        {
            f(&mut turn.text);
        }
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<i64, Vec<LiveTurn>>> {
        self.by_thread.write().unwrap_or_else(|e| e.into_inner())
    }
}
