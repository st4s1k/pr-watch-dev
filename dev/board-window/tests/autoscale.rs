use crate::common::Tools;
use prw_dev::buildsdisk::BuildsDisk;
use prw_dev::cmds::setsetting::SetSetting;
use prw_dev::reader::items::Listed;
use prw_dev::reader::settings::{self, auto_scale_warnings, AutoScaleConfig};
use prw_dev::reader::{Kept, Moment};
use prw_dev::snapshot::Snapshot as BoardSnapshot;
use prw_dev::watchdog::autoscale::{
    read_cap, AutoScale, DownReason, LaneHolds, LaneInfo, LaneSnapshot, RealAutoScale,
    ReleaseState, ScaleAction, ScaleWorld, Snapshot, CAP_FILE, PRIORITY_LANES,
};
use prw_dev::watchdog::pressure::{PressureWorld, RealPressure};
use prw_dev::watchdog::sessions::Sessions;
use prw_dev::watchdog::trouble::CUT;
use serde_json::json;
use std::cell::{Cell, RefCell};

fn lane_info(id: &str) -> LaneInfo {
    PRIORITY_LANES.iter().copied().find(|l| l.id == id).unwrap()
}

fn idle_lane(id: &str) -> LaneSnapshot {
    LaneSnapshot {
        info: lane_info(id),
        running: true,
        holds: LaneHolds::default(),
        workers: 1,
        buildable_waiting: 0,
        urgent_waiting: 0,
        in_flight: 0,
        unread: false,
    }
}

fn base_snapshot(lanes: Vec<LaneSnapshot>) -> Snapshot {
    Snapshot {
        lanes,
        load_1m: 2.0,
        cores: 8,
        free_disk_gb: 50.0,
        builds_free_gb: Some(50.0),
        release_busy: false,
        source_gated: false,
        config: AutoScaleConfig::default(),
    }
}

#[test]
fn set_setting_auto_scale_workers_and_settings_read() {
    let t = Tools::new("autoscale-set");
    let home = t.path().join("home");
    let read = || {
        settings::read(
            &mut Kept::default(),
            &t.path().join("state"),
            &t.path().join("sessions"),
            &home,
        )
    };
    assert!(!read().auto_scale_workers);

    SetSetting::run(t.path(), &["autoScaleWorkers".into(), "true".into()], false).unwrap();
    assert!(read().auto_scale_workers);

    SetSetting::run(
        t.path(),
        &["autoScaleWorkers".into(), "false".into()],
        false,
    )
    .unwrap();
    assert!(!read().auto_scale_workers);

    assert!(SetSetting::run(
        t.path(),
        &["autoScaleWorkers".into(), "maybe".into()],
        false
    )
    .is_err());

    SetSetting::run(t.path(), &["autoScaleWorkers".into(), "true".into()], false).unwrap();
    assert!(read().auto_scale_workers);
    SetSetting::run(
        t.path(),
        &["bugs".into(), "workers".into(), "2".into()],
        false,
    )
    .unwrap();
    assert!(!read().auto_scale_workers);
}

#[test]
fn a_lane_whose_queue_could_not_be_read_keeps_its_workers() {
    let lane = LaneSnapshot {
        workers: 3,
        buildable_waiting: 0,
        unread: true,
        ..idle_lane("bugs")
    };
    let decision = AutoScale::decide(&base_snapshot(vec![lane]), 0);
    assert_eq!(decision.actions, []);
}

#[test]
fn a_lane_whose_queue_was_read_and_is_empty_loses_one_worker() {
    let lane = LaneSnapshot {
        workers: 3,
        buildable_waiting: 0,
        unread: false,
        ..idle_lane("bugs")
    };
    let decision = AutoScale::decide(&base_snapshot(vec![lane]), 0);
    assert_eq!(
        decision.actions,
        [ScaleAction::Down {
            lane: lane_info("bugs"),
            workers: 2,
            reason: DownReason::QueueDropped,
        }]
    );
}

#[test]
fn a_queue_is_unread_only_when_its_read_has_a_bad_line() {
    let read = |rows: &[&str], bad: &[&str]| {
        AutoScale::unread(&Listed {
            rows: rows.iter().map(ToString::to_string).collect::<Vec<_>>(),
            bad: bad.iter().map(ToString::to_string).collect(),
            excluded: 0,
        })
    };
    assert!(read(&[], &["bugs: cannot list: Permission denied"]));
    assert!(read(&["an item"], &["bugs/b.json: cannot read the file"]));
    assert!(!read(&["an item"], &[]));
    assert!(!read(&[], &[]));
}

