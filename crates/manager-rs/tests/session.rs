//! Session registry hooks: the manager reports slot start and finish (with
//! the archived context) to its observer. No command runs, so no container
//! starts.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use manager_rs::manager::Manager;
use manager_rs::session::{
    SessionKind, SessionObserver, SessionStart, history_path_in, safe_key,
};

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<String>>,
    archived: Mutex<Option<PathBuf>>,
}

impl SessionObserver for Recorder {
    fn started(&self, s: SessionStart) {
        self.events
            .lock()
            .expect("lock")
            .push(format!("start {} {} {}", s.kind.as_str(), s.key, s.agent));
    }
    fn ran(&self, key: &str, cmd: &str) {
        self.events.lock().expect("lock").push(format!("ran {key} {cmd}"));
    }
    fn finished(&self, key: &str, archived: Option<PathBuf>) {
        self.events.lock().expect("lock").push(format!("finish {key}"));
        *self.archived.lock().expect("lock") = archived;
    }
}

#[test]
fn kinds_round_trip() {
    for k in SessionKind::ALL {
        assert_eq!(SessionKind::parse(k.as_str()), Some(k));
    }
    assert_eq!(SessionKind::parse("nope"), None);
}

#[test]
fn keys_are_dir_safe_and_history_paths_unique() {
    assert_eq!(safe_key("coder#12"), "coder_12");
    assert_eq!(safe_key("chat:../x"), "chat____x");
    let root = std::path::Path::new("h");
    let a = history_path_in(root, "coder#12");
    assert!(a.starts_with(root));
    assert!(a.to_string_lossy().ends_with(".md"));
    assert!(a.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("coder_12-")));
}

#[test]
fn manager_reports_start_and_finish_with_archive() {
    let manager = Manager::new();
    let rec = Arc::new(Recorder::default());
    manager.set_observer(rec.clone());

    manager.spawn("session-probe").expect("spawn");
    manager.finish("session-probe").expect("finish");

    let events = rec.events.lock().expect("lock").clone();
    assert_eq!(
        events,
        vec![
            "start agent_run session-probe session-probe".to_owned(),
            "finish session-probe".to_owned()
        ]
    );
    let archived = rec.archived.lock().expect("lock").clone().expect("archived path");
    assert!(archived.is_file(), "context kept after teardown: {archived:?}");
    std::fs::remove_file(archived).ok();
}
