use prw_dev_ui::{Recorder, BUSY_AFTER};
use std::time::{Duration, Instant};

use crate::common;
use common::{click, running, saved, settle, WIDE};

#[test]
fn a_read_that_began_before_a_press_does_not_paint_the_old_state_back() {
    let read = saved();
    let rec = Recorder::new();
    let _hold = rec.hold();
    let mut h = running(read.clone(), &rec, WIDE);
    click(&mut h, "Pause all", 0);
    click(&mut h, "usage", 0);
    assert!(
        h.state().snap.holds.pause.is_some(),
        "the press shows at once"
    );
    h.state_mut()
        .reading(Ok(std::sync::Arc::new(prw_dev_ui::snapshot::Snapshot::of(
            &read,
        ))));
    assert!(
        h.state().snap.holds.pause.is_some(),
        "the press stays while its command runs"
    );
}

#[test]
fn a_running_press_is_busy_after_200_ms_and_not_before() {
    let rec = Recorder::new();
    let _hold = rec.hold();
    let mut h = running(saved(), &rec, WIDE);
    let before = Instant::now();
    click(&mut h, "Pause all", 0);
    click(&mut h, "usage", 0);
    let early = h.state().busy(&h.ctx, "Pause all");
    assert!(
        !early || before.elapsed() >= BUSY_AFTER,
        "no flicker for a quick command"
    );
    std::thread::sleep(Duration::from_millis(250));
    settle(&mut h);
    assert!(
        h.state().busy(&h.ctx, "Pause all"),
        "busy while the command runs"
    );
    assert!(!h.state().busy(&h.ctx, "Resume"), "another press is not");
}

#[test]
fn press_failure_restores_old_state() {
    let rec = Recorder::new();
    rec.answers(Err("boom"));
    let hold = rec.hold();
    let mut h = running(saved(), &rec, WIDE);
    click(&mut h, "Pause all", 0);
    click(&mut h, "usage", 0);
    assert!(
        h.state().snap.holds.pause.is_some(),
        "the press shows at once"
    );
    drop(hold);
    common::wait_for(&mut h, &rec, 1);
    settle(&mut h);
    assert!(
        h.state().snap.holds.pause.is_none(),
        "failure puts the old state back"
    );
    assert!(!h.state().holding(), "failed hold was cleared");
}

#[test]
fn agreeing_reading_drops_overlay() {
    let read = saved();
    let rec = Recorder::new();
    let hold = rec.hold();
    let mut h = running(read.clone(), &rec, WIDE);
    click(&mut h, "Pause all", 0);
    click(&mut h, "usage", 0);
    drop(hold);
    common::wait_for(&mut h, &rec, 1);
    settle(&mut h);
    assert!(
        h.state().holding(),
        "overlay stays while readings do not agree yet"
    );
    let mut agreed = read;
    agreed["holds"]["pause"] = serde_json::json!({
        "by": "You",
        "since": { "Ok": "12:00" },
        "waiting_for": [],
        "why": ""
    });
    h.state_mut()
        .reading(Ok(std::sync::Arc::new(prw_dev_ui::snapshot::Snapshot::of(
            &agreed,
        ))));
    assert!(
        !h.state().holding(),
        "a reading that agrees drops the overlay before HOLD elapses"
    );
}

#[test]
fn toggle_twice_in_flight_does_not_prune_second_press_on_stale_reading() {
    let read = saved();
    let rec = Recorder::new();
    let _hold = rec.hold();
    let mut h = running(read.clone(), &rec, WIDE);
    click(&mut h, "Pause all", 0);
    click(&mut h, "usage", 0);
    assert!(
        h.state().snap.holds.pause.is_some(),
        "first press shows Pause overlay"
    );
    click(&mut h, "Resume all", 0);
    assert!(
        h.state().snap.holds.pause.is_none(),
        "second press clears Pause in overlay"
    );
    h.state_mut()
        .reading(Ok(std::sync::Arc::new(prw_dev_ui::snapshot::Snapshot::of(
            &read,
        ))));
    assert!(
        h.state().snap.holds.pause.is_none(),
        "stale pre-press reading must not prune in-flight Resume and flip back to Pause"
    );
}