#[test]
fn the_snapshot_says_which_lane_has_a_queue_folder_it_could_not_list() {
    let t = Tools::new("autoscale-unread-folder");
    t.file("queue/bugs", "a file where the folder would be");
    t.item("tools", "one", json!({}));
    let sessions = NoSessions;
    let snap = RealAutoScale::at(t.path(), &sessions).snapshot().unwrap();
    let seen: Vec<(&str, u32, bool)> = snap
        .lanes
        .iter()
        .map(|l| (l.info.id, l.buildable_waiting, l.unread))
        .collect();
    assert_eq!(
        seen,
        [
            ("bugs", 0, true),
            ("tests", 0, false),
            ("app", 0, false),
            ("tools", 1, false),
            ("refactor", 0, false),
        ]
    );
}

#[test]
fn scale_up_borrows_from_idle_lanes_up_to_cap_of_eight() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.buildable_waiting = 10;
    tools.in_flight = 1;

    let mut snap = base_snapshot(lanes.clone());
    snap.config.max_per_lane = 8;
    for expected in 2..=8 {
        snap.lanes = lanes.clone();
        let decision = AutoScale::decide(&snap, 0);
        assert_eq!(
            decision.actions,
            vec![ScaleAction::Up {
                lane: lane_info("tools"),
                workers: expected,
            }]
        );
        lanes
            .iter_mut()
            .find(|l| l.info.id == "tools")
            .unwrap()
            .workers = expected;
    }

    snap.lanes = lanes;
    let capped = AutoScale::decide(&snap, 0);
    assert_eq!(capped.actions, []);
}

#[test]
fn five_active_lanes_scale_busy_lane_up_to_cap_of_eight() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES
        .iter()
        .map(|l| LaneSnapshot {
            buildable_waiting: 1,
            in_flight: 1,
            ..idle_lane(l.id)
        })
        .collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.buildable_waiting = 12;

    for expected in [2, 3, 4] {
        let decision = AutoScale::decide(&base_snapshot(lanes.clone()), 0);
        assert_eq!(
            decision.actions,
            vec![ScaleAction::Up {
                lane: lane_info("tools"),
                workers: expected,
            }]
        );
        lanes
            .iter_mut()
            .find(|l| l.info.id == "tools")
            .unwrap()
            .workers = expected;
    }

    let capped = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(capped.actions, []);
}

#[test]
fn scale_up_stops_at_buildable_waiting_count() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.buildable_waiting = 2;
    tools.workers = 1;

    let first = AutoScale::decide(&base_snapshot(lanes.clone()), 0);
    assert_eq!(
        first.actions,
        vec![ScaleAction::Up {
            lane: lane_info("tools"),
            workers: 2,
        }]
    );

    lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap()
        .workers = 2;
    let second = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(second.actions, []);
}

#[test]
fn eight_worker_cap_across_multiple_active_lanes() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    for (id, workers, waiting, in_flight) in
        [("bugs", 2, 2, 2), ("app", 2, 2, 2), ("tools", 4, 6, 4)]
    {
        let l = lanes.iter_mut().find(|l| l.info.id == id).unwrap();
        l.workers = workers;
        l.buildable_waiting = waiting;
        l.in_flight = in_flight;
    }
    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(decision.actions, []);
}

#[test]
fn load_disk_release_and_gate_guards_block_scale_up() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap()
        .buildable_waiting = 4;

    let mut high_load = base_snapshot(lanes.clone());
    high_load.load_1m = 20.0;
    assert_eq!(AutoScale::decide(&high_load, 0).actions, []);

    let mut low_disk = base_snapshot(lanes.clone());
    low_disk.free_disk_gb = 14.9;
    assert_eq!(AutoScale::decide(&low_disk, 0).actions, []);

    let mut release = base_snapshot(lanes.clone());
    release.release_busy = true;
    assert_eq!(AutoScale::decide(&release, 0).actions, []);

    let mut gated = base_snapshot(lanes);
    gated.source_gated = true;
    assert_eq!(AutoScale::decide(&gated, 0).actions, []);
}

#[test]
fn normal_cargo_load_allows_scale_up_and_does_not_thrash_down() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.buildable_waiting = 4;

    let mut normal = base_snapshot(lanes.clone());
    normal.cores = 10;
    normal.load_1m = 18.0;
    let up = AutoScale::decide(&normal, 1);
    assert_eq!(
        up.actions,
        vec![ScaleAction::Up {
            lane: lane_info("tools"),
            workers: 2,
        }]
    );
    assert_eq!(up.high_load_ticks, 0);

    let mut at_limit = normal.clone();
    at_limit.load_1m = 25.0;
    let blocked = AutoScale::decide(&at_limit, 0);
    assert_eq!(blocked.actions, []);
    assert_eq!(blocked.high_load_ticks, 0);

    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 3;
    tools.in_flight = 3;
    let mut steady = base_snapshot(lanes);
    steady.cores = 10;
    steady.load_1m = 18.0;
    let kept = AutoScale::decide(&steady, 2);
    assert_eq!(kept.actions, []);
    assert_eq!(kept.high_load_ticks, 0);
}

