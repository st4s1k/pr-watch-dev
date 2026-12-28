use crate::reader::flight::{Flight, InFlight};
use crate::reader::queue::QueueRow;
use crate::reader::runner::{Runner, State};
use crate::reader::shipping::StageState;
use crate::reader::stages::StageName;
use crate::snapshot::{Lane, Snapshot};
use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Lit,
    Paused,
    Dim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Open,
    PauseAll,
    ResumeAll,
    StopNow,
    StopAfter,
    StartAll,
    Quit,
}

impl Press {
    pub fn id(self) -> &'static str {
        match self {
            Press::Open => "open",
            Press::PauseAll => "pause-all",
            Press::ResumeAll => "resume-all",
            Press::StopNow => "stop-now",
            Press::StopAfter => "stop-after",
            Press::StartAll => "start-all",
            Press::Quit => "quit",
        }
    }

    pub fn from_id(id: &str) -> Option<Press> {
        [
            Press::Open,
            Press::PauseAll,
            Press::ResumeAll,
            Press::StopNow,
            Press::StopAfter,
            Press::StartAll,
            Press::Quit,
        ]
        .into_iter()
        .find(|p| p.id() == id)
    }

    pub fn calls(&self, snap: &Snapshot) -> Vec<Vec<String>> {
        match self {
            Press::PauseAll => crate::run::cmd(&["pause"]),
            Press::ResumeAll => crate::runners::resume_calls(snap),
            Press::StopAfter => crate::run::cmd(&["stop-all", "after"]),
            Press::StartAll => crate::run::cmd(&["start"]),
            _ => vec![],
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Entry {
    Row(String),
    Separator,
    Item(Press, &'static str, bool),
    Sub(&'static str, Vec<(Press, &'static str)>),
}

#[derive(Debug, PartialEq)]
pub struct Shown {
    pub look: Look,
    pub rows: Vec<String>,
    pub runs: bool,
    pub all_paused: bool,
}

fn restart_words(runner: &Runner) -> Option<&'static str> {
    (runner.state == State::Restarting).then(|| {
        if runner.building.is_some() {
            "Restarts after this item"
        } else {
            "Restarting"
        }
    })
}

fn down_words(snap: &Snapshot, lane: &str, runner: &Result<Runner, Error>) -> String {
    let runner = match runner {
        Ok(runner) => runner,
        Err(why) => return why.to_string(),
    };
    if !runner.running {
        return "Not running".into();
    }
    let held = &snap.holds;
    let paused_by = format!("Paused by {}", held.who(lane));
    match held.by_you(lane) {
        Some(Ok(since)) if since.is_empty() => return paused_by,
        Some(Ok(since)) => return format!("{paused_by} · {since}"),
        Some(Err(why)) => return format!("{paused_by} · {why}"),
        None => {}
    }
    match runner.state {
        State::Restarting => restart_words(runner).unwrap_or("Restarting").into(),
        State::Stopping => "Stopping".into(),
        State::Building => "Building".into(),
        State::Shipping => "Shipping".into(),
        State::Running => "Running".into(),
        State::Paused => "Paused".into(),
        State::Waiting if lane == "queue" => "Waiting for an item".into(),
        State::Waiting => "Waiting".into(),
        State::Stopped | State::Off => "Not running".into(),
    }
}

fn lane_item(l: &Lane) -> Option<&Flight> {
    match &l.flight {
        Ok(InFlight::Item(f)) => Some(f),
        _ => None,
    }
}

fn step_words(flight: &Flight) -> Option<String> {
    let stage = flight
        .stages
        .iter()
        .find(|s| matches!(s.state, StageState::Running | StageState::Held))?;
    Some(
        match (stage.name, stage.step.as_str(), flight.since.as_str()) {
            (StageName::Plan, _, "") => "Planning".into(),
            (StageName::Plan, _, since) => format!("Planning · since {since}"),
            (StageName::Build, _, "") => "Building".into(),
            (StageName::Build, _, since) => format!("Building · since {since}"),
            (StageName::Check, "", _) => "Checking".into(),
            (StageName::Check, "lock", _) => "Checking · waits for the cargo lock".into(),
            (StageName::Check, "train", _) => "Queued to ship".into(),
            (StageName::Check, on, _) => format!("Checking · {on}"),
            (StageName::Push, ..) => "Pushing".into(),
            (StageName::Merge, ..) => "Merging".into(),
            (StageName::Release, "", _) => "Releasing".into(),
            (StageName::Release, on, _) => format!("Releasing {on}"),
            (StageName::Live, ..) => "Going live".into(),
        },
    )
}

fn stuck_words(l: &Lane) -> String {
    let stage = lane_item(l).and_then(|f| {
        f.stages.iter().find(|s| s.stuck).or_else(|| {
            f.stages
                .iter()
                .find(|s| matches!(s.state, StageState::Running | StageState::Held))
        })
    });
    let Some(s) = stage else {
        return "Stuck".into();
    };
    let said: Vec<&str> = [s.name.word(), &s.value, &s.unit]
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect();
    format!("Stuck · {}", said.join(" "))
}

fn idle_tag(l: &Lane) -> Option<String> {
    match QueueRow::by_needs(l.queue.rows.iter().filter(|x| !x.building).collect()).first() {
        Some(x) if !x.waits.is_empty() => Some(format!(
            "Idle · {}",
            if x.waits_short.is_empty() {
                &x.waits
            } else {
                &x.waits_short
            }
        )),
        Some(_) => None,
        None if l.later.rows.is_empty() => None,
        None => Some(format!("Idle · {} in Later", l.later.rows.len())),
    }
}

fn running_words(l: &Lane, snap: &Snapshot) -> String {
    let held = &snap.holds;
    let paused_by = format!("Paused by {}", held.who(l.key));
    match held.by_you(l.key) {
        Some(Ok(since)) if since.is_empty() => return paused_by,
        Some(Ok(since)) => return format!("{paused_by} · {since}"),
        _ => {}
    }
    if let Some(words) = l.runner.as_ref().ok().and_then(restart_words) {
        return words.into();
    }
    let grooming = snap.sessions.runner.iter().any(|s| {
        s.label == "groom"
            && (s.lane.is_empty()
                || s.lane == crate::reader::sessions::SWEEP_LANE
                || s.lane == l.key)
    });
    if grooming {
        return "Grooming".into();
    }
    if let Some(r) = l.runner.as_ref().ok().filter(|r| r.held()) {
        return format!("Held · {}", r.mac_held);
    }
    if l.stuck.is_some() {
        return stuck_words(l);
    }
    if let Some(words) = lane_item(l).and_then(step_words) {
        return words;
    }
    let Ok(runner) = &l.runner else {
        return "Not read".into();
    };
    if let Some(words) = Snapshot::gate_wait(l) {
        return words;
    }
    if runner.state == State::Building {
        return "Building".into();
    }
    if !runner.wait_for.is_empty() {
        return format!("Waits for {}", runner.wait_for);
    }
    if runner.release_suite {
        return "Release suite".into();
    }
    if runner.state == State::Shipping {
        return "Shipping".into();
    }
    if runner.state == State::Running {
        return "Running".into();
    }
    if runner.state == State::Paused {
        return runner.paused.clone().unwrap_or_default().hold_words();
    }
    match runner.bugs_wait {
        0 => idle_tag(l).unwrap_or_else(|| "Idle".into()),
        _ => "Waits for App bugs".into(),
    }
}

impl Shown {
    pub fn of(snap: &Snapshot) -> Shown {
        let runs = snap.holds.stop.is_none();
        let all_paused = crate::runners::all_paused(snap);
        let look = if !runs {
            Look::Dim
        } else if all_paused {
            Look::Paused
        } else {
            Look::Lit
        };
        let rows = snap
            .lanes
            .iter()
            .map(|l| {
                let down = l.runner.as_ref().map_or(true, |x| !x.running);
                let words = if down {
                    down_words(snap, l.key, &l.runner)
                } else {
                    running_words(l, snap)
                };
                format!("{} · {words}", l.name)
            })
            .collect();
        Shown {
            look,
            rows,
            runs,
            all_paused,
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self.rows.iter().cloned().map(Entry::Row).collect();
        out.push(Entry::Separator);
        out.push(Entry::Item(Press::Open, "Open the devboard", true));
        out.push(if self.all_paused {
            Entry::Item(Press::ResumeAll, "Resume all", self.runs)
        } else {
            Entry::Item(Press::PauseAll, "Pause all", self.runs)
        });
        out.push(if self.runs {
            Entry::Sub(
                "Stop all",
                vec![
                    (Press::StopNow, "Stop now"),
                    (Press::StopAfter, "After the current items"),
                ],
            )
        } else {
            Entry::Item(Press::StartAll, "Start all", true)
        });
        out.push(Entry::Separator);
        out.push(Entry::Item(
            Press::Quit,
            if self.runs {
                "Stop all and quit"
            } else {
                "Quit"
            },
            true,
        ));
        out
    }
}
