use crate::common::{click, running, saved, settle, wait_for, WIDE};
use eframe::egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{By, NodeT, Queryable};
use prw_dev_ui::Recorder;
use serde_json::json;

#[test]
fn runners_header_toggle_flips_auto_scale_setting() {
    let rec = Recorder::new();
    let r = saved();
    let mut h = running(r, &rec, WIDE);
    settle(&mut h);
    h.query_all(By::new().label("Auto-scale workers").role(Role::Switch))
        .next()
        .expect("Runners Auto-scale switch")
        .click();
    wait_for(&mut h, &rec, 1);
    assert_eq!(rec.calls(), ["set-setting autoScaleWorkers true"]);

    h.query_all(By::new().label("Auto-scale workers").role(Role::Switch))
        .next()
        .expect("Runners Auto-scale switch")
        .click();
    wait_for(&mut h, &rec, 2);
    assert_eq!(
        rec.calls(),
        [
            "set-setting autoScaleWorkers true",
            "set-setting autoScaleWorkers false",
        ]
    );
}

#[test]
fn manual_worker_plus_and_minus_disable_auto_scale() {
    let rec = Recorder::new();
    let mut r = saved();
    r["settings"]["auto_scale_workers"] = json!(true);
    r["settings"]["lanes"]["bugs"]["workers"] = json!(2);
    r["runners"]["bugs"]["Ok"]["running"] = json!(true);
    let mut h = running(r, &rec, WIDE);
    settle(&mut h);

    click(&mut h, "Add a worker", 1);
    wait_for(&mut h, &rec, 2);
    assert_eq!(rec.calls(), ["set-setting bugs workers 3", "start-bugs"]);
    assert_eq!(
        h.query_all(By::new().label("Auto-scale workers").role(Role::Switch))
            .next()
            .expect("Auto-scale switch")
            .accesskit_node()
            .toggled(),
        Some(Toggled::False)
    );
}

#[test]
fn board_renders_and_clears_disk_cap_reason() {
    let rec = Recorder::new();
    let reason = "Auto-scale held: builds disk 18 GB free (< 25 GB)";
    let mut r = saved();
    r["settings"]["auto_scale_workers"] = json!(true);
    r["auto_scale_cap"] = json!(reason);
    let mut h = running(r.clone(), &rec, WIDE);
    settle(&mut h);
    assert!(
        h.query_all(By::new().label(reason)).next().is_some(),
        "board renders cap reason beside Auto-scale workers"
    );

    r["auto_scale_cap"] = json!(null);
    let mut cleared = running(r, &rec, WIDE);
    settle(&mut cleared);
    assert!(
        cleared.query_all(By::new().label(reason)).next().is_none(),
        "board hides cap reason once cleared"
    );
}
