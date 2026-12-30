use crate::shipkit;
use crate::watchkit;
use prw_dev::cmds::docsweep::sweep::DOCS_SWEEP;
use prw_dev::loops::digs::DIG;
use prw_dev::reader::jobclock;
use prw_dev::watchdog::daily::{Daily, FINDER_DEMAND_GAP, OPTIMIZER_DEMAND_GAP, SWEEP};
use prw_dev::watchdog::trouble::CUT;
use shipkit::kit;
use watchkit::*;

const DAY: u64 = jobclock::DAY as u64;

fn groom(said: &str) -> Made {
    Made {
        groom: said.into(),
        ..world()
    }
}

#[test]
fn a_sweep_due_starts_in_its_own_tmux_session_and_queue_log_says_so() {
    for kind in ["daily", "weekly", "refill"] {
        let mut w = groom(&format!("1 flagged, 0 other notes\nsweep due: {kind}"));
        watchkit::groom_look(&mut w);
        assert_eq!(
            w.started,
            [format!(
                "{SWEEP} /t/board-window/target/release/prw-dev run groom sweep"
            )]
        );
        assert_eq!(
            w.said,
            [format!("watchdog: groom: a {kind} sweep is due, started")]
        );
    }
}

#[test]
fn nothing_due_or_the_check_silent_starts_nothing() {
    for said in [
        "",
        "3 flagged, 0 other notes",
        "sweep due: yearly",
        "no sweep due: daily",
    ] {
        let mut w = groom(said);
        watchkit::groom_look(&mut w);
        assert_eq!(w.ticks, 1);
        assert!(w.started.is_empty() && w.said.is_empty(), "{said}");
    }
}

#[test]
fn a_sweep_running_already_or_the_sessions_held_is_not_started_again() {
    let mut running = groom("sweep due: daily");
    running.tmux.insert(SWEEP.into());
    watchkit::groom_look(&mut running);
    assert_eq!(running.started, Vec::<String>::new());
    let mut held = Made {
        held: true,
        ..groom("sweep due: daily")
    };
    watchkit::groom_look(&mut held);
    assert_eq!(held.started, Vec::<String>::new());
}

const MOVES: [&str; 3] = [
    "groom moved: Devtools in Rust: later → queued, its needs are all done",
    "groom started: pr-watch-refactor: its lane holds 2 items",
    "groom could not: start-tools: stopped",
];

#[test]
fn the_ticks_moves_and_starts_send_nothing_and_are_not_said() {
    let mut w = groom(&MOVES.join("\n"));
    watchkit::groom_look(&mut w);
    assert_eq!(w.said, Vec::<String>::new());
    assert_eq!(w.started, Vec::<String>::new());
}

fn paused(id: &str, w: Made) -> Made {
    let mut w = w;
    w.holds.as_mut().unwrap().paused.insert(
        id.into(),
        prw_dev::control::holds::Pause {
            at: "2026-11-12T10:00:00".into(),
            why: String::new(),
            by_scan: false,
        },
    );
    w
}

#[test]
fn a_paused_groom_runs_no_check_and_no_sweep() {
    let mut w = paused(
        "groom",
        groom("groom moved: An item: later → queued\nsweep due: daily"),
    );
    watchkit::groom_look(&mut w);
    assert_eq!(w.ticks, 0, "the code check does not run");
    assert!(w.started.is_empty() && w.said.is_empty());
    w.holds.as_mut().unwrap().paused.clear();
    watchkit::groom_look(&mut w);
    assert_eq!(
        (w.ticks, w.started.len()),
        (1, 1),
        "after Resume the look goes on"
    );
    let mut other = paused("docsweep", groom("sweep due: daily"));
    watchkit::groom_look(&mut other);
    assert_eq!(
        other.started.len(),
        1,
        "another job's Pause does not hold the groom"
    );
}

#[test]
fn the_cut_is_due_on_a_feature_or_a_fix_24_h_old_once_the_tag_is_1_h_old() {
    assert!(
        Daily::cut_due(NOW, NOW - 3600, true, None),
        "feature, tag 1 h old"
    );
    assert!(
        !Daily::cut_due(NOW, NOW - 3540, true, None),
        "tag 59 min old"
    );
    assert!(
        !Daily::cut_due(NOW, NOW - 3600, false, Some(NOW - 23 * 3600)),
        "fix 23 h old"
    );
    assert!(
        Daily::cut_due(NOW, NOW - 3600, false, Some(NOW - 24 * 3600)),
        "fix 24 h old"
    );
    assert!(
        !Daily::cut_due(NOW, NOW - 3600, false, None),
        "no feature and no fix"
    );
    assert!(
        Daily::cut_due(NOW, 0, true, None),
        "feature with no tag yet"
    );
}