#[test]
fn scale_down_when_queue_drops_below_workers() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 2;

    let decision = AutoScale::decide(&base_snapshot(lanes.clone()), 0);
    assert_eq!(
        decision.actions,
        vec![ScaleAction::Down {
            lane: lane_info("tools"),
            workers: 2,
            reason: DownReason::QueueDropped,
        }]
    );

    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 1;
    tools.buildable_waiting = 0;
    assert_eq!(AutoScale::decide(&base_snapshot(lanes), 0).actions, []);
}

#[test]
fn scale_down_when_higher_priority_lane_wakes_under_cap() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 8;
    tools.buildable_waiting = 8;
    tools.in_flight = 8;
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.workers = 1;
    bugs.buildable_waiting = 1;

    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(
        decision.actions,
        vec![ScaleAction::Down {
            lane: lane_info("tools"),
            workers: 7,
            reason: DownReason::HigherPriorityNeedsSlot,
        }]
    );
}

#[test]
fn scale_down_high_load_hysteresis_requires_three_consecutive_ticks() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 4;
    tools.in_flight = 3;

    let mut hot = base_snapshot(lanes.clone());
    hot.cores = 10;
    hot.load_1m = 35.1;

    let tick1 = AutoScale::decide(&hot, 0);
    assert_eq!(tick1.actions, []);
    assert_eq!(tick1.high_load_ticks, 1);

    let tick2 = AutoScale::decide(&hot, tick1.high_load_ticks);
    assert_eq!(tick2.actions, []);
    assert_eq!(tick2.high_load_ticks, 2);

    let cool = base_snapshot(lanes);
    let reset = AutoScale::decide(&cool, tick2.high_load_ticks);
    assert_eq!(reset.high_load_ticks, 0);

    let t1 = AutoScale::decide(&hot, 0);
    assert_eq!(t1.actions, []);
    assert_eq!(t1.high_load_ticks, 1);
    let t2 = AutoScale::decide(&hot, t1.high_load_ticks);
    assert_eq!(t2.actions, []);
    assert_eq!(t2.high_load_ticks, 2);
    let t3 = AutoScale::decide(&hot, t2.high_load_ticks);
    assert_eq!(
        t3.actions,
        vec![ScaleAction::Down {
            lane: lane_info("tools"),
            workers: 2,
            reason: DownReason::HighLoad,
        }]
    );
    assert_eq!(t3.high_load_ticks, 0);
}

struct FakeScaleWorld {
    enabled: bool,
    snap: Snapshot,
    set_calls: RefCell<Vec<(&'static str, u32)>>,
    started: RefCell<Vec<&'static str>>,
    said: RefCell<Vec<String>>,
    cap: RefCell<Option<String>>,
}

impl FakeScaleWorld {
    fn new(enabled: bool, snap: Snapshot) -> Self {
        Self {
            enabled,
            snap,
            set_calls: RefCell::new(vec![]),
            started: RefCell::new(vec![]),
            said: RefCell::new(vec![]),
            cap: RefCell::new(None),
        }
    }
}

impl ScaleWorld for FakeScaleWorld {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn snapshot(&self) -> Option<Snapshot> {
        Some(self.snap.clone())
    }

    fn set_workers(&self, lane: LaneInfo, workers: u32) -> bool {
        self.set_calls.borrow_mut().push((lane.id, workers));
        true
    }

    fn start_lane(&self, lane: LaneInfo) {
        self.started.borrow_mut().push(lane.state);
    }

    fn say(&self, line: &str) {
        self.said.borrow_mut().push(line.to_string());
    }

    fn set_cap_reason(&self, reason: Option<&str>) {
        *self.cap.borrow_mut() = reason.map(ToString::to_string);
    }
}

#[test]
fn tick_starts_lane_on_scale_up_and_only_sets_workers_on_scale_down() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap()
        .buildable_waiting = 3;
    let world = FakeScaleWorld::new(true, base_snapshot(lanes.clone()));
    let ticks = Cell::new(0);
    AutoScale::tick(&world, &ticks);
    assert_eq!(*world.set_calls.borrow(), vec![("tools", 2)]);
    assert_eq!(*world.started.borrow(), vec!["tools"]);

    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 1;
    let down_world = FakeScaleWorld::new(true, base_snapshot(lanes));
    AutoScale::tick(&down_world, &ticks);
    assert_eq!(*down_world.set_calls.borrow(), vec![("tools", 2)]);
    assert_eq!(*down_world.started.borrow(), Vec::<&str>::new());
}

#[test]
fn a_switched_off_auto_scale_sets_no_workers_and_forgets_its_high_load_count() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap()
        .buildable_waiting = 3;
    let world = FakeScaleWorld::new(false, base_snapshot(lanes));
    let ticks = Cell::new(1);
    AutoScale::tick(&world, &ticks);
    assert_eq!(*world.set_calls.borrow(), Vec::<(&str, u32)>::new());
    assert_eq!(*world.started.borrow(), Vec::<&str>::new());
    assert_eq!(ticks.get(), 0);
}

