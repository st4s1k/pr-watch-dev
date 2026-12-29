pub use prw_dev_reader::spend::*;

use crate::cmds::devhome::DevHome;
use crate::cmds::files::{object, say};
use crate::cmds::gateset::GateSet;
use crate::progress::lines::Lines;
use crate::queue::pairs::Pairs;
use crate::reader::gaterule::{Gate, Mode, SPEND_LANES};
use serde_json::{json, Value};
use std::path::Path;

pub fn lane_empty(tools: &Path, lane: &str) -> bool {
    Pairs::at(DevHome::of(tools).join("queue"))
        .in_dir(lane)
        .is_empty()
}

pub fn tick(tools: &Path, now: i64) {
    let path = DevHome::of(tools).join("state/gate.json");
    let obj = object(&path);
    if obj.is_empty() {
        return;
    }
    let g = Gate::read(Some(&Value::Object(obj)));
    if g.mode != Mode::Calendar || g.follow_line || g.spend <= 0.0 {
        return;
    }
    let mut end = g.spend_end;
    if end.is_none() {
        if g.spend_until == "time" {
            if let Some(at) = g.spend_at.filter(|at| now >= *at) {
                let _ = GateSet::run(tools, &[json!({"spend_end": at}).to_string()], false);
                end = Some(at);
            }
        } else {
            let lane = until_lane(&g.spend_until);
            if SPEND_LANES.contains(&lane) && lane_empty(tools, lane) {
                let _ = GateSet::run(tools, &[json!({"spend_end": now}).to_string()], false);
                return;
            }
        }
    }
    if let Some(at) = end {
        if now >= at + SLOPE_MS {
            let clear = json!({
                "spend": 0,
                "spend_until": "",
                "spend_at": null,
                "spend_end": null,
            })
            .to_string();
            let _ = GateSet::run(tools, &[clear], false);
            say(
                tools,
                &format!(
                    "Spend now ended, the gate is back at {} %",
                    Lines::tenth(g.points)
                ),
            );
        }
    }
}
