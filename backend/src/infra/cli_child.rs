//! A CLI turn (`claude -p`) runs as a child process on a blocking thread.
//! When the caller gives up on the turn (timeout, cancelled run) dropping
//! the reply channel does not stop that thread: the CLI kept running — and,
//! rate limited, kept retrying on its own — beside the next attempt's CLI.
//! `ChildSlot` holds the running child so the caller can kill it.

use std::process::Child;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct ChildSlot(Arc<Mutex<SlotState>>);

#[derive(Default)]
enum SlotState {
    #[default]
    Empty,
    Running(Child),
    Killed,
}

impl ChildSlot {
    /// Hand the running child to the slot. A slot already killed kills it
    /// at once (the caller gave up before the child started) — false then.
    pub fn hold(&self, mut child: Child) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return true;
        };
        match *state {
            SlotState::Killed => {
                let _ = child.kill();
                let _ = child.wait();
                false
            }
            _ => {
                *state = SlotState::Running(child);
                true
            }
        }
    }

    /// Take the child back to wait on it; `None` = it was killed.
    pub fn take(&self) -> Option<Child> {
        let mut state = self.0.lock().ok()?;
        match std::mem::take(&mut *state) {
            SlotState::Running(child) => Some(child),
            other => {
                *state = other;
                None
            }
        }
    }

    /// Kill the child (if running) and refuse any child handed in later.
    pub fn kill(&self) {
        let Ok(mut state) = self.0.lock() else {
            return;
        };
        if let SlotState::Running(mut child) = std::mem::replace(&mut *state, SlotState::Killed) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn is_killed(&self) -> bool {
        self.0
            .lock()
            .map(|s| matches!(*s, SlotState::Killed))
            .unwrap_or(false)
    }
}