struct NoSessions;

impl Sessions for NoSessions {
    fn session(&self, _: &str, _: &str) -> prw_dev::session::End {
        unreachable!()
    }
    fn has(&self, _: &str) -> bool {
        false
    }
    fn start(&self, _: &str, _: &str) {}
    fn kill(&self, _: &str) {}
    fn start_runner(&self, _: &str, _: &str) {}
    fn start_loop(&self, _: &str) {}
    fn running(&self, _: &str) -> bool {
        false
    }
    fn end(&self, _: &str) {}
    fn panes(&self) -> Vec<(String, String)> {
        vec![]
    }
}

#[test]
fn watchdog_set_workers_keeps_auto_scale_enabled() {
    let t = Tools::new("autoscale-watchdog-workers");
    let home = t.path().join("home");
    let read = || {
        settings::read(
            &mut Kept::default(),
            &t.path().join("state"),
            &t.path().join("sessions"),
            &home,
        )
    };
    SetSetting::run(t.path(), &["autoScaleWorkers".into(), "true".into()], false).unwrap();
    assert!(read().auto_scale_workers);

    let sessions = NoSessions;
    let bugs = lane_info("bugs");
    assert!(RealAutoScale::at(t.path(), &sessions).set_workers(bugs, 3));
    let after_scale = read();
    assert!(after_scale.auto_scale_workers);
    assert_eq!(bugs.workers(&after_scale), 3);

    RealPressure::at(t.path()).set_workers(bugs, 1).unwrap();
    let after_pressure = read();
    assert!(after_pressure.auto_scale_workers);
    assert_eq!(bugs.workers(&after_pressure), 1);

    let log = std::fs::read_to_string(t.path().join("state/queue.log")).unwrap_or_default();
    assert!(!log.contains("auto-scale workers: on → off"), "{log}");
}

#[test]
fn manual_set_workers_logs_auto_scale_off_only_when_flipped() {
    let t = Tools::new("autoscale-manual-log");
    let home = t.path().join("home");
    let read = || {
        settings::read(
            &mut Kept::default(),
            &t.path().join("state"),
            &t.path().join("sessions"),
            &home,
        )
    };
    SetSetting::run(t.path(), &["autoScaleWorkers".into(), "true".into()], false).unwrap();

    SetSetting::run(
        t.path(),
        &["bugs".into(), "workers".into(), "2".into()],
        false,
    )
    .unwrap();
    assert!(!read().auto_scale_workers);
    let log = std::fs::read_to_string(t.path().join("state/queue.log")).unwrap_or_default();
    assert_eq!(
        log.matches("setting: auto-scale workers: on → off").count(),
        1,
        "{log}"
    );

    SetSetting::run(
        t.path(),
        &["bugs".into(), "workers".into(), "3".into()],
        false,
    )
    .unwrap();
    let log = std::fs::read_to_string(t.path().join("state/queue.log")).unwrap_or_default();
    assert_eq!(
        log.matches("setting: auto-scale workers: on → off").count(),
        1,
        "{log}"
    );
}

#[test]
fn a_stopped_lane_gets_no_scale_up() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.holds.stopped = true;
    bugs.buildable_waiting = 5;

    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(decision.actions, []);
}

#[test]
fn scale_up_goes_to_running_lower_lane_when_higher_lane_is_stopped() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.holds.stopped = true;
    bugs.buildable_waiting = 5;
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.buildable_waiting = 5;

    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(
        decision.actions,
        vec![ScaleAction::Up {
            lane: lane_info("tools"),
            workers: 2,
        }]
    );
}

#[test]
fn a_stopped_higher_lane_takes_no_worker_from_a_lower_lane() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.holds.stopped = true;
    bugs.workers = 1;
    bugs.buildable_waiting = 5;
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 3;
    tools.in_flight = 3;

    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(decision.actions, []);
}

#[test]
fn the_snapshot_marks_only_the_stopped_lane_from_holds() {
    let t = Tools::new("autoscale-stopped-from-holds");
    t.file(
        "state/holds.json",
        r#"{"stopped": {"tests": {"at": "x", "why": "", "by": "you"}}}"#,
    );
    let sessions = NoSessions;
    let snap = RealAutoScale::at(t.path(), &sessions).snapshot().unwrap();
    let seen: Vec<(&str, bool)> = snap
        .lanes
        .iter()
        .map(|l| (l.info.id, l.holds.stopped))
        .collect();
    assert_eq!(
        seen,
        [
            ("bugs", false),
            ("tests", true),
            ("app", false),
            ("tools", false),
            ("refactor", false),
        ]
    );
}

struct WithCutSessions;

