use super::sessions::Sessions;
use super::trouble::CUT;
use crate::buildsdisk::BuildsDisk;
use crate::cmds::devhome::DevHome;
use crate::cmds::files::{object, Who};
use crate::cmds::releasebuild::CloudMark;
use crate::cmds::setsetting::SetSetting;
use crate::control::World as ControlWorld;
use crate::diskfull::DiskFull;
use crate::progress::Progress;
use crate::reader::items::{Listed, Priority};
use crate::reader::settings::{AutoScaleConfig, Settings};
use crate::ship::world::Real as Ship;
use crate::snapshot::Snapshot as BoardSnapshot;
use num_traits::ToPrimitive;
pub use prw_dev_reader::watchdog::autoscale::{read_cap, write_cap, CAP_FILE};
use serde_json::Value;
use std::cell::Cell;
use std::path::{Path, PathBuf};

pub const MAX_WORKERS: u32 = 8;
pub const MIN_DISK_GB: f64 = 25.0;
pub const SCALE_DOWN_DISK_GB: f64 = 20.0;
pub const SCALE_UP_LOAD_FACTOR: f64 = 2.5;
pub const HIGH_LOAD_FACTOR: f64 = 3.5;
pub const HIGH_LOAD_TICKS: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReleaseState {
    pub release_cut: bool,
    pub release_suite: bool,
    pub cloud_release: bool,
}