#[test]
fn the_oldest_fix_is_the_first_commit_after_the_tag_that_changed_a_shipped_file() {
    let log = "\x00100\n\ndev/x.rs\n\x00200\n\ncrates/a.rs\n\x00300\n\nREADME.md\n";
    assert_eq!(Daily::oldest_fix(log), Some(200));
    assert_eq!(
        Daily::oldest_fix("\x00100\n\ndev/x.rs\n\x00200\n\ndev/y.rs\n"),
        None
    );
}

#[test]
fn main_has_a_release_to_cut_when_an_app_file_changed_and_the_changelog_has_an_unreleased_section_on_top(
) {
    let unreleased =
        "# Changelog\n\n## Unreleased\n\n**Fixed**\n\n## v1.2.3\n\n**Added**\n\n- Old.\n";
    let mut w = kit();
    w.shipped_files = vec![];
    w.changelog = unreleased.into();
    assert!(
        !shipkit::with_kit(&mut w, |c| Daily::app_unreleased(c, "main0")),
        "dev and tests only"
    );
    w.shipped_files = vec!["dashboard/x.js".into()];
    w.changelog = "## v1.2.3\n".into();
    assert!(
        !shipkit::with_kit(&mut w, |c| Daily::app_unreleased(c, "main0")),
        "no section"
    );
    w.changelog = unreleased.into();
    assert!(shipkit::with_kit(&mut w, |c| Daily::app_unreleased(
        c, "main0"
    )));
}

fn to_cut() -> Made {
    let mut w = Made {
        tag_at: NOW - 7200,
        unreleased: true,
        ..world()
    };
    w.set(".release-kind", "minor\n");
    w.set(
        ".watchdog-cut",
        &format!("{}\n", NOW - 3 * DAY.cast_signed()),
    );
    w
}

fn release_paused(why: &str, w: Made) -> Made {
    let mut w = paused("release", w);
    w.holds
        .as_mut()
        .unwrap()
        .paused
        .get_mut("release")
        .unwrap()
        .why = why.into();
    w
}