impl Sessions for WithCutSessions {
    fn session(&self, _: &str, _: &str) -> prw_dev::session::End {
        unreachable!()
    }
    fn has(&self, name: &str) -> bool {
        name == CUT
    }
    fn start(&self, _: &str, _: &str) {}
    fn kill(&self, _: &str) {}
    fn start_runner(&self, _: &str, _: &str) {}
    fn start_loop(&self, _: &str) {}
    fn running(&self, _: &str) -> bool {
        false
    }
    fn end(&self, _: &str) {}
    fn panes(&self) -> Vec<(String, String)> {
        vec![]
    }
}

#[test]
fn cloud_release_marker_keeps_release_busy_false_while_local_release_blocks() {
    let t = Tools::new("autoscale-release-cloud");
    let no_sessions = NoSessions;
    let cut_sessions = WithCutSessions;

    assert!(
        !RealAutoScale::at(t.path(), &no_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );

    t.file("state/.ship.lock", "");
    assert!(
        RealAutoScale::at(t.path(), &no_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );
    assert!(
        RealAutoScale::at(t.path(), &cut_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );

    t.file("state/.release-cloud", &std::process::id().to_string());
    assert!(
        !RealAutoScale::at(t.path(), &no_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );
    assert!(
        !RealAutoScale::at(t.path(), &cut_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );

    let mut exited = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let dead_pid = exited.id();
    let _ = exited.wait();
    t.file("state/.release-cloud", &dead_pid.to_string());
    assert!(
        RealAutoScale::at(t.path(), &no_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );
    assert!(
        RealAutoScale::at(t.path(), &cut_sessions)
            .snapshot()
            .unwrap()
            .release_busy
    );
}

#[test]
fn local_release_suite_blocks_scale_up_even_with_cloud_release_marker() {
    assert!(ReleaseState {
        release_cut: true,
        release_suite: true,
        cloud_release: true,
    }
    .busy());
    assert!(!ReleaseState {
        release_cut: true,
        release_suite: false,
        cloud_release: true,
    }
    .busy());
}

#[test]
fn scale_up_blocked_when_main_disk_below_25gb() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap()
        .buildable_waiting = 4;

    let mut low_main = base_snapshot(lanes.clone());
    low_main.free_disk_gb = 24.9;
    low_main.builds_free_gb = Some(50.0);
    assert_eq!(AutoScale::decide(&low_main, 0).actions, []);

    let mut low_builds = base_snapshot(lanes.clone());
    low_builds.free_disk_gb = 50.0;
    low_builds.builds_free_gb = Some(24.9);
    assert_eq!(AutoScale::decide(&low_builds, 0).actions, []);

    let mut very_low_builds = base_snapshot(lanes.clone());
    very_low_builds.free_disk_gb = 50.0;
    very_low_builds.builds_free_gb = Some(19.0);
    assert_eq!(AutoScale::decide(&very_low_builds, 0).actions, []);

    let mut both_ok = base_snapshot(lanes.clone());
    both_ok.free_disk_gb = 25.0;
    both_ok.builds_free_gb = Some(25.0);
    assert_eq!(
        AutoScale::decide(&both_ok, 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("tools"),
            workers: 2,
        }]
    );

    let mut unmounted_ok = base_snapshot(lanes);
    unmounted_ok.free_disk_gb = 25.0;
    unmounted_ok.builds_free_gb = None;
    assert_eq!(
        AutoScale::decide(&unmounted_ok, 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("tools"),
            workers: 2,
        }]
    );
}

#[test]
fn scale_down_idle_extra_worker_below_20gb_on_main_or_builds_disk() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.workers = 3;
    bugs.buildable_waiting = 4;
    bugs.in_flight = 2;
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 4;
    tools.in_flight = 2;

    let mut low_main = base_snapshot(lanes.clone());
    low_main.free_disk_gb = 19.9;
    low_main.builds_free_gb = Some(50.0);
    assert_eq!(
        AutoScale::decide(&low_main, 0).actions,
        vec![ScaleAction::Down {
            lane: lane_info("tools"),
            workers: 2,
            reason: DownReason::LowDisk,
        }]
    );

    let mut low_builds = base_snapshot(lanes);
    low_builds.free_disk_gb = 50.0;
    low_builds.builds_free_gb = Some(18.5);
    assert_eq!(
        AutoScale::decide(&low_builds, 0).actions,
        vec![ScaleAction::Down {
            lane: lane_info("tools"),
            workers: 2,
            reason: DownReason::LowDisk,
        }]
    );
}

#[test]
fn low_disk_scale_down_respects_hysteresis_floor_and_busy_workers() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 4;
    tools.in_flight = 1;

    let mut band = base_snapshot(lanes.clone());
    band.free_disk_gb = 20.0;
    band.builds_free_gb = Some(22.0);
    assert_eq!(AutoScale::decide(&band, 0).actions, []);

    let mut busy_lanes = lanes.clone();
    let busy_tools = busy_lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap();
    busy_tools.in_flight = 3;
    let mut low_busy = base_snapshot(busy_lanes);
    low_busy.builds_free_gb = Some(15.0);
    assert_eq!(AutoScale::decide(&low_busy, 0).actions, []);

    let single_lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let mut low_single = base_snapshot(single_lanes);
    low_single.free_disk_gb = 10.0;
    low_single.builds_free_gb = Some(10.0);
    assert_eq!(AutoScale::decide(&low_single, 0).actions, []);
}

#[test]
fn real_snapshot_reads_builds_disk_and_urgent_waiting() {
    let t = Tools::new("autoscale-real-disk-urgent");
    t.item("tools", "u1", json!({ "priority": "urgent" }));
    t.item("tools", "u2", json!({ "priority": "urgent" }));
    t.item("tools", "m1", json!({ "priority": "medium" }));
    let sessions = NoSessions;
    let unmounted = BuildsDisk::here().with_volume(t.path().join("not-a-mount"));
    let snap = RealAutoScale::at(t.path(), &sessions)
        .with_builds_disk(unmounted)
        .snapshot()
        .unwrap();
    assert!(snap.builds_free_gb.is_none());
    assert!(snap.free_disk_gb >= 0.0);
    let tools = snap.lanes.iter().find(|l| l.info.id == "tools").unwrap();
    assert_eq!(tools.buildable_waiting, 3);
    assert_eq!(tools.urgent_waiting, 2);

    let live = BuildsDisk::here();
    let live_snap = RealAutoScale::at(t.path(), &sessions).snapshot().unwrap();
    assert_eq!(live_snap.builds_free_gb.is_some(), live.mounted());

    let dev_disk = BuildsDisk::here().with_volume("/dev");
    if dev_disk.mounted() {
        let dev_snap = RealAutoScale::at(t.path(), &sessions)
            .with_builds_disk(dev_disk)
            .snapshot()
            .unwrap();
        assert!(dev_snap.builds_free_gb.is_some());
    }
}

#[test]
fn tick_records_and_clears_disk_cap_reason_and_board_renders_it() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    lanes
        .iter_mut()
        .find(|l| l.info.id == "tools")
        .unwrap()
        .buildable_waiting = 4;

    let mut held_builds = base_snapshot(lanes.clone());
    held_builds.free_disk_gb = 40.0;
    held_builds.builds_free_gb = Some(18.6);
    let world = FakeScaleWorld::new(true, held_builds);
    let ticks = Cell::new(0);
    AutoScale::tick(&world, &ticks);
    assert_eq!(
        world.cap.borrow().as_deref(),
        Some("Auto-scale held: builds disk 18 GB free (< 25 GB)")
    );

    let mut held_main = base_snapshot(lanes.clone());
    held_main.free_disk_gb = 24.9;
    held_main.builds_free_gb = Some(40.0);
    let main_world = FakeScaleWorld::new(true, held_main);
    AutoScale::tick(&main_world, &ticks);
    assert_eq!(
        main_world.cap.borrow().as_deref(),
        Some("Auto-scale held: main disk 24 GB free (< 25 GB)")
    );

    let ok_world = FakeScaleWorld::new(true, base_snapshot(lanes.clone()));
    *ok_world.cap.borrow_mut() = Some("old".into());
    AutoScale::tick(&ok_world, &ticks);
    assert_eq!(*ok_world.cap.borrow(), None);

    let mut off_snap = base_snapshot(lanes);
    off_snap.free_disk_gb = 10.0;
    let off_world = FakeScaleWorld::new(false, off_snap);
    *off_world.cap.borrow_mut() = Some("old".into());
    AutoScale::tick(&off_world, &ticks);
    assert_eq!(*off_world.cap.borrow(), None);

    let t = Tools::new("autoscale-cap-file");
    let state = t.path().join("state");
    let sessions = NoSessions;
    let real = RealAutoScale::at(t.path(), &sessions);
    real.set_cap_reason(Some("Auto-scale held: builds disk 18 GB free (< 25 GB)"));
    let raw = std::fs::read_to_string(state.join(CAP_FILE)).unwrap();
    assert_eq!(
        read_cap(&raw).as_deref(),
        Some("Auto-scale held: builds disk 18 GB free (< 25 GB)")
    );
    let mut kept = Kept::default();
    let mut board = json!({});
    Moment::now(t.path()).overlay(&mut kept, &mut board);
    let snap = BoardSnapshot::of(&board);
    assert_eq!(
        snap.auto_scale_cap.as_deref(),
        Some("Auto-scale held: builds disk 18 GB free (< 25 GB)")
    );
    let mut other = snap.clone();
    other.auto_scale_cap = None;
    assert!(!snap.same(&other));

    real.set_cap_reason(None);
    assert!(!state.join(CAP_FILE).exists());
}

