//! Chat thread environments report to the session registry: start (chat vs
//! one-turn), and on release the finish with the archived context.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use backend::app::chat::ONE_TURN_PREFIX;
use backend::infra::thread_env::ThreadEnvManager;
use backend::port::outbound::ThreadEnvs;
use manager_rs::session::{SessionObserver, SessionStart};

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<String>>,
    archived: Mutex<Vec<PathBuf>>,
}

impl SessionObserver for Recorder {
    fn started(&self, s: SessionStart) {
        self.events
            .lock()
            .expect("lock")
            .push(format!("start {} {} {}", s.kind.as_str(), s.key, s.agent));
    }
    fn ran(&self, key: &str, _cmd: &str) {
        self.events.lock().expect("lock").push(format!("ran {key}"));
    }
    fn finished(&self, key: &str, archived: Option<PathBuf>) {
        self.events.lock().expect("lock").push(format!("finish {key}"));
        if let Some(p) = archived {
            self.archived.lock().expect("lock").push(p);
        }
    }
}

#[test]
fn thread_and_one_turn_envs_are_sessions() {
    let rec = Arc::new(Recorder::default());
    let envs = ThreadEnvManager::new().with_observer(rec.clone());
    let one_turn = format!("{ONE_TURN_PREFIX}9001-0");

    envs.runner_for("9001", Some("zai")).expect("thread env");
    envs.runner_for("9001", Some("zai")).expect("reused, no second start");
    envs.runner_for(&one_turn, None).expect("one-turn env");
    envs.release("9001");
    envs.release(&one_turn);

    let events = rec.events.lock().expect("lock").clone();
    assert_eq!(
        events,
        vec![
            "start chat chat:9001 zai".to_owned(),
            format!("start one_turn chat:{one_turn} "),
            "finish chat:9001".to_owned(),
            format!("finish chat:{one_turn}"),
        ]
    );
    let archived = rec.archived.lock().expect("lock").clone();
    assert_eq!(archived.len(), 2, "both contexts archived");
    for p in archived {
        assert!(p.is_file(), "archive exists: {p:?}");
        std::fs::remove_file(p).ok();
    }
}
