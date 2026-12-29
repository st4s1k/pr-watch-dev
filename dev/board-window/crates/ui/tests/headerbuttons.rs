use crate::common;
use common::{click_in, saved};

use eframe::egui::accesskit::Role;
use eframe::egui::Rect;
use egui_kittest::kittest::{By, Queryable};
use prw_dev_ui::{drawn, Board};
use serde_json::json;

const BAND_HIGH: f32 = 26.0;
const MIN_MARGIN: f32 = 1.5;

fn band_for(h: &common::H, key: &str) -> Rect {
    let d = drawn(&h.ctx)
        .into_iter()
        .find(|d| d.key == key)
        .unwrap_or_else(|| panic!("missing fold {key}"));
    Rect::from_min_max(
        d.frame.min,
        eframe::egui::pos2(d.frame.max.x, d.frame.min.y + BAND_HIGH),
    )
}

fn button_in_band(h: &common::H, label: &str, band: Rect) {
    let mut matches: Vec<Rect> = h
        .query_all(By::new().role(Role::Button).label(label))
        .map(|n| n.rect())
        .filter(|r| r.center().y >= band.min.y && r.center().y <= band.max.y)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected 1 {label:?} button in band {band:?}, got {matches:?}"
    );
    let r = matches.pop().unwrap();
    assert!(
        r.min.y >= band.min.y + MIN_MARGIN && r.max.y <= band.max.y - MIN_MARGIN,
        "{label:?} rect {r:?} does not fit strictly inside band {band:?} with {MIN_MARGIN}px vertical margin"
    );
}

#[test]
fn pause_runner_and_pause_job_fit_inside_fold_headers_and_open_dialog() {
    let mut r = saved();
    r["holds"]["lanes"] = json!({});
    r["tests_job"] = json!({"state": "running", "tag": "t1"});
    let mut b = Board::new(r);
    b.folded.clear();
    let mut h = common::drawn_with_boxes(b, 1000.0);

    let tools_band = band_for(&h, "TOOLS IN FLIGHT");
    button_in_band(&h, "Pause runner", tools_band);

    let tests_band = band_for(&h, "TESTS TEST RUNS");
    button_in_band(&h, "Pause job", tests_band);

    click_in(&mut h, "TOOLS IN FLIGHT", "Pause runner");
    assert!(
        h.query_by_label("Why pause runner?").is_some(),
        "clicking Pause runner should open the pause-reason dialog"
    );
    let end = |words: &str| {
        h.get(By::new().label(words).role(Role::Button))
            .rect()
            .right()
    };
    assert!((end("Save") - end("usage")).abs() < 1.0);
}

#[test]
fn resume_runner_and_resume_job_fit_inside_fold_headers_and_are_clickable() {
    let mut r = saved();
    r["holds"]["lanes"] = json!({"tools": {"Ok": ""}, "tests": {"Ok": ""}});
    r["tests_job"] = json!({"state": "running", "tag": "t1"});
    let mut b = Board::new(r);
    b.folded.clear();
    let mut h = common::drawn_with_boxes(b, 1000.0);

    let tools_band = band_for(&h, "TOOLS IN FLIGHT");
    button_in_band(&h, "Resume runner", tools_band);

    let tests_band = band_for(&h, "TESTS TEST RUNS");
    button_in_band(&h, "Resume job", tests_band);

    click_in(&mut h, "TOOLS IN FLIGHT", "Resume runner");
    click_in(&mut h, "TESTS TEST RUNS", "Resume job");
}

#[test]
fn header_version_chip_shows_commit_and_update_popover() {
    let mut r = saved();
    r["board_update"] = json!({
        "sha": "eb1ec23",
        "built_at": 1700001000,
        "ahead": ["Fix header spacing", "Add batch indicator"],
        "updating": false,
        "binary_newer": false,
        "recent": [
            {"sha": "eb1ec23abc", "at": 1700001000, "titles": ["Earlier header fix"]}
        ]
    });
    let mut h = common::drawn_from(Board::new(r), common::WIDE);
    let btn = h.get(By::new().role(Role::Button).label("Update · +2"));
    btn.click();
    common::settle(&mut h);
    assert!(h.query_by_label_contains("Devboard eb1ec23").is_some());
    assert!(h.query_by_label_contains("2 updates available").is_some());
    assert!(h.query_by_label_contains("Fix header spacing").is_some());
    assert!(h.query_by_label_contains("Earlier header fix").is_some());
    assert!(h
        .query_by_role_and_label(Role::Button, "Check for updates")
        .is_some());
    assert!(h
        .query_by_role_and_label(Role::Button, "Update now")
        .is_some());
}

#[test]
fn header_version_chip_shows_short_sha_when_up_to_date() {
    let mut r = saved();
    r["board_update"] = json!({
        "sha": "eb1ec23456789",
        "built_at": 1700001000,
        "ahead": [],
        "updating": false,
        "binary_newer": false,
        "recent": []
    });
    let mut h = common::drawn_from(Board::new(r), common::WIDE);
    h.get(By::new().role(Role::Button).label("eb1ec23")).click();
    common::settle(&mut h);
    assert!(h.query_by_label("Up to date").is_some());
}