#[test]
fn press_op_of_parses_all_set_order_forms_and_rejects_invalid() {
    use prw_dev_ui::now::{OrderOp, PressOp};
    use prw_dev_ui::reader::sources::{OrderChange, OrderStage, Step};

    let words = |s: &[&str]| s.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
    assert_eq!(
        PressOp::of(&words(&["set-order", "plan", "up", "4"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Up {
            stage: OrderStage::Plan,
            index: 3,
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "build", "down", "2"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Down {
            stage: OrderStage::Build,
            index: 1,
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "plan", "remove", "1"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Remove {
            stage: OrderStage::Plan,
            index: 0,
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "build", "add", "api"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Add {
            stage: OrderStage::Build,
            step: Step::Api,
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "build", "mirror", "off"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Mirror {
            on: false
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "build", "mirror", "on"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Mirror {
            on: true
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "gate-fallback", "on"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::GateFallback {
            on: true
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "gate-fallback", "off"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::GateFallback {
            on: false
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "pin", "subscription"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Pin {
            step: Some(Step::Subscription),
        })))
    );
    assert_eq!(
        PressOp::of(&words(&["set-order", "pin", "auto"])),
        Some(PressOp::SetOrder(OrderOp::Raw(OrderChange::Pin {
            step: None
        })))
    );

    for bad in [
        &["set-order"][..],
        &["set-order", "plan", "up", "0"],
        &["set-order", "plan", "up", "nope"],
        &["set-order", "plan", "mirror", "off"],
        &["set-order", "build", "mirror", "maybe"],
        &["set-order", "gate-fallback", "maybe"],
        &["set-order", "pin", "bogus"],
        &["set-order", "other", "add", "api"],
        &["set-order", "plan", "add", "bogus"],
    ] {
        assert_eq!(PressOp::of(&words(bad)), None, "{bad:?}");
    }
}

#[test]
fn rapid_set_order_moves_survive_stale_and_partial_readings_and_revert_on_failure() {
    use prw_dev_ui::reader::sources::{Pool, Step, Way};
    use prw_dev_ui::run::cmd;

    let cs = Step::Agy(Pool::Claude, Way::Subscription);
    let gs = Step::Agy(Pool::Gemini, Way::Subscription);
    let sub = Step::Subscription;
    let api = Step::Api;
    let ca = Step::Agy(Pool::Claude, Way::Api);
    let ga = Step::Agy(Pool::Gemini, Way::Api);

    let read = saved();
    let rec = Recorder::new();
    let _hold = rec.hold();
    let mut h = running(read.clone(), &rec, WIDE);

    h.state_mut()
        .run("Move up Plan 4 api", cmd(&["set-order", "plan", "up", "4"]));
    assert_eq!(
        h.state().snap.settings.orders.plan,
        [cs, gs, api, sub, ca, ga]
    );

    h.state_mut()
        .run("Move up Plan 3 api", cmd(&["set-order", "plan", "up", "3"]));
    assert_eq!(
        h.state().snap.settings.orders.plan,
        [cs, api, gs, sub, ca, ga]
    );

    h.state_mut()
        .reading(Ok(std::sync::Arc::new(prw_dev_ui::snapshot::Snapshot::of(
            &read,
        ))));
    assert_eq!(
        h.state().snap.settings.orders.plan,
        [cs, api, gs, sub, ca, ga],
        "stale pre-press reading keeps both ops"
    );

    let mut partial = read.clone();
    common::set(&mut partial, |s| {
        s.orders.plan = vec![cs, gs, api, sub, ca, ga];
    });
    h.state_mut()
        .reading(Ok(std::sync::Arc::new(prw_dev_ui::snapshot::Snapshot::of(
            &partial,
        ))));
    assert_eq!(
        h.state().snap.settings.orders.plan,
        [cs, api, gs, sub, ca, ga],
        "partial reading after op 1 keeps op 2 without double-swapping op 1"
    );

    let rec_fail = Recorder::new();
    rec_fail.answers(Err("boom"));
    let fail_hold = rec_fail.hold();
    let mut hf = running(read, &rec_fail, WIDE);
    hf.state_mut()
        .run("Move up Plan 4 api", cmd(&["set-order", "plan", "up", "4"]));
    hf.state_mut().run(
        "use source: Claude subscription",
        cmd(&["set-order", "pin", "subscription"]),
    );
    assert_eq!(
        hf.state().snap.settings.orders.plan,
        [cs, gs, api, sub, ca, ga]
    );
    assert_eq!(hf.state().snap.settings.orders.pinned, Some(sub));
    drop(fail_hold);
    common::wait_for(&mut hf, &rec_fail, 2);
    settle(&mut hf);
    assert_eq!(
        hf.state().snap.settings.orders.plan,
        [cs, gs, sub, api, ca, ga]
    );
    assert_eq!(hf.state().snap.settings.orders.pinned, None);
    assert!(!hf.state().holding());
}