#[test]
fn urgent_lane_scales_up_ahead_of_higher_ranked_non_urgent_lane() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.buildable_waiting = 10;
    bugs.urgent_waiting = 0;
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.buildable_waiting = 5;
    tools.urgent_waiting = 3;

    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(
        decision.actions,
        vec![ScaleAction::Up {
            lane: lane_info("tools"),
            workers: 2,
        }]
    );
}

#[test]
fn high_load_trims_non_urgent_lane_before_urgent_lane() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.workers = 3;
    bugs.buildable_waiting = 5;
    bugs.urgent_waiting = 0;
    bugs.in_flight = 3;
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 3;
    tools.buildable_waiting = 5;
    tools.urgent_waiting = 2;
    tools.in_flight = 3;

    let mut hot = base_snapshot(lanes);
    hot.cores = 10;
    hot.load_1m = 36.0;
    let decision = AutoScale::decide(&hot, 2);
    assert_eq!(
        decision.actions,
        vec![ScaleAction::Down {
            lane: lane_info("bugs"),
            workers: 2,
            reason: DownReason::HighLoad,
        }]
    );
}

#[test]
fn urgent_lower_ranked_lane_takes_slot_from_non_urgent_higher_lane_at_cap() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let bugs = lanes.iter_mut().find(|l| l.info.id == "bugs").unwrap();
    bugs.workers = 7;
    bugs.buildable_waiting = 10;
    bugs.urgent_waiting = 0;
    bugs.in_flight = 7;
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 1;
    tools.buildable_waiting = 4;
    tools.urgent_waiting = 3;
    tools.in_flight = 1;

    let decision = AutoScale::decide(&base_snapshot(lanes), 0);
    assert_eq!(
        decision.actions,
        vec![ScaleAction::Down {
            lane: lane_info("bugs"),
            workers: 6,
            reason: DownReason::HigherPriorityNeedsSlot,
        }]
    );
}

