use crate::common::saved;
use prw_dev_ui::lanehead::LaneHead;
use prw_dev_ui::reader::holds::Holds;
use prw_dev_ui::rowstate::LANES;
use prw_dev_ui::snapshot::Snapshot;
use prw_dev_ui::tray::menu::Shown;
use serde_json::{json, Value};

fn runner(running: bool) -> Value {
    json!({"Ok": {"running": running, "state": if running { "Waiting" } else { "Off" }, "paused": null, "stopped": null, "bugs_wait": 0, "building": null, "ship": null}})
}

fn world(running: bool) -> Value {
    let mut r = saved();
    for lane in LANES {
        r["runners"][lane] = runner(running);
    }
    r["holds"] = json!(Holds::default());
    r
}

#[test]
fn a_row_is_the_lane_heads_words() {
    let r = Snapshot::of(&world(true));
    let bugs = r.lanes.iter().find(|l| l.key == "bugs").unwrap();
    let pill = LaneHead::of(bugs, &r).pill.unwrap().0;
    assert!(
        Shown::of(&r).rows.contains(&format!("App bugs · {pill}")),
        "{:?}",
        Shown::of(&r).rows
    );
    let mut down = world(true);
    down["runners"]["bugs"] = runner(false);
    let down = Snapshot::of(&down);
    assert!(
        Shown::of(&down)
            .rows
            .contains(&"App bugs · Not running".to_string()),
        "{:?}",
        Shown::of(&down).rows
    );
}