#[test]
fn a_paused_release_cut_says_since_when_and_why_once_and_starts_at_resume() {
    let mut w = release_paused("a fault in the cut is being mended", to_cut());
    watchkit::cut_left(&mut w);
    watchkit::cut_left(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
    assert_eq!(
        w.said,
        ["watchdog: release waits: paused since 2026-11-12 10:00, a fault in the cut is being mended"]
    );
    w.holds.as_mut().unwrap().paused.clear();
    watchkit::cut_left(&mut w);
    assert_eq!(w.started.len(), 1, "after Resume the cut starts");
    assert!(w.started[0].starts_with(CUT), "{:?}", w.started);
    assert_eq!(w.file(".watchdog-cut-wait"), "", "the line is forgotten");
}

#[test]
fn a_release_pause_with_no_reason_says_only_since_when() {
    let mut w = release_paused("", to_cut());
    watchkit::cut_left(&mut w);
    assert_eq!(
        w.said,
        ["watchdog: release waits: paused since 2026-11-12 10:00"]
    );
}

#[test]
fn a_release_paused_within_the_hour_of_the_last_cut_says_so_at_once() {
    let mut w = release_paused("", to_cut());
    w.tag_at = NOW - 60;
    w.set(".watchdog-cut", &format!("{}\n", NOW - 300));
    watchkit::cut_left(&mut w);
    assert_eq!(w.said.len(), 1, "{:?}", w.said);
}

#[test]
fn a_release_pause_with_nothing_to_release_says_nothing() {
    let mut w = release_paused("a fault in the cut is being mended", to_cut());
    w.unreleased = false;
    watchkit::cut_left(&mut w);
    assert!(w.started.is_empty() && w.said.is_empty(), "{:?}", w.said);
}

#[test]
fn a_cut_that_would_wait_starts_nothing_and_says_why_once() {
    let mut w = Made {
        cut_waits: Some("  release waits for 1 bug queued at the last release".into()),
        ..to_cut()
    };
    watchkit::cut_left(&mut w);
    watchkit::cut_left(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
    assert_eq!(
        w.said,
        ["watchdog: release waits for 1 bug queued at the last release"]
    );
    w.cut_waits = Some("  release waits for the docs item of the release's sweep".into());
    watchkit::cut_left(&mut w);
    assert_eq!(w.said.len(), 2);
    w.cut_waits = None;
    watchkit::cut_left(&mut w);
    assert_eq!(w.started.len(), 1);
    assert!(w.started[0].starts_with(CUT), "{:?}", w.started);
}

#[test]
fn two_looks_a_minute_apart_at_one_wait_for_listed_bugs_say_one_line() {
    let mut ship = kit();
    ship.lists("bugs", Some(&["a"]), Some(&["a"]));
    ship.tag_at = Some(NOW - 7200);
    let mut w = to_cut();
    for now in [NOW, NOW + 60] {
        ship.seconds = now;
        w.now = now;
        w.cut_waits = shipkit::freeze_hold(&mut ship, true);
        watchkit::cut_left(&mut w);
    }
    assert_eq!(w.said.len(), 1, "{:?}", w.said);
    assert!(w.said[0].ends_with(" at the latest"), "{:?}", w.said);
    assert_eq!(w.started, Vec::<String>::new());
}

#[test]
fn a_fix_under_24_h_logs_why_it_waits_once_and_a_tag_under_1_h_says_nothing() {
    let mut young_tag = Made {
        tag_at: NOW - 59 * 60,
        unreleased: true,
        ..world()
    };
    young_tag.set(".release-kind", "minor\n");
    young_tag.set(
        ".watchdog-cut",
        &format!("{}\n", NOW - 3 * DAY.cast_signed()),
    );
    watchkit::cut_left(&mut young_tag);
    assert!(young_tag.started.is_empty() && young_tag.said.is_empty());

    let mut old_tag = Made {
        tag_at: NOW - 61 * 60,
        unreleased: true,
        ..world()
    };
    old_tag.set(".release-kind", "minor\n");
    old_tag.set(
        ".watchdog-cut",
        &format!("{}\n", NOW - 3 * DAY.cast_signed()),
    );
    watchkit::cut_left(&mut old_tag);
    assert_eq!(old_tag.started.len(), 1);

    let mut young_fix = Made {
        tag_at: NOW - 2 * 3600,
        unreleased: true,
        fix_at: Some(NOW - 3 * 3600),
        ..world()
    };
    young_fix.set(
        ".watchdog-cut",
        &format!("{}\n", NOW - 3 * DAY.cast_signed()),
    );
    watchkit::cut_left(&mut young_fix);
    watchkit::cut_left(&mut young_fix);
    assert_eq!(young_fix.started, Vec::<String>::new());
    assert_eq!(
        young_fix.said,
        ["watchdog: release waits: a fix waits until it is 24 h old"]
    );
}

#[test]
fn a_cut_tried_within_the_hour_is_not_started_again() {
    let mut w = to_cut();
    w.set(".watchdog-cut", &format!("{}\n", NOW - 5));
    watchkit::cut_left(&mut w);
    assert!(w.started.is_empty(), "within the 1 h floor");
}

#[test]
fn a_paused_finder_starts_nothing() {
    let mut w = paused("finder", world());
    w.set(
        ".watchdog-finder",
        &format!("{}\n", NOW - 3 * DAY.cast_signed()),
    );
    watchkit::finder_due(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
    w.holds.as_mut().unwrap().paused.clear();
    watchkit::finder_due(&mut w);
    assert_eq!(w.started.len(), 1);
}

#[test]
fn a_paused_optimizer_starts_nothing() {
    let mut w = paused("optimizer", world());
    w.set(
        ".watchdog-optimizer",
        &format!("{}\n", NOW - 3 * DAY.cast_signed()),
    );
    watchkit::optimizer_due(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
    w.holds.as_mut().unwrap().paused.clear();
    watchkit::optimizer_due(&mut w);
    assert_eq!(w.started.len(), 1);
}

#[test]
fn finder_due_runs_on_demand_after_two_hours_when_refactor_low_and_gate_open() {
    let mut w = world();
    w.demand.refactor_queued = 1;
    w.demand.finder_room = true;
    w.set(
        ".watchdog-finder",
        &format!("{}\n", NOW - FINDER_DEMAND_GAP + 60),
    );
    watchkit::finder_due(&mut w);
    assert!(w.started.is_empty(), "under 2 h cooldown");

    w.set(
        ".watchdog-finder",
        &format!("{}\n", NOW - FINDER_DEMAND_GAP),
    );
    w.held = true;
    watchkit::finder_due(&mut w);
    assert!(w.started.is_empty(), "held stops demand rerun");

    w.held = false;
    w.demand.finder_room = false;
    watchkit::finder_due(&mut w);
    assert!(w.started.is_empty(), "closed usage gate stops demand rerun");

    w.demand.finder_room = true;
    w.demand.refactor_queued = 2;
    watchkit::finder_due(&mut w);
    assert!(w.started.is_empty(), "Refactor >= 2 waits for 24 h");

    w.demand.refactor_queued = 1;
    watchkit::finder_due(&mut w);
    assert_eq!(
        w.started.len(),
        1,
        "Refactor <= 1 + gate open starts at 2 h"
    );

    let mut daily = world();
    daily.demand.refactor_queued = 2;
    daily.demand.finder_room = false;
    daily.set(
        ".watchdog-finder",
        &format!("{}\n", NOW - DAY.cast_signed()),
    );
    watchkit::finder_due(&mut daily);
    assert_eq!(daily.started.len(), 1, "24 h max interval still fires");
}

#[test]
fn optimizer_due_runs_on_demand_after_four_hours_when_no_tracked_fix_pending_and_gate_open() {
    let mut w = world();
    w.demand.optimizer_pending = false;
    w.demand.optimizer_room = true;
    w.set(
        ".watchdog-optimizer",
        &format!("{}\n", NOW - OPTIMIZER_DEMAND_GAP + 60),
    );
    watchkit::optimizer_due(&mut w);
    assert!(w.started.is_empty(), "under 4 h cooldown");

    w.set(
        ".watchdog-optimizer",
        &format!("{}\n", NOW - OPTIMIZER_DEMAND_GAP),
    );
    w.held = true;
    watchkit::optimizer_due(&mut w);
    assert!(w.started.is_empty(), "held stops demand rerun");

    w.held = false;
    w.demand.optimizer_room = false;
    watchkit::optimizer_due(&mut w);
    assert!(w.started.is_empty(), "closed usage gate stops demand rerun");

    w.demand.optimizer_room = true;
    w.demand.optimizer_pending = true;
    watchkit::optimizer_due(&mut w);
    assert!(w.started.is_empty(), "pending tracked fix waits for 24 h");

    w.demand.optimizer_pending = false;
    watchkit::optimizer_due(&mut w);
    assert_eq!(
        w.started.len(),
        1,
        "no pending fix + gate open starts at 4 h"
    );

    let mut daily = world();
    daily.demand.optimizer_pending = true;
    daily.demand.optimizer_room = false;
    daily.set(
        ".watchdog-optimizer",
        &format!("{}\n", NOW - DAY.cast_signed()),
    );
    watchkit::optimizer_due(&mut daily);
    assert_eq!(daily.started.len(), 1, "24 h max interval still fires");
}

fn dig_world() -> Made {
    Made {
        dig: Dig {
            queued: true,
            room: true,
        },
        ..world()
    }
}

#[test]
fn a_queued_dig_starts_in_its_own_tmux_session() {
    let mut w = dig_world();
    watchkit::dig_look(&mut w);
    assert_eq!(
        w.started,
        [format!(
            "{DIG} /t/board-window/target/release/prw-dev run dig"
        )]
    );
    assert_eq!(w.said, ["watchdog: dig: a topic waits, started"]);
}

#[test]
fn a_running_dig_starts_no_second() {
    let mut w = dig_world();
    w.tmux.insert(DIG.into());
    watchkit::dig_look(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
}

#[test]
fn a_paused_dig_job_starts_none() {
    let mut w = paused("dig", dig_world());
    watchkit::dig_look(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
}

#[test]
fn a_shut_gate_or_no_dig_starts_none() {
    let mut shut = Made {
        dig: Dig {
            queued: true,
            room: false,
        },
        ..dig_world()
    };
    watchkit::dig_look(&mut shut);
    let mut none = Made {
        dig: Dig {
            queued: false,
            room: true,
        },
        ..dig_world()
    };
    watchkit::dig_look(&mut none);
    assert_eq!(shut.started, Vec::<String>::new());
    assert_eq!(none.started, Vec::<String>::new());
}

const RELEASE_SWEEP: &str =
    "pr-watch-docs-sweep /t/board-window/target/release/prw-dev run docsweep run";
const FULL_SWEEP: &str =
    "pr-watch-docs-sweep /t/board-window/target/release/prw-dev run docsweep run --full";

fn docs_world(tag_at: i64, release_mark: Option<i64>, full_mark: Option<i64>) -> Made {
    let mut w = Made { tag_at, ..world() };
    for (name, at) in [
        ("/t/state/.docswept", release_mark),
        ("/t/state/.docswept-all", full_mark),
    ] {
        match at {
            Some(at) => w.mtimes.insert(name.into(), at * 1000),
            None => w.mtimes.remove(name),
        };
    }
    w
}

#[test]
fn a_new_tag_starts_the_release_docs_sweep() {
    let mut w = docs_world(NOW - 100, Some(NOW - 5000), Some(NOW - 60));
    watchkit::docs_due(&mut w);
    assert_eq!(w.started, [RELEASE_SWEEP]);
    assert_eq!(w.said, ["watchdog: docs sweep: release started"]);
}

#[test]
fn a_day_old_full_sweep_starts_the_full_one() {
    let day = DAY.cast_signed();
    let mut w = docs_world(NOW - 5000, Some(NOW - 100), Some(NOW - day));
    watchkit::docs_due(&mut w);
    assert_eq!(w.started, [FULL_SWEEP]);
    assert_eq!(w.said, ["watchdog: docs sweep: full started"]);

    let mut young = docs_world(NOW - 5000, Some(NOW - 100), Some(NOW - day + 60));
    watchkit::docs_due(&mut young);
    assert_eq!(young.started, Vec::<String>::new());
}

#[test]
fn a_running_docs_sweep_starts_no_second() {
    let mut w = docs_world(NOW - 100, None, None);
    w.tmux.insert(DOCS_SWEEP.into());
    watchkit::docs_due(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
}

#[test]
fn a_paused_release_sweep_lets_the_full_one_start() {
    let mut w = paused("docsweep", docs_world(NOW - 100, Some(NOW - 5000), None));
    watchkit::docs_due(&mut w);
    assert_eq!(w.started, [FULL_SWEEP]);

    let mut both = paused(
        "docsfull",
        paused("docsweep", docs_world(NOW - 100, None, None)),
    );
    watchkit::docs_due(&mut both);
    assert_eq!(both.started, Vec::<String>::new());
}

#[test]
fn an_unread_holds_file_holds_a_due_cut_says_so_once_and_starts_when_good() {
    let mut w = Made {
        unreleased: true,
        tag_at: NOW - 4000,
        holds: Err("state/holds.json does not parse: EOF; fix or delete it".into()),
        ..world()
    };
    w.set(prw_dev::ship::world::KIND, "minor");
    watchkit::cut_left(&mut w);
    watchkit::cut_left(&mut w);
    assert_eq!(w.started, Vec::<String>::new());
    assert_eq!(
        w.said,
        ["watchdog: state/holds.json does not parse: EOF; fix or delete it: nothing is started until it is read again"]
    );

    w.holds = Ok(prw_dev::control::holds::Holds::default());
    watchkit::cut_left(&mut w);
    assert_eq!(w.started.len(), 1);
    assert!(w.started[0].starts_with(CUT), "{:?}", w.started);
    assert_eq!(
        w.said[1..],
        [
            "watchdog: state/holds.json is read again",
            "watchdog: unreleased commits on main: release cut"
        ]
    );
}

#[test]
fn security_scanner_triggers_per_commit_and_daily_full_and_respects_holds() {
    use prw_dev::cmds::securityscan::state::{SecurityState, SECURITY_FILE};
    use prw_dev::watchdog::daily::SECURITY;

    let mut w = world();
    w.demand.extra_rooms.insert("security");
    w.demand.main_head = "sha2".into();
    w.set(
        SECURITY_FILE,
        &SecurityState {
            last_commit_sha: "sha1".into(),
            last_commit_at: NOW - 60,
            last_full_at: NOW - 3600,
            ..SecurityState::default()
        }
        .to_json(),
    );
    watchkit::security_due(&mut w);
    assert_eq!(w.started.len(), 1);
    assert!(w.started[0].starts_with(SECURITY), "{:?}", w.started);
    assert!(
        w.started[0].ends_with("security-scan"),
        "per-commit scan omits --full: {:?}",
        w.started
    );

    let mut full = world();
    full.demand.extra_rooms.insert("security");
    full.demand.main_head = "sha1".into();
    full.set(
        SECURITY_FILE,
        &SecurityState {
            last_commit_sha: "sha1".into(),
            last_commit_at: NOW - 60,
            last_full_at: NOW - DAY.cast_signed(),
            ..SecurityState::default()
        }
        .to_json(),
    );
    watchkit::security_due(&mut full);
    assert_eq!(full.started.len(), 1);
    assert!(
        full.started[0].ends_with("security-scan --full"),
        "daily full scan passes --full: {:?}",
        full.started
    );

    let mut running = world();
    running.demand.extra_rooms.insert("security");
    running.demand.main_head = "sha2".into();
    running.tmux.insert(SECURITY.into());
    watchkit::security_due(&mut running);
    assert_eq!(running.started, Vec::<String>::new());

    let mut held_pause = paused("security", world());
    held_pause.demand.extra_rooms.insert("security");
    held_pause.demand.main_head = "sha2".into();
    watchkit::security_due(&mut held_pause);
    assert_eq!(held_pause.started, Vec::<String>::new());

    let mut no_room = world();
    no_room.demand.main_head = "sha2".into();
    watchkit::security_due(&mut no_room);
    assert_eq!(no_room.started, Vec::<String>::new());
}

#[test]
fn ux_audit_triggers_daily_or_on_low_app_queue_and_respects_holds() {
    use prw_dev::watchdog::daily::{UX_AUDIT, UX_AUDIT_DEMAND_GAP, UX_AUDIT_TRIED};

    let mut daily = world();
    daily.set(UX_AUDIT_TRIED, &format!("{}\n", NOW - DAY.cast_signed()));
    watchkit::ux_due(&mut daily);
    assert_eq!(daily.started.len(), 1);
    assert!(
        daily.started[0].starts_with(UX_AUDIT),
        "{:?}",
        daily.started
    );
    assert!(
        daily.started[0].ends_with("ux-audit"),
        "{:?}",
        daily.started
    );

    let mut demand = world();
    demand.set(UX_AUDIT_TRIED, &format!("{}\n", NOW - UX_AUDIT_DEMAND_GAP));
    demand.demand.app_queued = 1;
    demand.demand.extra_rooms.insert("ux");
    watchkit::ux_due(&mut demand);
    assert_eq!(demand.started.len(), 1);

    let mut busy_app = world();
    busy_app.set(UX_AUDIT_TRIED, &format!("{}\n", NOW - UX_AUDIT_DEMAND_GAP));
    busy_app.demand.app_queued = 2;
    busy_app.demand.extra_rooms.insert("ux");
    watchkit::ux_due(&mut busy_app);
    assert_eq!(busy_app.started, Vec::<String>::new());

    let mut cooldown = world();
    cooldown.set(
        UX_AUDIT_TRIED,
        &format!("{}\n", NOW - UX_AUDIT_DEMAND_GAP + 60),
    );
    cooldown.demand.app_queued = 0;
    cooldown.demand.extra_rooms.insert("ux");
    watchkit::ux_due(&mut cooldown);
    assert_eq!(cooldown.started, Vec::<String>::new());

    let mut paused_ux = paused("ux", world());
    paused_ux.set(UX_AUDIT_TRIED, &format!("{}\n", NOW - DAY.cast_signed()));
    watchkit::ux_due(&mut paused_ux);
    assert_eq!(paused_ux.started, Vec::<String>::new());

    let mut running = world();
    running.set(UX_AUDIT_TRIED, &format!("{}\n", NOW - DAY.cast_signed()));
    running.tmux.insert(UX_AUDIT.into());
    watchkit::ux_due(&mut running);
    assert_eq!(running.started, Vec::<String>::new());
}
