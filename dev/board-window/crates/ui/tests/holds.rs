use crate::common::saved;
use prw_dev_ui::reader::holds::{self, By, Holds};
use prw_dev_ui::{cmd, Board, Recorder};
use serde_json::json;
use std::sync::Arc;

#[test]
fn pause_resume_and_pause_here_show_at_once() {
    let mut r = saved();
    let mut held = Holds::default();
    held.lanes.insert("tools".into(), Ok("08:15".into()));
    held.pause = Some(holds::Pause {
        by: By::You,
        since: Ok("09:00".into()),
        waiting_for: vec![],
        why: String::new(),
    });
    r["holds"] = json!(held);
    let rec = Recorder::new();
    let mut b = Board::running(r, Arc::new(rec.clone()));
    let lanes = |b: &Board| b.snap.holds.as_ref().clone();
    b.press("resume tools", cmd(&["resume", "tools"]));
    let h = lanes(&b);
    assert!(h.pause.is_none(), "the top Pause ends");
    assert!(!h.lanes.contains_key("tools"), "tools runs again");
    assert_eq!(
        h.lanes.keys().collect::<Vec<_>>(),
        ["bugs", "queue", "refactor", "testfix"],
        "the other four keep the top Pause's time"
    );
    b.press("pause-at", cmd(&["pause-at", "bugs", "A title"]));
    assert_eq!(lanes(&b).here["bugs"], "A title");
    b.press("unpause-at", cmd(&["pause-at", "bugs"]));
    assert!(!lanes(&b).here.contains_key("bugs"));
}

#[test]
fn extra_worker_wait_of_falls_back_to_lane_wait() {
    let mut h = Holds::default();
    h.waiting
        .insert("app".into(), "waits: 1 bugs queued".into());
    assert_eq!(h.wait_of("queue"), Some("waits: 1 bugs queued"));
    assert_eq!(h.wait_of("queue2"), Some("waits: 1 bugs queued"));
    assert_eq!(h.wait_of("queue-2"), Some("waits: 1 bugs queued"));

    h.waiting
        .insert("queue2".into(), "waits: another reason".into());
    assert_eq!(h.wait_of("queue2"), Some("waits: another reason"));
    assert_eq!(h.wait_of("queue-2"), Some("waits: another reason"));

    h.waiting.insert("queue2".into(), holds::OFF_WHY.into());
    assert_eq!(h.wait_of("queue2"), None);
    assert_eq!(h.wait_of("queue-2"), None);
}
