use crate::common::{self, running, saved, settle, wait_for, WIDE};
use eframe::egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{By, NodeT, Queryable};
use prw_dev_ui::lanehead::LaneHead;
use prw_dev_ui::{Board, Recorder};
use serde_json::json;

#[test]
fn short_workers_is_silent_while_hail_mary_is_on() {
    let mut r = saved();
    r["settings"]["lanes"]["bugs"]["workers"] = json!(3);
    r["settings"]["lanes"]["bugs"]["hail_mary"] = json!(true);
    r["runners"]["bugs"]["Ok"]["running"] = json!(true);
    let snap = prw_dev_ui::snapshot::Snapshot::of(&r);
    let bugs = snap.lane("bugs").unwrap();
    assert_eq!(LaneHead::short_workers(&snap, bugs), None);
}

#[test]
fn board_hail_mary_switch_toggles_optimistically_and_rolls_back_on_error() {
    let rec = Recorder::new();
    let hold = rec.hold();
    let mut h = running(saved(), &rec, WIDE);
    settle(&mut h);

    for label in [
        "Hail Mary App features",
        "Hail Mary App bugs",
        "Hail Mary Tests",
        "Hail Mary Tools",
        "Hail Mary Refactor",
    ] {
        let node = h
            .query_all(By::new().label(label).role(Role::Button))
            .next()
            .unwrap_or_else(|| panic!("missing toggle {label}"));
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::False));
    }

    h.query_all(By::new().label("Hail Mary App bugs").role(Role::Button))
        .next()
        .expect("App bugs Hail Mary toggle")
        .click();
    settle(&mut h);
    assert!(h.state().snap.settings.lanes["bugs"].hail_mary);
    assert_eq!(
        h.query_all(By::new().label("Hail Mary App bugs").role(Role::Button))
            .next()
            .unwrap()
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );
    drop(hold);
    wait_for(&mut h, &rec, 1);
    assert_eq!(rec.calls(), ["set-setting bugs hailMary true"]);

    h.query_all(By::new().label("Hail Mary App bugs").role(Role::Button))
        .next()
        .unwrap()
        .click();
    wait_for(&mut h, &rec, 2);
    assert_eq!(
        rec.calls(),
        [
            "set-setting bugs hailMary true",
            "set-setting bugs hailMary false",
        ]
    );
    assert!(!h.state().snap.settings.lanes["bugs"].hail_mary);

    let err_rec = Recorder::new();
    err_rec.answers(Err("boom"));
    let err_hold = err_rec.hold();
    let mut err_h = running(saved(), &err_rec, WIDE);
    settle(&mut err_h);
    err_h
        .query_all(By::new().label("Hail Mary Tools").role(Role::Button))
        .next()
        .unwrap()
        .click();
    settle(&mut err_h);
    assert!(err_h.state().snap.settings.lanes["tools"].hail_mary);
    drop(err_hold);
    wait_for(&mut err_h, &err_rec, 1);
    settle(&mut err_h);
    assert!(!err_h.state().snap.settings.lanes["tools"].hail_mary);
    assert_eq!(
        err_h
            .query_all(By::new().label("Hail Mary Tools").role(Role::Button))
            .next()
            .unwrap()
            .accesskit_node()
            .toggled(),
        Some(Toggled::False)
    );
}

#[test]
fn board_hail_mary_switch_fits_narrow_and_wide_lane_headers() {
    for width in [520.0, 1280.0] {
        let mut r = saved();
        r["settings"]["lanes"]["bugs"]["hail_mary"] = json!(true);
        let h = common::drawn_from(Board::new(r), width);
        let node = h
            .query_all(By::new().label("Hail Mary App bugs").role(Role::Button))
            .next()
            .expect("Hail Mary App bugs toggle");
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::True));
        assert!(node.rect().width() >= 20.0 && node.rect().height() >= 14.0);
    }
}
