pub mod sessionhost;
pub mod worker;

use crate::reader::doctors::LANES;
pub use sessionhost::{note_refusal, take_refused, HostSessions};

pub mod restart {
    pub const RESTART_WHY: &str = "a restart on new code";
}

pub fn tag_of(state: &str) -> String {
    match state {
        "bugs" | "testfix" | "tools" | "refactor" => format!("[{state}] "),
        _ => String::new(),
    }
}

pub fn lane_named(name: &str) -> Option<(&'static str, &'static str)> {
    let row = LANES
        .iter()
        .find(|l| l.1 == name)
        .or_else(|| LANES.iter().find(|l| l.2 == name))
        .or_else(|| LANES.iter().find(|l| l.0 == name));
    row.map(|l| (l.0, l.3))
}

pub fn id_of(name: &str) -> String {
    lane_named(name).map_or(name, |l| l.0).to_string()
}
