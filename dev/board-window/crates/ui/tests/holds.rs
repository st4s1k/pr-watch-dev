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