impl ReleaseState {
    pub fn busy(self) -> bool {
        self.release_suite || (self.release_cut && !self.cloud_release)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneInfo {
    pub id: &'static str,
    pub state: &'static str,
    pub setting: &'static str,
    pub tmux: &'static str,
}

pub const PRIORITY_LANES: [LaneInfo; 5] = [
    LaneInfo {
        id: "bugs",
        state: "bugs",
        setting: "bugs",
        tmux: "pr-watch-bugs",
    },
    LaneInfo {
        id: "tests",
        state: "testfix",
        setting: "testfix",
        tmux: "pr-watch-testfix",
    },
    LaneInfo {
        id: "app",
        state: "queue",
        setting: "runner",
        tmux: "pr-watch-queue",
    },
    LaneInfo {
        id: "tools",
        state: "tools",
        setting: "tools",
        tmux: "pr-watch-tools-runner",
    },
    LaneInfo {
        id: "refactor",
        state: "refactor",
        setting: "refactor",
        tmux: "pr-watch-refactor",
    },
];

impl LaneInfo {
    pub fn workers(&self, settings: &Settings) -> u32 {
        let own = if self.state == "queue" {
            ""
        } else {
            self.state
        };
        settings.lanes.get(own).map_or(1, |s| s.workers)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneHolds {
    pub paused: bool,
    pub stopped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneSnapshot {
    pub info: LaneInfo,
    pub running: bool,
    pub holds: LaneHolds,
    pub workers: u32,
    pub buildable_waiting: u32,
    pub urgent_waiting: u32,
    pub in_flight: u32,
    pub unread: bool,
}

impl LaneSnapshot {
    pub fn active_workers(&self) -> u32 {
        if self.running && !self.holds.paused {
            if self.buildable_waiting == 0 && self.in_flight == 0 {
                0
            } else {
                self.workers.max(self.in_flight)
            }
        } else {
            self.in_flight
        }
    }

    fn wants_more(&self, max_per_lane: u32) -> bool {
        self.running
            && !self.holds.paused
            && !self.holds.stopped
            && self.buildable_waiting >= 2
            && self.workers < self.buildable_waiting.min(max_per_lane)
    }

    fn wants_urgent(&self, max_per_lane: u32) -> bool {
        self.wants_more(max_per_lane) && self.workers < self.urgent_waiting
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub lanes: Vec<LaneSnapshot>,
    pub load_1m: f64,
    pub cores: usize,
    pub free_disk_gb: f64,
    pub builds_free_gb: Option<f64>,
    pub release_busy: bool,
    pub source_gated: bool,
    pub config: AutoScaleConfig,
}

impl Snapshot {
    pub fn effective_free_gb(&self) -> f64 {
        self.builds_free_gb
            .map_or(self.free_disk_gb, |b| b.min(self.free_disk_gb))
    }

    pub fn disk_cap_reason(&self) -> Option<String> {
        let floor = self.config.min_disk_gb;
        if self.effective_free_gb() >= floor {
            return None;
        }
        let (disk, free) = match self.builds_free_gb {
            Some(b) if b <= self.free_disk_gb => ("builds disk", b),
            _ => ("main disk", self.free_disk_gb),
        };
        let gb = free.floor().max(0.0);
        Some(format!(
            "Auto-scale held: {disk} {gb:.0} GB free (< {floor:.0} GB)"
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownReason {
    QueueDropped,
    HigherPriorityNeedsSlot,
    HighLoad,
    LowDisk,
}

impl DownReason {
    fn words(self) -> &'static str {
        match self {
            DownReason::QueueDropped => "waiting queue dropped",
            DownReason::HigherPriorityNeedsSlot => "higher-priority lane needs a slot",
            DownReason::HighLoad => "Mac load high",
            DownReason::LowDisk => "free disk low",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleAction {
    Up {
        lane: LaneInfo,
        workers: u32,
    },
    Down {
        lane: LaneInfo,
        workers: u32,
        reason: DownReason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub actions: Vec<ScaleAction>,
    pub high_load_ticks: u32,
}

pub trait ScaleWorld {
    fn enabled(&self) -> bool;
    fn snapshot(&self) -> Option<Snapshot>;
    fn set_workers(&self, lane: LaneInfo, workers: u32) -> bool;
    fn start_lane(&self, lane: LaneInfo);
    fn say(&self, line: &str);
    fn set_cap_reason(&self, reason: Option<&str>);
}

pub struct AutoScale;

impl AutoScale {
    fn priority_rank(order: &[String], id: &str) -> usize {
        order
            .iter()
            .position(|lane| lane == id)
            .or_else(|| PRIORITY_LANES.iter().position(|l| l.id == id))
            .unwrap_or(PRIORITY_LANES.len())
    }

    fn total_active(lanes: &[LaneSnapshot]) -> u32 {
        lanes.iter().map(LaneSnapshot::active_workers).sum()
    }

    fn already_changed(actions: &[ScaleAction], id: &str) -> bool {
        actions.iter().any(|a| match a {
            ScaleAction::Up { lane, .. } | ScaleAction::Down { lane, .. } => lane.id == id,
        })
    }

    pub fn decide(snap: &Snapshot, prev_high_load_ticks: u32) -> Decision {
        let cfg = &snap.config;
        let max_workers = cfg.max_workers;
        let max_per_lane = cfg.effective_max_per_lane();
        let cores = snap.cores.to_f64().unwrap_or(0.0);
        let high_load = snap.cores > 0 && snap.load_1m > cfg.scale_down_load * cores;
        let mut ticks = if high_load {
            prev_high_load_ticks.saturating_add(1)
        } else {
            0
        };
        let mut lanes = snap.lanes.clone();
        lanes.sort_by_key(|l| {
            (
                l.urgent_waiting == 0,
                Self::priority_rank(&cfg.priority_order, l.info.id),
            )
        });
        let mut actions = Vec::new();
        for lane in &mut lanes {
            if !lane.unread && lane.workers > 1 && lane.buildable_waiting < lane.workers {
                lane.workers -= 1;
                actions.push(ScaleAction::Down {
                    lane: lane.info,
                    workers: lane.workers,
                    reason: DownReason::QueueDropped,
                });
            }
        }
        if snap.effective_free_gb() < cfg.scale_down_disk_gb() {
            if let Some(lane) = lanes.iter_mut().rev().find(|l| {
                l.workers > 1
                    && l.in_flight < l.workers
                    && !Self::already_changed(&actions, l.info.id)
            }) {
                lane.workers -= 1;
                actions.push(ScaleAction::Down {
                    lane: lane.info,
                    workers: lane.workers,
                    reason: DownReason::LowDisk,
                });
            }
        }
        if ticks >= HIGH_LOAD_TICKS {
            if let Some(lane) = lanes
                .iter_mut()
                .rev()
                .find(|l| l.workers > 1 && !Self::already_changed(&actions, l.info.id))
            {
                lane.workers -= 1;
                actions.push(ScaleAction::Down {
                    lane: lane.info,
                    workers: lane.workers,
                    reason: DownReason::HighLoad,
                });
                ticks = 0;
            }
        }
        let active = Self::total_active(&lanes);
        if active > max_workers {
            if let Some(lane) = lanes
                .iter_mut()
                .rev()
                .find(|l| l.workers > 1 && !Self::already_changed(&actions, l.info.id))
            {
                lane.workers -= 1;
                actions.push(ScaleAction::Down {
                    lane: lane.info,
                    workers: lane.workers,
                    reason: DownReason::HigherPriorityNeedsSlot,
                });
            }
        } else if active == max_workers {
            let wanting = lanes
                .iter()
                .position(|l| l.wants_urgent(max_per_lane))
                .or_else(|| lanes.iter().position(|l| l.wants_more(max_per_lane)));
            if let Some(hi) = wanting {
                if let Some(lane) = lanes[hi + 1..]
                    .iter_mut()
                    .rev()
                    .find(|l| l.workers > 1 && !Self::already_changed(&actions, l.info.id))
                {
                    lane.workers -= 1;
                    actions.push(ScaleAction::Down {
                        lane: lane.info,
                        workers: lane.workers,
                        reason: DownReason::HigherPriorityNeedsSlot,
                    });
                }
            }
        }
        let can_scale_up = actions.is_empty()
            && Self::total_active(&lanes) < max_workers
            && snap.cores > 0
            && snap.load_1m < cfg.scale_up_load * cores
            && snap.effective_free_gb() >= cfg.min_disk_gb
            && !snap.release_busy
            && !snap.source_gated;
        if can_scale_up {
            let picked = lanes
                .iter()
                .position(|l| l.wants_urgent(max_per_lane))
                .or_else(|| lanes.iter().position(|l| l.wants_more(max_per_lane)));
            if let Some(idx) = picked {
                let lane = &mut lanes[idx];
                lane.workers += 1;
                actions.push(ScaleAction::Up {
                    lane: lane.info,
                    workers: lane.workers,
                });
            }
        }
        Decision {
            actions,
            high_load_ticks: ticks,
        }
    }

    pub fn tick(w: &dyn ScaleWorld, high_load_ticks: &Cell<u32>) {
        if !w.enabled() {
            high_load_ticks.set(0);
            w.set_cap_reason(None);
            return;
        }
        let Some(snap) = w.snapshot() else {
            return;
        };
        let decision = Self::decide(&snap, high_load_ticks.get());
        high_load_ticks.set(decision.high_load_ticks);
        w.set_cap_reason(snap.disk_cap_reason().as_deref());
        for action in decision.actions {
            match action {
                ScaleAction::Up { lane, workers } => {
                    if w.set_workers(lane, workers) {
                        w.start_lane(lane);
                        w.say(&format!(
                            "watchdog: auto-scale: {} workers → {workers}",
                            lane.id
                        ));
                    }
                }
                ScaleAction::Down {
                    lane,
                    workers,
                    reason,
                } => {
                    if w.set_workers(lane, workers) {
                        w.say(&format!(
                            "watchdog: auto-scale: {} workers → {workers} ({})",
                            lane.id,
                            reason.words()
                        ));
                    }
                }
            }
        }
    }

    pub fn is_source_gated(board: &Value, settings: &Settings) -> bool {
        if settings.in_use().is_api() {
            return false;
        }
        let view = BoardSnapshot::pace_of(board);
        if view.held.is_some() {
            return true;
        }
        view.line().is_some_and(|l| {
            !l.free
                && l.calendar
                    .is_some_and(|cal| l.week_used.unwrap_or(l.week) > cal)
        })
    }

    pub fn unread<T>(queue: &Listed<T>) -> bool {
        !queue.bad.is_empty()
    }

    pub fn read_load() -> (f64, usize) {
        let mut one = [0.0f64; 1];
        let got = unsafe { libc::getloadavg(one.as_mut_ptr(), 1) };
        let cores = std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get);
        let load = if got == 1 { one[0] } else { 0.0 };
        (load, cores)
    }
}

pub struct RealAutoScale<'a> {
    tools: PathBuf,
    state: PathBuf,
    builds: BuildsDisk,
    sessions: &'a dyn Sessions,
}

impl<'a> RealAutoScale<'a> {
    pub fn at(tools: &Path, sessions: &'a dyn Sessions) -> Self {
        Self {
            tools: tools.to_path_buf(),
            state: DevHome::of(tools).join("state"),
            builds: BuildsDisk::here(),
            sessions,
        }
    }

    #[must_use]
    pub fn with_builds_disk(mut self, builds: BuildsDisk) -> Self {
        self.builds = builds;
        self
    }
}

impl ScaleWorld for RealAutoScale<'_> {
    fn enabled(&self) -> bool {
        object(&self.state.join("sessions.json"))
            .get("autoScaleWorkers")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn snapshot(&self) -> Option<Snapshot> {
        let board = Progress::read(&self.tools);
        let settings = BoardSnapshot::settings_of(&board);
        let board_lanes = BoardSnapshot::lanes_of(&board);
        let holds = BoardSnapshot::holds_of(&board);
        let lanes = PRIORITY_LANES
            .iter()
            .map(|&info| {
                let workers = info.workers(&settings);
                let found = board_lanes.iter().find(|l| l.key == info.state);
                let running = found.is_some_and(|l| l.runner.as_ref().is_ok_and(|r| r.running));
                let lane_holds = LaneHolds {
                    paused: holds.by_you(info.state).is_some(),
                    stopped: holds.stops.contains_key(info.state),
                };
                let buildable_waiting = found.map_or(0, |l| {
                    u32::try_from(
                        l.queue
                            .rows
                            .iter()
                            .filter(|r| !r.building && !r.held())
                            .count(),
                    )
                    .unwrap_or(u32::MAX)
                });
                let urgent_waiting = found.map_or(0, |l| {
                    u32::try_from(
                        l.queue
                            .rows
                            .iter()
                            .filter(|r| !r.building && !r.held() && r.priority == Priority::Urgent)
                            .count(),
                    )
                    .unwrap_or(u32::MAX)
                });
                let in_flight = found.map_or(0, |l| {
                    u32::try_from(l.queue.rows.iter().filter(|r| r.building).count())
                        .unwrap_or(u32::MAX)
                });
                LaneSnapshot {
                    info,
                    running,
                    holds: lane_holds,
                    workers,
                    buildable_waiting,
                    urgent_waiting,
                    in_flight,
                    unread: found.is_some_and(|l| AutoScale::unread(&l.queue)),
                }
            })
            .collect();
        let (load_1m, cores) = AutoScale::read_load();
        let free_disk_gb = DiskFull::main_free_gb();
        let builds_free_gb = self.builds.free_gb();
        let release_busy = ReleaseState {
            release_cut: self.state.join(".ship.lock").exists() || self.sessions.has(CUT),
            release_suite: board_lanes
                .iter()
                .any(|l| l.runner.as_ref().is_ok_and(|r| r.release_suite)),
            cloud_release: CloudMark::active(&self.state),
        }
        .busy();
        let source_gated = AutoScale::is_source_gated(&board, &settings);
        Some(Snapshot {
            lanes,
            load_1m,
            cores,
            free_disk_gb,
            builds_free_gb,
            release_busy,
            source_gated,
            config: settings.auto_scale,
        })
    }

    fn set_workers(&self, lane: LaneInfo, workers: u32) -> bool {
        SetSetting::set_workers(&self.tools, lane.setting, workers).is_ok()
    }

    fn start_lane(&self, lane: LaneInfo) {
        let told = ControlWorld::main(
            &self.tools,
            &[format!("start-{}", lane.state)],
            Who::Autoscale,
        );
        if told.code != 0 {
            self.say(&format!(
                "autoscale: start-{} ended with {}",
                lane.state, told.code
            ));
        }
    }

    fn say(&self, line: &str) {
        Ship::line_out(&self.tools, "", line, true);
    }

    fn set_cap_reason(&self, reason: Option<&str>) {
        write_cap(&self.state, reason);
    }
}