#[test]
fn priority_lanes_tiebreaker_preserved_when_both_or_neither_urgent() {
    let mut both: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    for id in ["bugs", "tools"] {
        let lane = both.iter_mut().find(|l| l.info.id == id).unwrap();
        lane.buildable_waiting = 5;
        lane.urgent_waiting = 3;
    }
    assert_eq!(
        AutoScale::decide(&base_snapshot(both), 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("bugs"),
            workers: 2,
        }]
    );

    let mut neither: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    for id in ["bugs", "tools"] {
        let lane = neither.iter_mut().find(|l| l.info.id == id).unwrap();
        lane.buildable_waiting = 5;
        lane.urgent_waiting = 0;
    }
    assert_eq!(
        AutoScale::decide(&base_snapshot(neither), 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("bugs"),
            workers: 2,
        }]
    );
}

#[test]
fn unserved_urgent_lane_scales_before_served_urgent_lanes_non_urgent_items() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    let tools = lanes.iter_mut().find(|l| l.info.id == "tools").unwrap();
    tools.workers = 2;
    tools.buildable_waiting = 6;
    tools.urgent_waiting = 2;
    tools.in_flight = 2;
    let refactor = lanes.iter_mut().find(|l| l.info.id == "refactor").unwrap();
    refactor.workers = 1;
    refactor.buildable_waiting = 4;
    refactor.urgent_waiting = 3;
    refactor.in_flight = 1;

    assert_eq!(
        AutoScale::decide(&base_snapshot(lanes), 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("refactor"),
            workers: 2,
        }]
    );
}

