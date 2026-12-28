use crate::reader::holds::By;
use crate::run::{cmd, Cmd};
use crate::snapshot::Snapshot;

pub const APP_FEATURES: &str = "App features";
pub const APP_BUGS: &str = "App bugs";

pub const LANE_KEYS: [&str; 5] = ["queue", "bugs", "testfix", "tools", "refactor"];

pub const RUNNERS: [(&str, &str); 5] = [
    ("", APP_FEATURES),
    ("bugs", APP_BUGS),
    ("testfix", "Tests"),
    ("tools", "Tools"),
    ("refactor", "Refactor"),
];

pub fn session_name(lane: &str, label: &str) -> String {
    if lane == "handover" {
        return "Dev chat hand-over".to_string();
    }
    if let Some((_, name, _)) = crate::reader::settings::JOBS
        .iter()
        .find(|(key, ..)| *key == label)
    {
        return if lane == crate::reader::sessions::SWEEP_LANE {
            format!("{name} sweep")
        } else {
            name.to_string()
        };
    }
    let lane = crate::control::worker::LaneWorker::of_key(lane).map_or(lane, |b| {
        if b.row.1 == "queue" {
            ""
        } else {
            b.row.1
        }
    });
    let lane = RUNNERS
        .iter()
        .find(|(key, _)| *key == lane)
        .map_or("", |(_, name)| *name);
    format!("{lane} {label}").trim().to_string()
}

pub fn top_paused(snap: &Snapshot) -> bool {
    snap.holds
        .pause
        .as_ref()
        .is_some_and(|p| p.by != By::Network)
}

pub fn all_paused(snap: &Snapshot) -> bool {
    LANE_KEYS
        .iter()
        .all(|lane| snap.holds.by_you(lane).is_some())
}

pub fn resume_calls(snap: &Snapshot) -> Cmd {
    if top_paused(snap) {
        cmd(&["resume"])
    } else {
        LANE_KEYS
            .iter()
            .map(|lane| vec!["resume".to_string(), (*lane).to_string()])
            .collect()
    }
}
