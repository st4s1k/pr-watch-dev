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
    if let Some(tab) = lane
        .strip_prefix("auto-pick-")
        .or_else(|| label.strip_prefix("auto-pick-"))
    {
        let title = match tab {
            "by-size" => "By size",
            "jobs" => "Jobs",
            "runners" => "Runners",
            "autoscale" => "Auto-scale",
            other => other,
        };
        return format!("Auto-pick · {title}");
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

pub fn stop_now_words(snap: &Snapshot) -> (String, Vec<String>) {
    let ending: Vec<String> = snap
        .sessions
        .runner
        .iter()
        .map(|x| session_name(&x.lane, &x.label))
        .collect();
    let ends = if ending.is_empty() {
        "No runner session runs now.".to_string()
    } else {
        format!(
            "It ends {}: {}.",
            if ending.len() == 1 {
                "this runner session"
            } else {
                "these runner sessions"
            },
            ending.join(", ")
        )
    };
    let lost = "Each item being built starts again from scratch; the time it took is lost. Work already saved is kept. Start all brings the runners back.";
    ("Stop all runners now?".into(), vec![ends, lost.into()])
}