#[test]
fn auto_scale_config_bounds_validation_and_set_setting_allow_contradictory_pairs() {
    let t = Tools::new("autoscale-config-set");
    let home = t.path().join("home");
    let read = || {
        settings::read(
            &mut Kept::default(),
            &t.path().join("state"),
            &t.path().join("sessions"),
            &home,
        )
    };
    assert_eq!(read().auto_scale, AutoScaleConfig::default());

    for bad in [
        &["autoScale", "maxWorkers", "0"][..],
        &["autoScale", "maxWorkers", "17"][..],
        &["autoScale", "maxPerLane", "9"][..],
        &["autoScale", "scaleUpLoad", "0.4"][..],
        &["autoScale", "scaleDownLoad", "12.5"][..],
        &["autoScale", "minDiskGb", "4.0"][..],
        &["autoScale", "priorityOrder", "bugs,tests,app"][..],
        &["autoScale", "priorityOrder", "bugs,bugs,app,tools,refactor"][..],
    ] {
        let args: Vec<String> = bad.iter().map(|s| (*s).into()).collect();
        assert!(SetSetting::run(t.path(), &args, false).is_err(), "{bad:?}");
    }

    SetSetting::run(
        t.path(),
        &["autoScale".into(), "maxWorkers".into(), "3".into()],
        false,
    )
    .unwrap();
    SetSetting::run(
        t.path(),
        &["autoScale".into(), "maxPerLane".into(), "6".into()],
        false,
    )
    .unwrap();
    SetSetting::run(
        t.path(),
        &["autoScale".into(), "scaleUpLoad".into(), "4.0".into()],
        false,
    )
    .unwrap();
    SetSetting::run(
        t.path(),
        &["autoScale".into(), "scaleDownLoad".into(), "3.0".into()],
        false,
    )
    .unwrap();
    SetSetting::run(
        t.path(),
        &["autoScale".into(), "minDiskGb".into(), "8".into()],
        false,
    )
    .unwrap();
    SetSetting::run(
        t.path(),
        &[
            "autoScale".into(),
            "priorityOrder".into(),
            "refactor,tools,app,tests,bugs".into(),
        ],
        false,
    )
    .unwrap();

    let cfg = read().auto_scale;
    assert_eq!(cfg.max_workers, 3);
    assert_eq!(cfg.max_per_lane, 6);
    assert_eq!(cfg.effective_max_per_lane(), 3);
    assert!((cfg.scale_up_load - 4.0).abs() < f64::EPSILON);
    assert!((cfg.scale_down_load - 3.0).abs() < f64::EPSILON);
    assert!((cfg.min_disk_gb - 8.0).abs() < f64::EPSILON);
    assert_eq!(
        cfg.priority_order,
        vec!["refactor", "tools", "app", "tests", "bugs"]
    );
}

#[test]
fn auto_scale_warnings_cover_all_six_conditions_and_clean_defaults_are_empty() {
    assert_eq!(
        auto_scale_warnings(&AutoScaleConfig::default(), true, 10),
        Vec::<String>::new()
    );

    let thrash = AutoScaleConfig {
        scale_up_load: 3.0,
        scale_down_load: 3.2,
        ..AutoScaleConfig::default()
    };
    assert_eq!(auto_scale_warnings(&thrash, true, 10).len(), 1);

    let low_up = AutoScaleConfig {
        scale_up_load: 1.0,
        scale_down_load: 3.5,
        ..AutoScaleConfig::default()
    };
    assert_eq!(auto_scale_warnings(&low_up, true, 10).len(), 1);

    let over_cores = AutoScaleConfig {
        max_workers: 12,
        ..AutoScaleConfig::default()
    };
    assert_eq!(auto_scale_warnings(&over_cores, true, 8).len(), 1);

    let per_lane_over_total = AutoScaleConfig {
        max_workers: 3,
        max_per_lane: 5,
        ..AutoScaleConfig::default()
    };
    assert_eq!(auto_scale_warnings(&per_lane_over_total, true, 8).len(), 1);

    let low_disk = AutoScaleConfig {
        min_disk_gb: 8.0,
        ..AutoScaleConfig::default()
    };
    assert_eq!(auto_scale_warnings(&low_disk, true, 10).len(), 1);

    let capped_at_one = AutoScaleConfig {
        max_workers: 4,
        max_per_lane: 1,
        ..AutoScaleConfig::default()
    };
    assert_eq!(auto_scale_warnings(&capped_at_one, true, 10).len(), 1);
    assert_eq!(
        auto_scale_warnings(&capped_at_one, false, 10),
        Vec::<String>::new()
    );
}

#[test]
fn watchdog_autoscale_honors_custom_thresholds_and_priority_order() {
    let mut lanes: Vec<LaneSnapshot> = PRIORITY_LANES.iter().map(|l| idle_lane(l.id)).collect();
    for id in ["bugs", "refactor"] {
        let l = lanes.iter_mut().find(|l| l.info.id == id).unwrap();
        l.buildable_waiting = 6;
    }

    let mut snap = base_snapshot(lanes.clone());
    snap.config = AutoScaleConfig {
        max_workers: 6,
        max_per_lane: 2,
        scale_up_load: 1.5,
        scale_down_load: 2.5,
        min_disk_gb: 40.0,
        priority_order: vec![
            "refactor".into(),
            "tools".into(),
            "app".into(),
            "tests".into(),
            "bugs".into(),
        ],
    };
    snap.free_disk_gb = 39.0;
    assert_eq!(AutoScale::decide(&snap, 0).actions, []);
    assert!(snap.disk_cap_reason().unwrap().contains("< 40 GB"));

    snap.free_disk_gb = 60.0;
    snap.builds_free_gb = Some(60.0);
    assert_eq!(
        AutoScale::decide(&snap, 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("refactor"),
            workers: 2,
        }]
    );

    snap.lanes
        .iter_mut()
        .find(|l| l.info.id == "refactor")
        .unwrap()
        .workers = 2;
    assert_eq!(
        AutoScale::decide(&snap, 0).actions,
        vec![ScaleAction::Up {
            lane: lane_info("bugs"),
            workers: 2,
        }]
    );
}
