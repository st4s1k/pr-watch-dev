use crate::{queueworld, shipkit};
use prw_dev::program::Program;
use prw_dev::ship::cargo::Checks;
use prw_dev::ship::cicheck::{CiOutcome, RunCancelled};
use prw_dev::ship::flight::Flight;
use prw_dev::ship::lane::Lane;
use prw_dev::ship::ownchecks::{Own, OwnChecks, OwnReal};
use prw_dev::ship::train::{
    Landed, MergeTrain, RedFail, StackedCar, TrainCar, TrainCheck, TrainLog, TrainResult,
    TrainWorld, COALESCE_SECS,
};
use prw_dev::ship::trainworld::TrainReal;
use prw_dev::ship::trylock::TryLock;
use prw_dev::ship::world::Real as Ship;
use prw_dev::ship::wrong::Failing;
use prw_dev::ship::{Git, ShipRelease};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn car(id: &str, lane: &str, folder: &str, sha: &str, queued_at: i64) -> TrainCar {
    TrainCar {
        id: id.to_string(),
        lane: lane.to_string(),
        folder: folder.to_string(),
        sha: sha.to_string(),
        title: format!("Title {id}"),
        titles: vec![format!("Title {id}")],
        branch: if lane == "tools" {
            format!("tools/{id}")
        } else {
            String::new()
        },
        queued_at,
        pid: 42,
        marks: String::new(),
        base: String::new(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Watch {
    Off,
    CancelsOnRed,
    RunEndsFirst,
}

struct FakeTrain {
    queue: RefCell<Vec<TrainCar>>,
    results: RefCell<BTreeMap<String, TrainResult>>,
    lead_taken: Cell<bool>,
    now: Cell<i64>,
    stopped: bool,
    slept: RefCell<Vec<u64>>,
    said: RefCell<Vec<String>>,
    sleep_results: RefCell<Vec<Option<(String, TrainResult)>>>,
    checked_tips: RefCell<Vec<Vec<String>>>,
    pushes_before_check: RefCell<Vec<usize>>,
    pushed: RefCell<Vec<Vec<String>>>,
    shipped: RefCell<Vec<(String, String)>>,
    failing_cars: BTreeSet<String>,
    conflict_cars: BTreeSet<String>,
    drop_on_enqueue: Cell<bool>,
    drop_results: bool,
    no_ci: bool,
    push_sha: String,
    main_head: RefCell<String>,
    stacked_on: RefCell<Vec<(String, String)>>,
    own: RefCell<BTreeMap<String, Own>>,
    own_slots: Cell<usize>,
    own_started: RefCell<Vec<String>>,
    own_at_checks: RefCell<Vec<Vec<String>>>,
    own_results: RefCell<Vec<Option<(String, Own)>>>,
    bases: BTreeMap<String, String>,
    watch: Watch,
    cancelled: Cell<usize>,
    landings: RefCell<Vec<Landed>>,
    written: RefCell<Vec<String>>,
    clean_checks: Cell<usize>,
}

impl FakeTrain {
    fn record_check(&self, stacked: &[StackedCar]) -> Vec<String> {
        let ids: Vec<String> = stacked.iter().map(|s| s.car.id.clone()).collect();
        self.checked_tips.borrow_mut().push(ids.clone());
        self.own_at_checks.borrow_mut().push(
            ids.iter()
                .filter(|id| self.own.borrow().contains_key(*id))
                .cloned()
                .collect(),
        );
        self.pushes_before_check
            .borrow_mut()
            .push(self.pushed.borrow().len());
        ids
    }

    fn verdict(&self, ids: &[String]) -> TrainCheck {
        if self.no_ci {
            TrainCheck::NoCi
        } else if self.clean_checks.get() > 0 {
            self.clean_checks.set(self.clean_checks.get() - 1);
            TrainCheck::Green
        } else if ids.iter().any(|id| self.failing_cars.contains(id)) {
            TrainCheck::Red {
                bad: vec!["clippy".to_string()],
                log: "/t/train.log".to_string(),
                failing: Failing::Cargo(Box::new(Checks {
                    app: true,
                    ..Checks::default()
                })),
            }
        } else {
            TrainCheck::Green
        }
    }

    fn own_result_comes(&self) {
        let mut pending = self.own_results.borrow_mut();
        if !pending.is_empty() {
            if let Some((id, own)) = pending.remove(0) {
                self.own.borrow_mut().insert(id, own);
            }
        }
    }

    fn new(now: i64) -> Self {
        Self {
            queue: RefCell::new(vec![]),
            results: RefCell::new(BTreeMap::new()),
            lead_taken: Cell::new(false),
            now: Cell::new(now),
            stopped: false,
            slept: RefCell::new(vec![]),
            said: RefCell::new(vec![]),
            sleep_results: RefCell::new(vec![]),
            checked_tips: RefCell::new(vec![]),
            pushes_before_check: RefCell::new(vec![]),
            pushed: RefCell::new(vec![]),
            shipped: RefCell::new(vec![]),
            failing_cars: BTreeSet::new(),
            conflict_cars: BTreeSet::new(),
            drop_on_enqueue: Cell::new(false),
            drop_results: false,
            no_ci: false,
            push_sha: "pushed999".to_string(),
            main_head: RefCell::new("main000".to_string()),
            stacked_on: RefCell::new(vec![]),
            own: RefCell::new(BTreeMap::new()),
            own_slots: Cell::new(0),
            own_started: RefCell::new(vec![]),
            own_at_checks: RefCell::new(vec![]),
            own_results: RefCell::new(vec![]),
            bases: BTreeMap::new(),
            watch: Watch::Off,
            cancelled: Cell::new(0),
            landings: RefCell::new(vec![]),
            written: RefCell::new(vec![]),
            clean_checks: Cell::new(0),
        }
    }
}

impl TrainWorld for FakeTrain {
    fn enqueue(&self, car: &TrainCar) {
        if self.drop_on_enqueue.replace(false) {
            return;
        }
        self.queue.borrow_mut().push(car.clone());
    }
    fn dequeue_batch(&self, max: usize) -> Vec<TrainCar> {
        let mut batch = MergeTrain::boards(
            self.queue.borrow().clone(),
            &|car| self.own.borrow().get(&car.id).cloned(),
            &|base, sha| self.bases.get(sha).is_some_and(|on| on == base),
        );
        batch.truncate(max);
        batch.retain(|car| self.take_out(car));
        batch
    }
    fn try_lead(&self) -> bool {
        if self.lead_taken.get() {
            false
        } else {
            self.lead_taken.set(true);
            true
        }
    }
    fn release_lead(&self) {
        self.lead_taken.set(false);
    }
    fn write_result(&self, id: &str, result: &TrainResult) {
        if self.drop_results {
            return;
        }
        self.written.borrow_mut().push(id.to_string());
        self.results
            .borrow_mut()
            .insert(id.to_string(), result.clone());
    }
    fn read_result(&self, id: &str) -> Option<TrainResult> {
        self.results.borrow().get(id).cloned()
    }
    fn fetch_main(&self) -> String {
        self.main_head.borrow().clone()
    }
    fn stack_car(&self, base: &str, car: &TrainCar) -> Option<String> {
        if self.conflict_cars.contains(&car.id) {
            None
        } else {
            self.stacked_on
                .borrow_mut()
                .push((car.id.clone(), base.to_string()));
            Some(format!("{base}+{}", car.sha))
        }
    }
    fn check_tip(
        &self,
        stacked: &[StackedCar],
        stop: &dyn Fn() -> bool,
    ) -> Result<TrainCheck, RunCancelled> {
        let ids = self.record_check(stacked);
        self.own_result_comes();
        if self.watch == Watch::Off {
            return Ok(self.verdict(&ids));
        }
        if stop() && self.watch == Watch::CancelsOnRed {
            self.cancelled.set(self.cancelled.get() + 1);
            return Err(RunCancelled);
        }
        Ok(self.verdict(&ids))
    }
    fn push_tip(&self, stacked: &[StackedCar]) -> Landed {
        self.pushed
            .borrow_mut()
            .push(stacked.iter().map(|s| s.car.id.clone()).collect());
        if !self.landings.borrow().is_empty() {
            let landed = self.landings.borrow_mut().remove(0);
            if let Landed::Pushed(ref sha) = landed {
                self.main_head.borrow_mut().clone_from(sha);
            }
            return landed;
        }
        if self.push_sha.is_empty() {
            Landed::Refused
        } else {
            self.main_head.borrow_mut().clone_from(&self.push_sha);
            Landed::Pushed(self.push_sha.clone())
        }
    }
    fn mark_shipped(&self, stacked: &[StackedCar], sha: &str) {
        let mut s = self.shipped.borrow_mut();
        for item in stacked {
            s.push((item.car.folder.clone(), sha.to_string()));
        }
    }
    fn sleep(&self, seconds: u64) {
        self.slept.borrow_mut().push(seconds);
        self.now
            .set(self.now.get() + i64::try_from(seconds).unwrap_or(0));
        self.own_result_comes();
        let mut pending = self.sleep_results.borrow_mut();
        if !pending.is_empty() {
            if let Some((id, res)) = pending.remove(0) {
                self.results.borrow_mut().insert(id, res);
            }
        }
    }
    fn now(&self) -> i64 {
        self.now.get()
    }
    fn stopped(&self) -> bool {
        self.stopped
    }
}

impl TrainLog for FakeTrain {
    fn say(&self, line: &str) {
        self.said.borrow_mut().push(line.to_string());
    }
}

impl OwnChecks for FakeTrain {
    fn own_start(&self, car: &TrainCar) {
        if self.own_slots.get() == 0 || self.own.borrow().contains_key(&car.id) {
            return;
        }
        self.own_slots.set(self.own_slots.get() - 1);
        self.own_started.borrow_mut().push(car.id.clone());
        self.own.borrow_mut().insert(car.id.clone(), Own::Running);
    }
    fn own_of(&self, car: &TrainCar) -> Option<Own> {
        self.own.borrow().get(&car.id).cloned()
    }
    fn own_end(&self, car: &TrainCar) {
        self.own.borrow_mut().remove(&car.id);
    }
    fn take_out(&self, car: &TrainCar) -> bool {
        let mut queue = self.queue.borrow_mut();
        let before = queue.len();
        queue.retain(|waiting| waiting.id != car.id);
        queue.len() < before
    }
    fn proven_on(&self, main: &str, stacked: &[StackedCar]) -> Option<StackedCar> {
        let eligible = |car: &TrainCar| {
            self.own.borrow().get(&car.id) == Some(&Own::Green)
                && self.bases.get(&car.sha).is_some_and(|on| on == main)
        };
        stacked
            .iter()
            .map(|item| &item.car)
            .chain(self.queue.borrow().iter())
            .find(|car| eligible(car))
            .map(|car| StackedCar {
                car: car.clone(),
                tip: car.sha.clone(),
            })
    }
}

fn red_alone(id: &str) -> Own {
    Own::Red(RedFail {
        bad: vec![format!("{id} alone")],
        log: format!("/t/{id}.log"),
        failing: Failing::Cargo(Box::new(Checks {
            devboard: true,
            ..Checks::default()
        })),
    })
}

fn failed_alone(id: &str, sha: &str) -> TrainResult {
    TrainResult::Failed {
        sha: sha.to_string(),
        bad: vec![format!("{id} alone")],
        log: format!("/t/{id}.log"),
        failing: Failing::Cargo(Box::new(Checks {
            devboard: true,
            ..Checks::default()
        })),
    }
}

fn four_cars() -> Vec<TrainCar> {
    (1..=4)
        .map(|n| {
            car(
                &format!("c{n}"),
                "bugs",
                &format!("f{n}"),
                &format!("s{n}"),
                1_000 + n,
            )
        })
        .collect()
}

#[test]
fn a_red_tip_drops_every_car_that_is_red_alone_and_checks_the_rest_once() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars = BTreeSet::from(["c1".to_string(), "c3".to_string()]);
    w.own.borrow_mut().extend([
        ("c1".to_string(), red_alone("c1")),
        ("c2".to_string(), Own::Green),
        ("c3".to_string(), red_alone("c3")),
    ]);
    MergeTrain::process_batch(&w, four_cars()[..3].to_vec());
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2", "c3"], vec!["c2"]]
    );
    assert_eq!(w.read_result("c1"), Some(failed_alone("c1", "s1")));
    assert_eq!(w.read_result("c3"), Some(failed_alone("c3", "s3")));
    assert_eq!(w.pushed.borrow().as_slice(), [["c2"]]);
    assert!(w.slept.borrow().is_empty());
}

#[test]
fn a_red_tip_waits_for_the_own_check_that_still_runs() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars = BTreeSet::from(["c1".to_string(), "c3".to_string()]);
    w.own.borrow_mut().extend([
        ("c1".to_string(), red_alone("c1")),
        ("c2".to_string(), Own::Green),
        ("c3".to_string(), Own::Running),
    ]);
    w.own_results
        .borrow_mut()
        .extend([None, None, Some(("c3".to_string(), red_alone("c3")))]);
    MergeTrain::process_batch(&w, four_cars()[..3].to_vec());
    assert_eq!(w.slept.borrow().len(), 2);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2", "c3"], vec!["c2"]]
    );
    assert_eq!(w.read_result("c3"), Some(failed_alone("c3", "s3")));
    assert_eq!(w.pushed.borrow().as_slice(), [["c2"]]);
}

#[test]
fn a_run_stopped_for_a_car_that_is_red_alone_fails_that_car_at_once_and_checks_the_rest_again() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::CancelsOnRed;
    w.own.borrow_mut().extend([
        ("c1".to_string(), Own::Green),
        ("c2".to_string(), Own::Running),
        ("c3".to_string(), Own::Running),
    ]);
    w.own_results
        .borrow_mut()
        .push(Some(("c2".to_string(), red_alone("c2"))));
    MergeTrain::process_batch(&w, four_cars()[..3].to_vec());
    assert_eq!(w.cancelled.get(), 1);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2", "c3"], vec!["c1", "c3"]]
    );
    assert_eq!(w.read_result("c2"), Some(failed_alone("c2", "s2")));
    assert_eq!(w.pushed.borrow().as_slice(), [["c1", "c3"]]);
    assert_eq!(w.pushes_before_check.borrow().as_slice(), [0, 0]);
    assert!(w.slept.borrow().is_empty());
    assert_eq!(
        w.read_result("c1"),
        Some(TrainResult::Shipped {
            sha: "pushed999".to_string()
        })
    );
}

#[test]
fn a_run_with_no_car_red_alone_goes_to_its_end() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::CancelsOnRed;
    w.own.borrow_mut().extend([
        ("c1".to_string(), Own::Green),
        ("c2".to_string(), Own::Running),
    ]);
    MergeTrain::process_batch(&w, four_cars()[..2].to_vec());
    assert_eq!(w.cancelled.get(), 0);
    assert_eq!(w.checked_tips.borrow().as_slice(), [vec!["c1", "c2"]]);
    assert_eq!(w.pushed.borrow().as_slice(), [["c1", "c2"]]);
}

#[test]
fn a_car_alone_is_never_cancelled_for_its_own_red() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::CancelsOnRed;
    w.own.borrow_mut().insert("c1".to_string(), red_alone("c1"));
    MergeTrain::process_batch(&w, four_cars()[..1].to_vec());
    assert_eq!(w.cancelled.get(), 0);
    assert_eq!(w.checked_tips.borrow().as_slice(), [vec!["c1"]]);
}

#[test]
fn a_run_that_ends_red_in_the_poll_of_a_red_own_check_takes_the_old_way_once() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::RunEndsFirst;
    w.failing_cars = BTreeSet::from(["c2".to_string()]);
    w.own.borrow_mut().extend([
        ("c1".to_string(), Own::Green),
        ("c2".to_string(), red_alone("c2")),
    ]);
    MergeTrain::process_batch(&w, four_cars()[..2].to_vec());
    assert_eq!(w.cancelled.get(), 0);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2"], vec!["c1"]]
    );
    assert_eq!(w.read_result("c2"), Some(failed_alone("c2", "s2")));
    assert_eq!(w.pushed.borrow().as_slice(), [["c1"]]);
}

#[test]
fn a_rest_of_one_car_is_checked_alone_and_loses_its_own_check_after_a_cancel() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::CancelsOnRed;
    w.own.borrow_mut().extend([
        ("c1".to_string(), Own::Running),
        ("c2".to_string(), red_alone("c2")),
    ]);
    MergeTrain::process_batch(&w, four_cars()[..2].to_vec());
    assert_eq!(w.cancelled.get(), 1);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2"], vec!["c1"]]
    );
    assert_eq!(
        w.own_at_checks.borrow().as_slice(),
        [vec!["c1", "c2"], vec![]]
    );
    assert_eq!(w.pushed.borrow().as_slice(), [["c1"]]);
}

#[test]
fn the_cars_before_a_car_that_is_red_alone_are_checked_before_they_land() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c3".into());
    w.own.borrow_mut().insert("c3".to_string(), red_alone("c3"));
    MergeTrain::process_batch(&w, four_cars());
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2", "c3", "c4"], vec!["c1", "c2", "c4"]]
    );
    assert_eq!(w.pushed.borrow().as_slice(), [["c1", "c2", "c4"]]);

    let mut last = FakeTrain::new(1_000);
    last.failing_cars.insert("c4".into());
    last.own
        .borrow_mut()
        .insert("c4".to_string(), red_alone("c4"));
    MergeTrain::process_batch(&last, four_cars());
    assert_eq!(
        last.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2", "c3", "c4"], vec!["c1", "c2", "c3"]]
    );
}

#[test]
fn the_part_a_bisect_proves_green_lands_before_the_rest_is_checked() {
    let shipped = Some(TrainResult::Shipped {
        sha: "pushed999".to_string(),
    });
    for last_is_bad in [false, true] {
        let mut w = FakeTrain::new(1_000);
        w.failing_cars.insert("c3".into());
        if last_is_bad {
            w.failing_cars.insert("c4".into());
        }
        MergeTrain::process_batch(&w, four_cars());
        assert_eq!(
            w.checked_tips.borrow().as_slice(),
            [
                vec!["c1", "c2", "c3", "c4"],
                vec!["c1", "c2"],
                vec!["c1", "c2", "c3"],
                vec!["c4"]
            ]
        );
        assert_eq!(w.pushes_before_check.borrow().as_slice(), [0, 0, 0, 1]);
        assert_eq!(w.pushed.borrow()[0], ["c1", "c2"]);
        assert_eq!(w.read_result("c1"), shipped);
        assert_eq!(w.read_result("c2"), shipped);
        assert_eq!(w.read_result("c4") == shipped, !last_is_bad);
    }
}

fn moved_on_main(cars: &[TrainCar]) -> Vec<StackedCar> {
    cars.iter()
        .map(|car| StackedCar {
            car: car.clone(),
            tip: format!("moved+{}", car.sha),
        })
        .collect()
}

fn red_clippy() -> TrainCheck {
    TrainCheck::Red {
        bad: vec!["clippy".to_string()],
        log: "/t/train.log".to_string(),
        failing: Failing::Cargo(Box::new(Checks {
            app: true,
            ..Checks::default()
        })),
    }
}

#[test]
fn a_red_after_main_moved_goes_to_the_bisect_on_the_new_base_and_no_car_gets_a_failed_push() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c2".into());
    w.clean_checks.set(1);
    let cars = four_cars()[..3].to_vec();
    w.landings.borrow_mut().push(Landed::Rechecked {
        stacked: moved_on_main(&cars),
        checked: Ok(red_clippy()),
    });
    MergeTrain::process_batch(&w, cars);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [
            vec!["c1", "c2", "c3"],
            vec!["c1", "c2"],
            vec!["c1"],
            vec!["c3"]
        ]
    );
    assert_eq!(
        w.pushed.borrow().as_slice(),
        [vec!["c1", "c2", "c3"], vec!["c1"], vec!["c3"]]
    );
    let shipped = Some(TrainResult::Shipped {
        sha: "pushed999".to_string(),
    });
    assert_eq!(w.read_result("c1"), shipped);
    assert_eq!(w.read_result("c3"), shipped);
    assert!(
        matches!(w.read_result("c2"), Some(TrainResult::Failed { bad, .. }) if bad == ["clippy"])
    );
    let mut written = w.written.borrow().clone();
    written.sort();
    assert_eq!(written, ["c1", "c2", "c3"]);
}

#[test]
fn no_cloud_after_main_moved_sends_every_car_back_and_pushes_nothing_more() {
    let w = FakeTrain::new(1_000);
    let cars = four_cars()[..2].to_vec();
    w.landings.borrow_mut().push(Landed::Rechecked {
        stacked: moved_on_main(&cars),
        checked: Ok(TrainCheck::NoCi),
    });
    MergeTrain::process_batch(&w, cars);
    assert_eq!(w.pushed.borrow().len(), 1);
    assert_eq!(w.read_result("c1"), Some(TrainResult::NoCi));
    assert_eq!(w.read_result("c2"), Some(TrainResult::NoCi));
    assert_eq!(w.checked_tips.borrow().len(), 1);
}

#[test]
fn a_proven_part_that_goes_red_after_main_moved_is_checked_again_with_the_rest_and_no_car_is_lost()
{
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c3".into());
    let cars = four_cars();
    w.landings.borrow_mut().push(Landed::Rechecked {
        stacked: moved_on_main(&cars[..2]),
        checked: Ok(red_clippy()),
    });
    MergeTrain::process_batch(&w, cars);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [
            vec!["c1", "c2", "c3", "c4"],
            vec!["c1", "c2"],
            vec!["c1", "c2", "c3"],
            vec!["c1", "c2", "c4"]
        ]
    );
    assert_eq!(
        w.pushed.borrow().as_slice(),
        [vec!["c1", "c2"], vec!["c1", "c2", "c4"]]
    );
    let shipped = Some(TrainResult::Shipped {
        sha: "pushed999".to_string(),
    });
    for id in ["c1", "c2", "c4"] {
        assert_eq!(w.read_result(id), shipped, "{id}");
    }
    assert!(matches!(
        w.read_result("c3"),
        Some(TrainResult::Failed { .. })
    ));
    let mut written = w.written.borrow().clone();
    written.sort();
    assert_eq!(written, ["c1", "c2", "c3", "c4"]);
}
#[test]
fn a_proven_part_that_cannot_be_pushed_does_not_stop_the_rest() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c3".into());
    w.push_sha = String::new();
    MergeTrain::process_batch(&w, four_cars());
    assert!(matches!(
        w.read_result("c1"),
        Some(TrainResult::Conflict { tip: None, .. })
    ));
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c1", "c2"], vec!["c4"]]);
}

#[test]
fn a_car_taken_alone_has_its_own_check_ended_before_the_train_check() {
    let w = FakeTrain::new(1_000);
    w.own.borrow_mut().insert("c1".to_string(), Own::Running);
    MergeTrain::process_batch(&w, four_cars()[..1].to_vec());
    assert_eq!(w.checked_tips.borrow().as_slice(), [["c1"]]);
    assert_eq!(w.own_at_checks.borrow().as_slice(), [Vec::<&str>::new()]);
}

#[test]
fn two_cars_keep_their_own_checks_while_the_train_is_checked() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c2".into());
    w.own.borrow_mut().insert("c1".to_string(), Own::Green);
    w.own.borrow_mut().insert("c2".to_string(), red_alone("c2"));
    MergeTrain::process_batch(&w, four_cars()[..2].to_vec());
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2"], vec!["c1"]]
    );
    assert_eq!(
        w.own_at_checks.borrow().as_slice(),
        [vec!["c1", "c2"], vec![]]
    );
    assert_eq!(w.read_result("c2"), Some(failed_alone("c2", "s2")));
    assert_eq!(w.pushed.borrow().as_slice(), [["c1"]]);
}

#[test]
fn a_green_tip_lands_a_car_that_is_red_alone() {
    let w = FakeTrain::new(1_000);
    w.own.borrow_mut().insert("c1".to_string(), red_alone("c1"));
    MergeTrain::process_batch(&w, four_cars()[..2].to_vec());
    assert_eq!(w.pushed.borrow().as_slice(), [["c1", "c2"]]);
}

#[test]
fn a_waiting_ship_that_is_red_alone_goes_back_before_the_train_sees_it() {
    let w = FakeTrain::new(1_000);
    w.lead_taken.set(true);
    w.own_slots.set(1);
    w.own_results
        .borrow_mut()
        .extend([None, Some(("c1".to_string(), red_alone("c1")))]);
    let car1 = car("c1", "bugs", "bugs", "s1", 1_000);
    assert_eq!(MergeTrain::join(&w, &car1), failed_alone("c1", "s1"));
    assert_eq!(w.own_started.borrow().as_slice(), ["c1"]);
    assert!(w.queue.borrow().is_empty());
    assert!(w.checked_tips.borrow().is_empty());
    assert!(w.own.borrow().is_empty(), "the own check is ended");
}

#[test]
fn a_waiting_ship_without_a_free_slot_lands_with_the_train() {
    let w = FakeTrain::new(1_000);
    w.lead_taken.set(true);
    let shipped = TrainResult::Shipped {
        sha: "pushed999".to_string(),
    };
    w.sleep_results
        .borrow_mut()
        .extend([None, Some(("c1".to_string(), shipped.clone()))]);
    let res = MergeTrain::join(&w, &car("c1", "bugs", "bugs", "s1", 1_000));
    assert_eq!(res, shipped);
    assert!(w.own_started.borrow().is_empty());
}

#[test]
fn a_boarded_ship_that_is_red_alone_waits_for_the_leader() {
    let w = FakeTrain::new(1_000);
    w.lead_taken.set(true);
    w.drop_on_enqueue.set(true);
    w.own.borrow_mut().insert("c1".to_string(), red_alone("c1"));
    let shipped = TrainResult::Shipped {
        sha: "pushed999".to_string(),
    };
    w.sleep_results
        .borrow_mut()
        .push(Some(("c1".to_string(), shipped.clone())));
    let res = MergeTrain::join(&w, &car("c1", "bugs", "bugs", "s1", 1_000));
    assert_eq!(res, shipped);
}

#[test]
fn a_leader_whose_own_check_turns_red_before_it_boards_is_not_pushed() {
    let w = FakeTrain::new(5_000);
    for n in 0..6 {
        let id = format!("c{n}");
        w.enqueue(&car(&id, "bugs", &id, &format!("s{n}"), 5_000));
    }
    w.own.borrow_mut().insert("late".into(), Own::Running);
    w.own_results
        .borrow_mut()
        .push(Some(("late".to_string(), red_alone("late"))));
    let res = MergeTrain::join(&w, &car("late", "", "app", "slate", 5_001));
    assert_eq!(res, failed_alone("late", "slate"));
    assert_eq!(
        w.pushed.borrow().as_slice(),
        [["c0", "c1", "c2", "c3", "c4", "c5"]]
    );
    assert!(!w.lead_taken.get());
}

#[test]
fn a_batch_takes_green_cars_first_no_red_one_and_a_car_after_its_base() {
    let own = |car: &TrainCar| match car.id.as_str() {
        "c1" => Some(red_alone("c1")),
        "c3" | "c4" => Some(Own::Green),
        _ => None,
    };
    let order = |built_on: &dyn Fn(&str, &str) -> bool| -> Vec<String> {
        MergeTrain::boards(four_cars(), &own, built_on)
            .into_iter()
            .map(|car| car.id)
            .collect()
    };
    assert_eq!(order(&|_, _| false), ["c3", "c4", "c2"]);
    assert_eq!(
        order(&|base, sha| (base, sha) == ("s2", "s3")),
        ["c4", "c2", "c3"]
    );
}

#[test]
fn coalesces_cross_lane_commits_into_one_check_and_marks_all_done_on_green() {
    let w = FakeTrain::new(1_000);
    w.enqueue(&car("c1", "", "app", "sha1", 1_000));
    w.enqueue(&car("c2", "bugs", "bugs", "sha2", 1_010));
    let res = MergeTrain::join(&w, &car("c3", "tools", "tools", "sha3", 1_020));
    assert_eq!(
        res,
        TrainResult::Shipped {
            sha: "pushed999".into()
        }
    );
    assert!(w.now.get() >= 1_000 + i64::try_from(COALESCE_SECS).unwrap());
    assert_eq!(w.checked_tips.borrow().as_slice(), [["c1", "c2", "c3"]]);
    assert_eq!(w.pushed.borrow().as_slice(), [["c1", "c2", "c3"]]);
    assert_eq!(
        w.shipped.borrow().as_slice(),
        [
            ("app".into(), "pushed999".into()),
            ("bugs".into(), "pushed999".into()),
            ("tools".into(), "pushed999".into()),
        ]
    );
    for id in ["c1", "c2", "c3"] {
        assert_eq!(
            w.read_result(id),
            Some(TrainResult::Shipped {
                sha: "pushed999".into()
            })
        );
    }
    assert!(!w.lead_taken.get());
}

#[test]
fn dispatches_early_when_batch_reaches_six_commits() {
    let w = FakeTrain::new(5_000);
    for (i, (lane, folder)) in [
        ("", "app"),
        ("bugs", "bugs"),
        ("refactor", "refactor"),
        ("testfix", "tests"),
        ("tools", "tools"),
    ]
    .into_iter()
    .enumerate()
    {
        w.enqueue(&car(
            &format!("c{i}"),
            lane,
            folder,
            &format!("s{i}"),
            5_000,
        ));
    }
    let res = MergeTrain::join(&w, &car("c5", "", "app", "s5", 5_000));
    assert_eq!(
        res,
        TrainResult::Shipped {
            sha: "pushed999".into()
        }
    );
    assert!(w.slept.borrow().is_empty(), "full batch skips 2-min wait");
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [["c0", "c1", "c2", "c3", "c4", "c5"]]
    );
    assert_eq!(
        w.pushed.borrow().as_slice(),
        [["c0", "c1", "c2", "c3", "c4", "c5"]]
    );
}

#[test]
fn bisects_out_single_failing_commit_and_pushes_remaining_cars() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c2".into());
    let cars = vec![
        car("c0", "", "app", "s0", 1_000),
        car("c1", "bugs", "bugs", "s1", 1_001),
        car("c2", "refactor", "refactor", "s2", 1_002),
        car("c3", "tools", "tools", "s3", 1_003),
    ];
    MergeTrain::process_batch(&w, cars);
    assert!(
        w.checked_tips.borrow().len() <= 4,
        "checks: {:?}",
        w.checked_tips.borrow()
    );
    assert!(matches!(
        w.read_result("c2"),
        Some(TrainResult::Failed { ref sha, .. }) if sha == "s2"
    ));
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c0", "c1"], vec!["c3"]]);
    assert_eq!(
        w.shipped.borrow().as_slice(),
        [
            ("app".into(), "pushed999".into()),
            ("bugs".into(), "pushed999".into()),
            ("tools".into(), "pushed999".into()),
        ]
    );
    for id in ["c0", "c1", "c3"] {
        assert_eq!(
            w.read_result(id),
            Some(TrainResult::Shipped {
                sha: "pushed999".into()
            })
        );
    }
}

#[test]
fn two_cars_with_second_bad_pushes_first_without_rechecking() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("bad".into());
    MergeTrain::process_batch(
        &w,
        vec![
            car("good", "bugs", "bugs", "sg", 1_000),
            car("bad", "tools", "tools", "sb", 1_001),
        ],
    );
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["good", "bad"], vec!["good"]]
    );
    assert!(matches!(
        w.read_result("bad"),
        Some(TrainResult::Failed { ref sha, .. }) if sha == "sb"
    ));
    assert_eq!(w.pushed.borrow().as_slice(), [["good"]]);
    assert_eq!(
        w.read_result("good"),
        Some(TrainResult::Shipped {
            sha: "pushed999".into()
        })
    );
}

#[test]
fn conflicting_car_is_ejected_without_blocking_other_cars() {
    let mut w = FakeTrain::new(1_000);
    w.conflict_cars.insert("c1".into());
    MergeTrain::process_batch(
        &w,
        vec![
            car("c0", "", "app", "s0", 1_000),
            car("c1", "bugs", "bugs", "s1", 1_001),
            car("c2", "tools", "tools", "s2", 1_002),
        ],
    );
    assert!(matches!(
        w.read_result("c1"),
        Some(TrainResult::Conflict { .. })
    ));
    assert_eq!(w.checked_tips.borrow().as_slice(), [["c0", "c2"]]);
    assert_eq!(w.pushed.borrow().as_slice(), [["c0", "c2"]]);
    assert_eq!(
        w.shipped.borrow().as_slice(),
        [
            ("app".into(), "pushed999".into()),
            ("tools".into(), "pushed999".into()),
        ]
    );
}

#[test]
fn a_train_without_ci_sends_every_car_back_and_frees_the_lead() {
    let mut w = FakeTrain::new(1_000);
    w.no_ci = true;
    w.enqueue(&car("c1", "", "app", "s1", 1_000));
    let res = MergeTrain::join(&w, &car("c2", "bugs", "bugs", "s2", 1_001));
    assert_eq!(res, TrainResult::NoCi);
    assert_eq!(w.read_result("c1"), Some(TrainResult::NoCi));
    assert!(w.pushed.borrow().is_empty());
    assert!(!w.lead_taken.get());
}

#[test]
fn a_failed_push_hands_a_lone_car_its_checked_tip() {
    let mut w = FakeTrain::new(1_000);
    w.push_sha = String::new();
    let res = MergeTrain::join(&w, &car("c1", "", "app", "s1", 1_000));
    assert!(
        matches!(&res, TrainResult::Conflict { tip: Some(tip), .. } if tip == "main000+s1"),
        "{res:?}"
    );
}

#[test]
fn follower_recovers_without_spinning_when_leader_dies_mid_batch() {
    let w = FakeTrain::new(1_000);
    w.drop_on_enqueue.set(true);
    let res = MergeTrain::join(&w, &car("lost", "", "app", "slost", 1_000));
    assert_eq!(
        res,
        TrainResult::Shipped {
            sha: "pushed999".into()
        }
    );
    assert_eq!(w.checked_tips.borrow().as_slice(), [["lost"]]);
    assert_eq!(w.pushed.borrow().as_slice(), [["lost"]]);

    let mut broken = FakeTrain::new(1_000);
    broken.drop_on_enqueue.set(true);
    broken.drop_results = true;
    let res = MergeTrain::join(&broken, &car("broken", "", "app", "sbroken", 1_000));
    assert!(matches!(res, TrainResult::Conflict { .. }), "{res:?}");
    assert_eq!(broken.checked_tips.borrow().as_slice(), [["broken"]]);
}

fn real_car(lane: &str, folder: &str, sha: &str, title: &str, marks: &str, base: &str) -> TrainCar {
    TrainCar {
        id: format!("{folder}-1-{}", &sha[..7]),
        lane: lane.to_string(),
        folder: folder.to_string(),
        sha: sha.to_string(),
        title: title.to_string(),
        titles: vec![title.to_string()],
        branch: String::new(),
        queued_at: 1_000,
        pid: 1,
        marks: marks.to_string(),
        base: base.to_string(),
    }
}

fn commit_file(repo: &Path, path: &str, text: &str, subject: &str) -> String {
    let full = repo.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(&full, text).unwrap();
    queueworld::git(repo, &["add", path]);
    queueworld::git(repo, &["commit", "-q", "-m", subject]);
    queueworld::git(repo, &["rev-parse", "HEAD"])
}

fn read_mark(state: &Path, file: &str) -> String {
    let text = fs::read_to_string(state.join(file)).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    v["shipped"].as_str().unwrap().trim().to_string()
}

#[test]
fn real_train_marks_multi_car_shipped_updates_all_lane_marks_and_preserves_failed_queue_done() {
    let w = queueworld::ready("train-mark-shipped");
    queueworld::put(&w.q, "queued", "app", "a1", "App item.", json!({}), false);
    queueworld::put(&w.q, "queued", "bugs", "b1", "Bug item.", json!({}), true);

    let wt_app = w.tmp.join("wt-app");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_app.to_str().unwrap(),
            "origin/main",
        ],
    );
    let c1 = commit_file(&wt_app, "app.txt", "app\n", "App item. Does app.");
    let wt_bugs = w.tmp.join("wt-bugs");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_bugs.to_str().unwrap(),
            "origin/main",
        ],
    );
    let c2 = commit_file(&wt_bugs, "bugs.txt", "bug\n", "Bug item. Fixes bug.");

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    Flight::note_ship(&ship, &ship, "app", &c1, "App item.", None);
    Flight::note_ship(&ship, &ship, "bugs", &c2, "Bug item.", None);

    let train = TrainReal::of(&ship);
    let base = train.fetch_main();
    let car1 = real_car("", "app", &c1, "App item.", "", &base);
    let tip1 = train.stack_car(&base, &car1).unwrap();
    let car2 = real_car("bugs", "bugs", &c2, "Bug item.", "bugs", &base);
    let tip2 = train.stack_car(&tip1, &car2).unwrap();
    let stacked = vec![
        StackedCar {
            car: car1,
            tip: tip1,
        },
        StackedCar {
            car: car2,
            tip: tip2,
        },
    ];
    let Landed::Pushed(pushed) = train.push_tip(&stacked) else {
        panic!("push_tip must push");
    };
    let state = w.clone.join("dev/state");
    assert_eq!(read_mark(&state, "lane-app.json"), pushed);
    assert_eq!(read_mark(&state, "lane-bugs.json"), pushed);
    assert!(ship.flight("app").unwrap().pushed);
    assert_eq!(ship.flight("app").unwrap().sha, pushed);
    assert!(ship.flight("bugs").unwrap().pushed);
    assert_eq!(ship.flight("bugs").unwrap().sha, pushed);

    queueworld::put(&w.q, "done", "bugs", "b1", "Bug item.", json!({}), true);

    train.mark_shipped(&stacked, &pushed);
    assert!(ship.flight("app").is_none());
    let bugs_flight = ship.flight("bugs").expect("failed queue_done keeps flight");
    assert_eq!(queueworld::files(&w.q, "bugs"), ["b1.json"]);
    assert!(bugs_flight.pushed);
    assert_eq!(bugs_flight.sha, pushed);
    assert_eq!(bugs_flight.titles, ["Bug item."]);
}

#[test]
fn real_train_tools_checks_uses_live_prw_dev_without_cargo_build() {
    let w = queueworld::ready("train-tools-nocar");
    let ran_log = w.tmp.join("live-tools-check.log");
    let live_bin = Program::of(&w.q.tools);
    fs::create_dir_all(live_bin.parent().unwrap()).unwrap();
    fs::write(
        &live_bin,
        format!(
            "#!/bin/sh\necho \"$*\" >> \"{}\"\necho \"ALL BOARD CHECKS PASSED (fake)\"\n",
            ran_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&live_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let wt = w.tmp.join("wt-tools");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "tools/doc-edit",
            wt.to_str().unwrap(),
            "origin/main",
        ],
    );
    let sha = commit_file(&wt, "dev/board-window/src/a.rs", "\n", "Update the board");
    ci_checked(&w.clone, &sha);

    let mut ship = Ship::on(
        queueworld::queue_of(&w.clone),
        Lane::of("tools", "", "", ""),
    );
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let base = train.fetch_main();
    let mut car = real_car("tools", "tools", &sha, "Update the board", "tools", &base);
    car.branch = "tools/doc-edit".to_string();
    let tip = train.stack_car(&base, &car).unwrap();
    let check = train.check_tip(&[StackedCar { car, tip }], &|| false);
    assert_eq!(check, Ok(TrainCheck::Green));
    let ran = fs::read_to_string(&ran_log).unwrap_or_default();
    assert_eq!(ran, "run check --no-update strings\n");
    assert!(!ship.work.join("train/dev/board-window/target").exists());
}

#[test]
fn real_train_names_a_part_that_failed_then_passed_alone_in_flaky_log() {
    let w = queueworld::ready("train-flaky-part");
    let ran = w.tmp.join("ran");
    let program = Program::of(&w.q.tools);
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> \"{0}\"\n[ $(wc -l < \"{0}\") = 1 ] && {{ echo \"FAILED: types\"; exit 1; }}\nexit 0\n",
        ran.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let sha = commit_file(&w.clone, "dev/settle-mod/a.ts", "\n", "The mod");
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car = real_car("", "app", &sha, "The mod", "", &base);

    let check = train.check_tip(
        &[StackedCar {
            car,
            tip: sha.clone(),
        }],
        &|| false,
    );

    assert_eq!(check, Ok(TrainCheck::Green));
    assert_eq!(
        fs::read_to_string(&ran).unwrap(),
        "run check --no-update tests types plugin strings\nrun check --no-update types\n"
    );
    let flaky = fs::read_to_string(w.q.tools.join("state/flaky.log")).unwrap();
    assert!(
        flaky.ends_with(&format!(" {} check-part:types\n", &sha[..7])),
        "{flaky}"
    );
}

#[test]
fn a_ship_reads_from_the_train_that_the_dev_checks_failed_it() {
    let w = queueworld::ready("train-dev-result");
    let ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    let train = TrainReal::of(&ship);
    let failed = TrainResult::Failed {
        sha: "abc1234def".into(),
        bad: vec!["strings".into()],
        log: "/t/dev.log".into(),
        failing: Failing::Dev,
    };
    train.write_result("app-1-abc1234", &failed);
    assert_eq!(train.read_result("app-1-abc1234"), Some(failed));
}

#[test]
fn real_train_with_a_private_word_in_an_app_car_is_red_and_never_says_the_word() {
    let w = queueworld::ready("train-private-word");
    queueworld::searches_for(&w, "zorblax");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let sha = commit_file(&w.clone, "docs/note.md", "Zorblax pays\n", "A note");
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car = real_car("", "app", &sha, "A note", "", &base);

    let check = train.check_tip(&[StackedCar { car, tip: sha }], &|| false);

    let Ok(TrainCheck::Red { bad, log, .. }) = check else {
        panic!("a private word must stop the train: {check:?}");
    };
    assert_eq!(bad, ["strings"]);
    let found = fs::read_to_string(&log).unwrap();
    assert!(found.contains("docs/note.md:1:"), "{found}");
    let said = queueworld::log(&w.q);
    assert!(!said.to_lowercase().contains("zorblax"), "{said}");
}

#[test]
fn real_train_with_a_small_crate_s_car_asks_the_cloud_and_runs_no_cargo_here() {
    let w = queueworld::ready("train-small-crate");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    for file in [
        "dev/cargo-slot/src/call.rs",
        "dev/ticketboard/crates/ticketboard/src/pace.rs",
    ] {
        let sha = commit_file(&w.clone, file, "pub fn a() {}\n", "Small crate");
        let car = real_car("", "app", &sha, "Small crate", "", &base);
        let check = train.check_tip(&[StackedCar { car, tip: sha }], &|| false);
        assert_eq!(check, Ok(TrainCheck::NoCi), "{file}");
        assert!(!ship.work.join("train").exists(), "{file}");
    }
}

#[test]
fn real_train_stacks_dependent_cars_across_bisect_ejection_and_main_move() {
    let w = queueworld::ready("train-stacked-cars");
    let m0 = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);

    let wt = w.tmp.join("wt-stack");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            "origin/main",
        ],
    );
    let c1 = commit_file(&wt, "bad.txt", "bad1\n", "Bad one");
    let c2 = commit_file(&wt, "good.txt", "good2\n", "Good two");
    queueworld::git(&wt, &["checkout", "-q", "--detach", &c1]);
    let c3 = commit_file(&wt, "bad.txt", "bad1\nbad3\n", "Depends on bad");

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;

    let train = TrainReal::of(&ship);
    let car1 = real_car("", "app", &c1, "Bad one", "", &m0);
    let car2 = real_car("", "app", &c2, "Good two", "", &m0);
    let car3 = real_car("", "app", &c3, "Depends on bad", "", &m0);
    train.enqueue(&car1);
    train.enqueue(&car2);
    train.enqueue(&car3);
    let _ = train.dequeue_batch(3);

    let tip_without_c1 = train
        .stack_car(&m0, &car2)
        .expect("independent car2 stacks");
    let tree_files = queueworld::git(&w.clone, &["ls-tree", "-r", "--name-only", &tip_without_c1]);
    assert!(tree_files.lines().any(|f| f == "good.txt"), "{tree_files}");
    assert!(!tree_files.lines().any(|f| f == "bad.txt"), "{tree_files}");
    assert!(!ship.is_ancestor(&c1, &tip_without_c1));
    assert!(
        train.stack_car(&m0, &car3).is_none(),
        "dependent car3 must conflict instead of dragging c1"
    );

    let train2 = TrainReal::of(&ship);
    let base = train2.fetch_main();
    let t1 = train2.stack_car(&base, &car1).unwrap();
    let t2 = train2.stack_car(&t1, &car2).unwrap();
    let stacked = vec![
        StackedCar { car: car1, tip: t1 },
        StackedCar { car: car2, tip: t2 },
    ];
    let other = queueworld::second(&w);
    let m1 = commit_file(&other.branch.repo, "other.txt", "other\n", "Main moved");
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let Landed::Pushed(pushed) = train2.push_tip(&stacked) else {
        panic!("restack after main moved must succeed");
    };
    let origin_main = queueworld::git(&w.origin, &["rev-parse", "main"]);
    assert_eq!(pushed, origin_main);
    let files_on_main = queueworld::git(&w.origin, &["ls-tree", "-r", "--name-only", "main"]);
    for expected in ["other.txt", "bad.txt", "good.txt"] {
        assert!(
            files_on_main.lines().any(|f| f == expected),
            "missing {expected} in {files_on_main}"
        );
    }
    let count = queueworld::git(&w.origin, &["rev-list", "--count", &format!("{m1}..main")]);
    assert_eq!(count, "2");
}

#[test]
fn join_logs_train_wait_once_when_lead_is_held() {
    let w = FakeTrain::new(1_000);
    w.lead_taken.set(true);
    w.sleep_results.borrow_mut().extend([
        None,
        Some((
            "c1".to_string(),
            TrainResult::Shipped {
                sha: "pushed999".to_string(),
            },
        )),
    ]);
    let res = MergeTrain::join(&w, &car("c1", "bugs", "bugs", "sha1234567", 1_000));
    assert_eq!(
        res,
        TrainResult::Shipped {
            sha: "pushed999".to_string()
        }
    );
    assert_eq!(w.slept.borrow().len(), 2);
    assert_eq!(
        w.said.borrow().as_slice(),
        ["  sha1234 waits for the merge train"]
    );
}

#[test]
fn merge_train_records_wait_train_child_spans_under_ship() {
    let follower = FakeTrain::new(1_000);
    follower.lead_taken.set(true);
    follower.sleep_results.borrow_mut().extend([
        None,
        Some((
            "c1".to_string(),
            TrainResult::Shipped {
                sha: "pushed999".to_string(),
            },
        )),
    ]);
    let (res, lines) = crate::common::traced("train-lead-span", || {
        let ship = tracing::info_span!(target: "prw_test", "ship", item = "Train item");
        ship.in_scope(|| {
            MergeTrain::join(&follower, &car("c1", "bugs", "bugs", "sha1234567", 1_000))
        })
    });
    assert_eq!(
        res,
        TrainResult::Shipped {
            sha: "pushed999".to_string()
        }
    );
    let [wait, ship] = lines.as_slice() else {
        panic!("{lines:?}")
    };
    assert_eq!((wait.name.as_str(), ship.name.as_str()), ("wait", "ship"));
    assert_eq!(wait.parent.as_ref(), Some(&ship.id));
    assert_eq!(wait.fields["for"], "train");
    assert_eq!(wait.fields["what"], "lead");
    assert_eq!(wait.fields["item"], "Train item");

    let leader = FakeTrain::new(1_000);
    let (res, lines) = crate::common::traced("train-coalesce-span", || {
        let ship = tracing::info_span!(target: "prw_test", "ship", item = "Coalesce item");
        ship.in_scope(|| MergeTrain::join(&leader, &car("c2", "bugs", "bugs", "sha7654321", 1_000)))
    });
    assert_eq!(
        res,
        TrainResult::Shipped {
            sha: "pushed999".to_string()
        }
    );
    let [wait, ship] = lines.as_slice() else {
        panic!("{lines:?}")
    };
    assert_eq!((wait.name.as_str(), ship.name.as_str()), ("wait", "ship"));
    assert_eq!(wait.parent.as_ref(), Some(&ship.id));
    assert_eq!(wait.fields["for"], "train");
    assert_eq!(wait.fields["what"], "coalesce");
    assert_eq!(wait.fields["item"], "Coalesce item");
}

#[test]
fn real_train_stack_car_auto_merges_changelog() {
    let w = queueworld::ready("train-stack-changelog");
    let attrs = w.q.tools.join("runner/changelog.attributes");
    fs::create_dir_all(attrs.parent().unwrap()).unwrap();
    fs::write(&attrs, "CHANGELOG.md merge=changelog\n").unwrap();
    let live_bin = Program::of(&w.q.tools);
    fs::create_dir_all(live_bin.parent().unwrap()).unwrap();
    fs::write(
        &live_bin,
        "#!/bin/sh\nif [ \"$2\" = \"changelog-merge\" ]; then\n  cat \"$5\" >> \"$4\"\n  exit 0\nfi\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&live_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let other = queueworld::second(&w);
    let base_sha = commit_file(
        &other.branch.repo,
        "CHANGELOG.md",
        "## Unreleased\n",
        "Seed changelog",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);
    queueworld::git(&w.clone, &["fetch", "-q", "origin"]);

    let wt1 = w.tmp.join("wt-cl1");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt1.to_str().unwrap(),
            &base_sha,
        ],
    );
    let c1 = commit_file(
        &wt1,
        "CHANGELOG.md",
        "## Unreleased\n- First entry\n",
        "First entry",
    );

    let wt2 = w.tmp.join("wt-cl2");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt2.to_str().unwrap(),
            &base_sha,
        ],
    );
    let c2 = commit_file(
        &wt2,
        "CHANGELOG.md",
        "## Unreleased\n- Second entry\n",
        "Second entry",
    );

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let base = train.fetch_main();
    let car1 = real_car("", "app", &c1, "First entry", "", &base);
    let tip1 = train.stack_car(&base, &car1).expect("car1 stacks");
    let car2 = real_car("bugs", "bugs", &c2, "Second entry", "bugs", &base);
    let tip2 = train
        .stack_car(&tip1, &car2)
        .expect("car2 auto-merges CHANGELOG.md via Clash::drivers");
    let merged = queueworld::git(&w.clone, &["show", &format!("{tip2}:CHANGELOG.md")]);
    assert!(merged.contains("- First entry"), "{merged}");
    assert!(merged.contains("- Second entry"), "{merged}");
}

#[test]
fn real_train_push_tip_restacks_under_the_landing_lock_and_not_the_ship_lock() {
    let w = queueworld::ready("train-restack-unlock");
    let attrs = w.q.tools.join("runner/changelog.attributes");
    fs::create_dir_all(attrs.parent().unwrap()).unwrap();
    fs::write(&attrs, "CHANGELOG.md merge=changelog\n").unwrap();
    let state = w.clone.join("dev/state");
    let lock_log = w.tmp.join("restack-lock.log");
    let live_bin = Program::of(&w.q.tools);
    fs::create_dir_all(live_bin.parent().unwrap()).unwrap();
    fs::write(
        &live_bin,
        format!(
            "#!/bin/sh\nif [ \"$2\" = \"changelog-merge\" ]; then\n  for lock in ship landing; do [ -d \"{}/.$lock.lock\" ] && echo $lock >> \"{}\"; done\n  cat \"$5\" >> \"$4\"\n  exit 0\nfi\nexit 1\n",
            state.display(),
            lock_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&live_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let other = queueworld::second(&w);
    let base_sha = commit_file(
        &other.branch.repo,
        "CHANGELOG.md",
        "## Unreleased\n",
        "Seed changelog",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);
    queueworld::git(&w.clone, &["fetch", "-q", "origin"]);

    let wt = w.tmp.join("wt-restack");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &base_sha,
        ],
    );
    let c1 = commit_file(
        &wt,
        "CHANGELOG.md",
        "## Unreleased\n- Car entry\n",
        "Car entry",
    );

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let base = train.fetch_main();
    let car1 = real_car("", "app", &c1, "Car entry", "", &base);
    let tip1 = train.stack_car(&base, &car1).expect("car1 stacks");
    let stacked = vec![StackedCar {
        car: car1,
        tip: tip1,
    }];

    commit_file(
        &other.branch.repo,
        "CHANGELOG.md",
        "## Unreleased\n- Main moved entry\n",
        "Main moved",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let Landed::Pushed(pushed) = train.push_tip(&stacked) else {
        panic!("push_tip restacks and pushes");
    };
    assert_eq!(pushed, queueworld::git(&w.origin, &["rev-parse", "main"]));
    let seen = fs::read_to_string(&lock_log).unwrap_or_default();
    assert_eq!(seen.trim(), "landing");
    assert!(!state.join(".landing.lock").exists());
}

#[test]
fn real_train_boards_only_the_cars_it_takes_out_itself_and_none_that_is_red_alone() {
    let w = queueworld::ready("train-own-results");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let state = w.clone.join("dev/state");
    let on = |folder: &str, pid: u32| TrainCar {
        pid,
        ..real_car("", folder, &base, "A title", "", "")
    };
    let gone = 99_999_999;
    let (left, good) = (on("left", 1), on("good", 1));
    let (red, dead) = (on("red", 1), on("dead", gone));
    let late = on("late", gone);
    for car in [&left, &good, &red, &dead, &late] {
        train.enqueue(car);
    }
    let queued: Vec<String> = fs::read_dir(state.join("train"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(queued.len(), 5, "{queued:?}");
    assert!(
        !queued.iter().any(|name| name.contains(".tmp")),
        "{queued:?}"
    );
    let file = |car: &TrainCar| state.join(format!("train-own/{}.json", car.id));
    fs::create_dir_all(state.join("train-own")).unwrap();
    let checks = json!({"app": true, "guard": false, "devboard": false, "crates": []});
    let saved = json!({"Red": {"bad": ["x y"], "log": "/t/x.log", "checks": checks}});
    for car in [&red, &dead] {
        fs::write(file(car), saved.to_string()).unwrap();
    }
    fs::write(file(&late), "\"Running\"").unwrap();
    assert_eq!(train.own_of(&late), None, "its ship is dead");
    let Some(Own::Red(fail)) = train.own_of(&red) else {
        panic!("red is not red");
    };
    assert_eq!(
        (fail.bad, fail.log),
        (vec!["x y".into()], "/t/x.log".into())
    );
    assert!(matches!(fail.failing, Failing::Cargo(checks) if checks.app));

    assert!(train.take_out(&left));
    assert!(!train.take_out(&left));
    let batch = train.dequeue_batch(6);
    let ids: Vec<&str> = batch.iter().map(|car| car.folder.as_str()).collect();
    assert_eq!(ids, ["good", "late"]);
    assert!(!train.take_out(&good), "the leader owns it");
    assert!(file(&red).exists() && train.take_out(&red));
    assert!(!file(&dead).exists() && !train.take_out(&dead));
}

#[test]
fn a_lock_of_a_dead_process_is_free_and_one_of_a_live_process_is_not() {
    let dir = std::env::temp_dir().join(format!("prw-trylock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let lock = dir.join(".own-1.lock");
    fs::create_dir_all(&lock).unwrap();
    fs::write(lock.join("pid"), "1").unwrap();
    assert!(!TryLock::take(&lock));
    TryLock::free(&lock);
    assert!(lock.exists(), "another process holds it");
    fs::write(lock.join("pid"), "99999999").unwrap();
    assert!(TryLock::take(&lock));
    assert!(!TryLock::take(&lock));
    TryLock::free(&lock);
    assert!(!lock.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn real_train_check_tip_keeps_ci_checked_after_clean_replay() {
    let w = queueworld::ready("train-ci-replay");
    queueworld::passes_dev_checks(&w.clone);
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);

    let wt = w.tmp.join("wt-ci");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &base,
        ],
    );
    let c1 = commit_file(&wt, "crates/core/src/a.rs", "pub fn a() {}\n", "Add a");
    let tree = queueworld::git(&w.clone, &["rev-parse", &format!("{c1}^{{tree}}")]);
    let mark = queueworld::git(
        &w.clone,
        &[
            "commit-tree",
            &tree,
            "-p",
            &c1,
            "-m",
            &format!("CHECKED {tree}\nREADY"),
        ],
    );
    queueworld::git(
        &w.clone,
        &[
            "update-ref",
            &format!("refs/ci-checked/{}", &c1[..7]),
            &mark,
        ],
    );

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let mut car1 = real_car("", "app", &c1, "Add a", "", &base);
    train.own_start(&car1);
    assert_eq!(train.own_of(&car1), Some(Own::Green));
    let lone = StackedCar {
        car: car1.clone(),
        tip: c1.clone(),
    };
    assert_eq!(train.check_tip(&[lone], &|| false), Ok(TrainCheck::Green));
    let mut foreign = car1.clone();
    foreign.pid = 1;
    train.own_end(&foreign);
    let mark = w
        .clone
        .join(format!("dev/state/train-own/{}.stop", car1.id));
    assert!(mark.exists(), "the leader leaves a stop mark for its ship");
    car1.pid = std::process::id();
    train.own_end(&car1);
    assert_eq!(train.own_of(&car1), None);

    let other = queueworld::second(&w);
    commit_file(&other.branch.repo, "docs/note.md", "# Note\n", "Docs move");
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);
    let moved_main = train.fetch_main();
    let tip1 = train
        .stack_car(&moved_main, &car1)
        .expect("replays onto moved main");
    assert_ne!(tip1, c1);
    let check = train.check_tip(
        &[StackedCar {
            car: car1,
            tip: tip1,
        }],
        &|| false,
    );
    assert_eq!(check, Ok(TrainCheck::Green));
}

#[test]
fn a_ship_ends_its_own_check_when_the_leader_of_another_process_takes_it_alone() {
    let w = queueworld::ready("train-own-stop");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    ci_checked(&w.clone, &base);
    let ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    let train = TrainReal::of(&ship);
    let car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &base, "A title", "", &base)
    };
    train.own_start(&car);
    assert_eq!(train.own_of(&car), Some(Own::Green));
    let leader = TrainCar {
        pid: 1,
        ..car.clone()
    };
    train.own_end(&leader);
    assert_eq!(train.own_of(&car), None, "the ship ended its own check");
    let own = w.clone.join("dev/state/train-own");
    assert!(!own.join(format!("{}.json", car.id)).exists());
    assert!(!own.join(format!("{}.stop", car.id)).exists());
    train.own_start(&car);
    assert_eq!(train.own_of(&car), None, "it starts nothing again");
}

#[test]
fn the_trains_result_for_a_car_clears_its_stop_mark() {
    let w = queueworld::ready("train-own-stop-result");
    let ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    let train = TrainReal::of(&ship);
    let own = w.clone.join("dev/state/train-own");
    fs::create_dir_all(&own).unwrap();
    let mark = own.join("app-1-abcdef0.stop");
    fs::write(&mark, "").unwrap();
    train.write_result(
        "app-1-abcdef0",
        &TrainResult::Shipped {
            sha: "pushed1".into(),
        },
    );
    assert!(!mark.exists(), "the mark never outlives its car");
    assert!(train.read_result("app-1-abcdef0").is_some());
}

fn ci_checked(repo: &Path, sha: &str) {
    let tree = queueworld::git(repo, &["rev-parse", &format!("{sha}^{{tree}}")]);
    let mark = queueworld::git(
        repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            sha,
            "-m",
            &format!("CHECKED {tree}\nREADY"),
        ],
    );
    queueworld::git(
        repo,
        &[
            "update-ref",
            &format!("refs/ci-checked/{}", &sha[..7]),
            &mark,
        ],
    );
}

#[test]
fn real_train_check_tip_asks_for_the_full_check_again_when_main_moved_by_code() {
    let w = queueworld::ready("train-ci-code-moved");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let wt = w.tmp.join("wt-code");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &base,
        ],
    );
    let c1 = commit_file(&wt, "crates/core/src/a.rs", "pub fn a() {}\n", "Add a");
    ci_checked(&w.clone, &c1);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car1 = real_car("", "app", &c1, "Add a", "", &base);
    let other = queueworld::second(&w);
    commit_file(
        &other.branch.repo,
        "crates/core/src/b.rs",
        "pub fn b() {}\n",
        "Code moves",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);
    let moved_main = train.fetch_main();
    let tip1 = train
        .stack_car(&moved_main, &car1)
        .expect("replays onto moved main");
    assert_ne!(tip1, c1);

    let check = train.check_tip(
        &[StackedCar {
            car: car1,
            tip: tip1,
        }],
        &|| false,
    );
    assert_eq!(check, Ok(TrainCheck::NoCi));
    assert!(!ship.work.join("fix").exists(), "a short check ran here");
}

#[test]
fn real_train_check_tip_asks_for_the_full_check_when_git_cannot_list_the_trains_files() {
    let w = queueworld::ready("train-unread-diff");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let gone = "0123456789abcdef0123456789abcdef01234567";
    let car = real_car("", "app", gone, "Gone", "", &base);
    let check = train.check_tip(
        &[StackedCar {
            car,
            tip: gone.to_string(),
        }],
        &|| false,
    );
    assert_eq!(check, Ok(TrainCheck::NoCi));
    assert_eq!(
        ship.said.borrow().as_slice(),
        [format!(
            "  git could not list the files of origin/main...{gone}: read as every file changed"
        )]
    );
}

#[test]
fn real_train_check_tip_ignores_commits_landed_on_main_after_branch_off() {
    let w = queueworld::ready("train-three-dot-diff");
    queueworld::passes_dev_checks(&w.clone);
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let wt = w.tmp.join("wt-docs");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &base,
        ],
    );
    let c1 = commit_file(&wt, "docs/note.md", "# Note\n", "Docs only");

    let other = queueworld::second(&w);
    commit_file(
        &other.branch.repo,
        "dev/board-window/src/extra.rs",
        "pub fn extra() {}\n",
        "Board moves on main",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    train.fetch_main();
    let car = real_car("", "tools", &c1, "Docs only", "", &base);
    let check = train.check_tip(&[StackedCar { car, tip: c1 }], &|| false);
    assert_eq!(check, Ok(TrainCheck::Green));
}

#[test]
fn own_start_claims_slot_before_pre_check_and_frees_on_failure() {
    use prw_dev::ship::cicheck::OWN_BRANCHES;
    use prw_dev::ship::trylock::TryLock;

    let w = queueworld::ready("train-own-slot-order");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let wt = w.tmp.join("wt-own");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &base,
        ],
    );
    fs::write(
        wt.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/core\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    fs::create_dir_all(wt.join("crates/core/src")).unwrap();
    fs::write(
        wt.join("crates/core/Cargo.toml"),
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(wt.join("crates/core/src/lib.rs"), "pub fn a( ){}\n").unwrap();
    queueworld::git(
        &wt,
        &[
            "add",
            "Cargo.toml",
            "crates/core/Cargo.toml",
            "crates/core/src/lib.rs",
        ],
    );
    queueworld::git(&wt, &["commit", "-q", "-m", "Add a"]);
    let c1 = queueworld::git(&wt, &["rev-parse", "HEAD"]);
    let gh = github_like_origin(&w);
    let _ = gh;

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &c1, "Add a", "", &base)
    };

    let state = prw_dev::cmds::devhome::DevHome::of(&ship.q.tools).join("state");
    let locks: Vec<std::path::PathBuf> = OWN_BRANCHES
        .iter()
        .map(|branch| {
            let name = branch.rsplit('/').next().unwrap();
            state.join(format!(".{name}.lock"))
        })
        .collect();
    for lock in &locks {
        assert!(TryLock::take(lock));
    }

    train.own_start(&car);
    assert!(
        !ship.work.join("fix").exists(),
        "pre-check must not run while all own slots are busy"
    );
    assert_eq!(train.own_of(&car), None);

    TryLock::free(&locks[0]);
    train.own_start(&car);
    assert!(
        ship.work.join("fix").exists(),
        "pre-check runs once a slot is claimed"
    );
    assert!(matches!(train.own_of(&car), Some(Own::Red(_))));
    assert!(
        TryLock::take(&locks[0]),
        "slot lock must be freed when pre-check fails"
    );
    for lock in &locks {
        TryLock::free(lock);
    }
}

#[test]
fn real_train_push_tip_checks_the_restacked_tip_in_full_when_main_moved_by_code_and_frees_the_door()
{
    let w = queueworld::ready("train-push-code-moved");
    let base = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let wt = w.tmp.join("wt-push-code");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &base,
        ],
    );
    let c1 = commit_file(&wt, "crates/core/src/a.rs", "pub fn a() {}\n", "Add a");
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car1 = real_car("", "app", &c1, "Add a", "", &base);
    let tip1 = train.stack_car(&base, &car1).expect("car stacks");
    let stacked = vec![StackedCar {
        car: car1,
        tip: tip1.clone(),
    }];
    let other = queueworld::second(&w);
    let moved = commit_file(
        &other.branch.repo,
        "crates/core/src/b.rs",
        "pub fn b() {}\n",
        "Code moves",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let Landed::Rechecked {
        stacked: restacked,
        checked,
    } = train.push_tip(&stacked)
    else {
        panic!("a move of code needs the full check of the new tip");
    };
    assert_eq!(checked, Ok(TrainCheck::NoCi));
    assert_eq!(restacked.len(), 1);
    assert_ne!(restacked[0].tip, tip1);
    assert!(ship.is_ancestor(&moved, &restacked[0].tip));
    assert_eq!(queueworld::git(&w.origin, &["rev-parse", "main"]), moved);
    assert!(!w.clone.join("dev/state/.landing.lock").exists());
}

#[test]
fn proven_waiting_car_on_main_tip_lands_before_bisect() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("b".into());
    w.bases.insert("sc12345".into(), "main000".into());
    w.own.borrow_mut().insert("c".into(), Own::Green);
    w.enqueue(&car("c", "bugs", "bugs", "sc12345", 1_002));
    MergeTrain::process_batch(
        &w,
        vec![
            car("a", "", "app", "sa", 1_000),
            car("b", "refactor", "refactor", "sb", 1_001),
        ],
    );
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c"], vec!["a"]]);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["a", "b"], vec!["c"], vec!["a", "b"], vec!["a"],]
    );
    assert_eq!(
        w.stacked_on.borrow().as_slice(),
        [
            ("a".into(), "main000".into()),
            ("b".into(), "main000+sa".into()),
            ("a".into(), "pushed999".into()),
            ("b".into(), "pushed999+sa".into()),
        ]
    );
    assert_eq!(
        w.said.borrow().as_slice(),
        ["  sc12345 is green on main's tip, lands before the bisect"]
    );
    assert_eq!(
        w.read_result("c"),
        Some(TrainResult::Shipped {
            sha: "pushed999".into()
        })
    );
    assert!(matches!(
        w.read_result("b"),
        Some(TrainResult::Failed { ref sha, .. }) if sha == "sb"
    ));
    assert_eq!(
        w.read_result("a"),
        Some(TrainResult::Shipped {
            sha: "pushed999".into()
        })
    );
}

#[test]
fn proven_stacked_car_on_main_tip_lands_before_bisect() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("b".into());
    w.bases.insert("sc12345".into(), "main000".into());
    w.own.borrow_mut().insert("c".into(), Own::Green);
    MergeTrain::process_batch(
        &w,
        vec![
            car("a", "", "app", "sa", 1_000),
            car("b", "refactor", "refactor", "sb", 1_001),
            car("c", "bugs", "bugs", "sc12345", 1_002),
        ],
    );
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c"], vec!["a"]]);
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [vec!["a", "b", "c"], vec!["c"], vec!["a", "b"], vec!["a"],]
    );
    assert_eq!(
        w.said.borrow().as_slice(),
        ["  sc12345 is green on main's tip, lands before the bisect"]
    );
    assert_eq!(
        w.read_result("c"),
        Some(TrainResult::Shipped {
            sha: "pushed999".into()
        })
    );
    assert!(matches!(
        w.read_result("b"),
        Some(TrainResult::Failed { ref sha, .. }) if sha == "sb"
    ));
    assert_eq!(
        w.read_result("a"),
        Some(TrainResult::Shipped {
            sha: "pushed999".into()
        })
    );
}

#[test]
fn proven_waiting_car_on_older_main_is_not_taken_before_bisect() {
    let mut w = FakeTrain::new(1_000);
    w.failing_cars.insert("c2".into());
    w.bases.insert("swait".into(), "older_main".into());
    w.own.borrow_mut().insert("wait".into(), Own::Green);
    w.enqueue(&car("wait", "bugs", "bugs", "swait", 1_004));
    let cars = vec![
        car("c0", "", "app", "s0", 1_000),
        car("c1", "bugs", "bugs", "s1", 1_001),
        car("c2", "refactor", "refactor", "s2", 1_002),
        car("c3", "tools", "tools", "s3", 1_003),
    ];
    MergeTrain::process_batch(&w, cars);
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c0", "c1"], vec!["c3"]]);
    assert!(w.read_result("wait").is_none());
    assert!(w.said.borrow().is_empty());
    assert!(matches!(
        w.read_result("c2"),
        Some(TrainResult::Failed { ref sha, .. }) if sha == "s2"
    ));
    for id in ["c0", "c1", "c3"] {
        assert_eq!(
            w.read_result(id),
            Some(TrainResult::Shipped {
                sha: "pushed999".into()
            })
        );
    }
}

#[test]
fn waiting_car_with_running_or_no_own_check_is_not_taken_before_bisect() {
    for own_state in [Some(Own::Running), None] {
        let mut w = FakeTrain::new(1_000);
        w.failing_cars.insert("b".into());
        w.bases.insert("sc".into(), "main000".into());
        if let Some(state) = own_state {
            w.own.borrow_mut().insert("c".into(), state);
        }
        w.enqueue(&car("c", "bugs", "bugs", "sc", 1_002));
        MergeTrain::process_batch(
            &w,
            vec![
                car("a", "", "app", "sa", 1_000),
                car("b", "refactor", "refactor", "sb", 1_001),
            ],
        );
        assert_eq!(w.pushed.borrow().as_slice(), [vec!["a"]]);
        assert_eq!(
            w.checked_tips.borrow().as_slice(),
            [vec!["a", "b"], vec!["a"]]
        );
        assert!(w.read_result("c").is_none());
        assert!(w.said.borrow().is_empty());
        assert!(matches!(
            w.read_result("b"),
            Some(TrainResult::Failed { ref sha, .. }) if sha == "sb"
        ));
    }
}

#[test]
fn real_train_lands_proven_car_on_main_tip_before_bisect_and_skips_after_main_move() {
    let w = queueworld::ready("train-proven-tip");
    let live_bin = Program::of(&w.q.tools);
    fs::create_dir_all(live_bin.parent().unwrap()).unwrap();
    fs::write(
        &live_bin,
        "#!/bin/sh\ngrep -q Bad work.md && exit 1\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&live_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let m0 = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let wt_bad = w.tmp.join("wt-bad");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "tools/bad-doc",
            wt_bad.to_str().unwrap(),
            &m0,
        ],
    );
    let bad_sha = commit_file(&wt_bad, "dev/work.md", "# Bad\n", "Bad tools doc");

    let wt_cure = w.tmp.join("wt-cure");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_cure.to_str().unwrap(),
            &m0,
        ],
    );
    let cure_sha = commit_file(
        &wt_cure,
        "crates/core/src/cure.rs",
        "pub fn cure() {}\n",
        "Cure on main tip",
    );
    ci_checked(&w.clone, &cure_sha);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);

    let cure_car = real_car("", "app", &cure_sha, "Cure on main tip", "", &m0);
    train.own_start(&cure_car);
    assert_eq!(train.own_of(&cure_car), Some(Own::Green));
    train.enqueue(&cure_car);

    let mut bad_car = real_car("tools", "tools", &bad_sha, "Bad tools doc", "tools", &m0);
    bad_car.branch = "tools/bad-doc".to_string();

    MergeTrain::process_batch(&train, vec![bad_car]);
    assert_eq!(queueworld::git(&w.origin, &["rev-parse", "main"]), cure_sha);
    assert_eq!(
        train.read_result(&cure_car.id),
        Some(TrainResult::Shipped {
            sha: cure_sha.clone()
        })
    );

    let wt_late = w.tmp.join("wt-late");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_late.to_str().unwrap(),
            &cure_sha,
        ],
    );
    let late_sha = commit_file(
        &wt_late,
        "crates/core/src/late.rs",
        "pub fn late() {}\n",
        "Checked before main moved",
    );
    ci_checked(&w.clone, &late_sha);
    let late_car = real_car(
        "",
        "app",
        &late_sha,
        "Checked before main moved",
        "",
        &cure_sha,
    );
    let late_train = TrainReal::of(&ship);
    late_train.own_start(&late_car);
    assert_eq!(late_train.own_of(&late_car), Some(Own::Green));
    train.enqueue(&late_car);

    let other = queueworld::second(&w);
    let moved = commit_file(
        &other.branch.repo,
        "crates/core/src/moved.rs",
        "pub fn moved() {}\n",
        "Main moved",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let fresh_main = train.fetch_main();
    assert_eq!(fresh_main, moved);
    assert!(train.proven_on(&fresh_main, &[]).is_none());
}

#[test]
fn real_train_proves_a_waiting_car_only_when_its_own_check_is_green() {
    let w = queueworld::ready("train-proven-green");
    let main = queueworld::git(&w.clone, &["rev-parse", "origin/main"]);
    let wt = w.tmp.join("wt-wait");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &main,
        ],
    );
    let sha = commit_file(
        &wt,
        "crates/core/src/wait.rs",
        "pub fn wait() {}\n",
        "Waits",
    );
    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let waiting = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &sha, "Waits", "", &main)
    };
    train.enqueue(&waiting);
    let own_dir = w.clone.join("dev/state/train-own");
    fs::create_dir_all(&own_dir).unwrap();
    let saved = own_dir.join(format!("{}.json", waiting.id));
    let checks = json!({"app": true, "guard": false, "devboard": false, "crates": []});
    let red = json!({"Red": {"bad": ["wait"], "log": "/t/wait.log", "checks": checks}});

    fs::write(&saved, "\"Running\"").unwrap();
    assert_eq!(train.proven_on(&main, &[]).map(|s| s.car.id), None);
    fs::write(&saved, red.to_string()).unwrap();
    assert_eq!(train.proven_on(&main, &[]).map(|s| s.car.id), None);
    fs::remove_file(&saved).unwrap();
    assert_eq!(train.proven_on(&main, &[]).map(|s| s.car.id), None);
    fs::write(&saved, "\"Green\"").unwrap();
    assert_eq!(
        train.proven_on(&main, &[]).map(|s| s.car.id),
        Some(waiting.id)
    );
}

#[test]
fn a_red_car_is_red_alone_only_with_another_car_stacked() {
    let w = FakeTrain::new(1_000);
    w.own.borrow_mut().extend([
        ("c1".to_string(), red_alone("c1")),
        ("c2".to_string(), Own::Running),
        ("c3".to_string(), Own::Green),
    ]);
    let stacked: Vec<StackedCar> = four_cars()
        .into_iter()
        .map(|car| StackedCar {
            tip: car.sha.clone(),
            car,
        })
        .collect();
    assert!(!w.a_car_is_red_alone(&stacked[..1]));
    assert!(w.a_car_is_red_alone(&stacked[..2]));
    assert!(!w.a_car_is_red_alone(&stacked[1..]));
}

#[test]
fn train_check_ci_stops_before_ci_when_quick_fails() {
    let mut w = shipkit::kit();
    w.cargos = vec![vec!["clippy".into()]];
    w.ci_checks = vec![CiOutcome::Green {
        tree: "tree1".into(),
    }];
    let mac_checks = Checks {
        app: true,
        platform: prw_dev::ship::cargo::Platform::MacOs,
        ..Default::default()
    };
    let red = shipkit::with_kit(&mut w, |c| {
        TrainReal::check_ci(c, c, c, "tip1", mac_checks.clone(), &|| false)
    });
    assert_eq!(
        red,
        Ok(TrainCheck::Red {
            bad: vec!["clippy".into()],
            log: "/t/sessions/cargo.log".into(),
            failing: Failing::Cargo(Box::new(mac_checks.clone())),
        })
    );
    assert!(w.ci_calls.is_empty(), "{:?}", w.ci_calls);
    assert_eq!(w.steps_of("cargo"), ["cargo quick tip1"]);

    let mut ok = shipkit::kit();
    ok.ci_checks = vec![CiOutcome::Green {
        tree: "tree2".into(),
    }];
    let green = shipkit::with_kit(&mut ok, |c| {
        TrainReal::check_ci(c, c, c, "tip2", mac_checks, &|| false)
    });
    assert_eq!(green, Ok(TrainCheck::Green));
    assert_eq!(ok.ci_calls, ["tip2"]);
    assert_eq!(ok.steps_of("cargo"), ["cargo quick tip2"]);

    let mut linux = shipkit::kit();
    linux.ci_checks = vec![CiOutcome::Green {
        tree: "tree3".into(),
    }];
    let linux_checks = Checks {
        app: true,
        ..Default::default()
    };
    let linux_green = shipkit::with_kit(&mut linux, |c| {
        TrainReal::check_ci(c, c, c, "tip3", linux_checks, &|| false)
    });
    assert_eq!(linux_green, Ok(TrainCheck::Green));
    assert_eq!(linux.ci_calls, ["tip3"]);
    assert_eq!(linux.steps_of("cargo"), ["cargo fmt tip3"]);
}

#[test]
fn own_quick_check_returns_red_before_own_start() {
    let mut w = shipkit::kit();
    w.cargos = vec![vec!["fmt".into()]];
    let checks = Checks {
        app: true,
        ..Default::default()
    };
    let red = shipkit::with_kit(&mut w, |c| OwnReal::quick_for_own(c, c, c, "car1", &checks));
    assert_eq!(
        red,
        Err(Some(Own::Red(RedFail {
            bad: vec!["fmt".into()],
            log: "/t/sessions/cargo.log".into(),
            failing: Failing::Cargo(Box::new(checks.clone())),
        })))
    );
    assert!(w.ci_calls.is_empty(), "{:?}", w.ci_calls);
    assert_eq!(w.steps_of("cargo"), ["cargo fmt car1"]);

    let mut ok = shipkit::kit();
    let passed = shipkit::with_kit(&mut ok, |c| {
        OwnReal::quick_for_own(c, c, c, "car2", &checks)
    });
    assert_eq!(passed, Ok(()));
    assert_eq!(ok.steps_of("cargo"), ["cargo fmt car2"]);
}

#[test]
fn own_quick_check_skips_when_slots_busy_and_records_quick_checked_on_pass() {
    let checks = Checks {
        app: true,
        platform: prw_dev::ship::cargo::Platform::MacOs,
        ..Default::default()
    };

    let mut busy = shipkit::kit();
    busy.busy_slots = 2;
    let skipped = shipkit::with_kit(&mut busy, |c| {
        OwnReal::quick_for_own(c, c, c, "car-busy", &checks)
    });
    assert_eq!(skipped, Ok(()));
    assert!(
        busy.quick_checked.is_empty(),
        "skipped quick check must not mark quick_checked: {:?}",
        busy.quick_checked
    );

    let mut free = shipkit::kit();
    let passed = shipkit::with_kit(&mut free, |c| {
        OwnReal::quick_for_own(c, c, c, "car-free", &checks)
    });
    assert_eq!(passed, Ok(()));
    assert_eq!(free.steps_of("cargo"), ["cargo quick car-free"]);
    assert_eq!(free.quick_checked, ["car-free"]);

    let repeat = shipkit::with_kit(&mut free, |c| {
        OwnReal::quick_for_own(c, c, c, "car-free", &checks)
    });
    assert_eq!(repeat, Ok(()));
    assert_eq!(
        free.steps_of("cargo"),
        ["cargo quick car-free"],
        "already quick_checked sha must not rerun quick"
    );
}

#[test]
fn train_skips_quick_crate_tests_for_own_running_or_quick_checked_car_unless_two_cars_share_crate()
{
    use prw_dev::ship::cargo::Cargo;
    use prw_dev::ship::steps::Steps;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    let mut tip_checked = shipkit::kit();
    tip_checked.quick_checked = vec!["tip-done".into()];
    tip_checked.ci_checks = vec![CiOutcome::Green {
        tree: "tree1".into(),
    }];
    let mac = Checks {
        app: true,
        platform: prw_dev::ship::cargo::Platform::MacOs,
        ..Default::default()
    };
    let green = shipkit::with_kit(&mut tip_checked, |c| {
        TrainReal::check_ci(c, c, c, "tip-done", mac, &|| false)
    });
    assert_eq!(green, Ok(TrainCheck::Green));
    assert_eq!(tip_checked.steps_of("cargo"), ["cargo fmt tip-done"]);

    let car_a = Checks::of(&[
        "dev/board-window/src/tray/mod.rs".to_string(),
        "crates/features/pr/src/lib.rs".to_string(),
        "skills-prw/pr-review/SKILL.md".to_string(),
    ]);
    let car_b = Checks::of(&["dev/cargo-slot/src/lib.rs".to_string()]);
    let mut combined = Checks::of(&[
        "dev/board-window/src/tray/mod.rs".to_string(),
        "crates/features/pr/src/lib.rs".to_string(),
        "skills-prw/pr-review/SKILL.md".to_string(),
        "dev/cargo-slot/src/lib.rs".to_string(),
    ]);
    combined.skip_covered_quick(&[(car_a.clone(), true), (car_b, false)]);
    assert_eq!(combined.skip_quick.crates, ["dev/board-window"]);
    assert_eq!(combined.skip_quick.touched, ["crates/features/pr"]);
    assert!(combined.skip_quick.skills);

    let car_c = Checks::of(&["dev/board-window/src/app.rs".to_string()]);
    let mut shared = Checks::of(&[
        "dev/board-window/src/tray/mod.rs".to_string(),
        "dev/board-window/src/app.rs".to_string(),
    ]);
    shared.skip_covered_quick(&[(car_a, true), (car_c, true)]);
    assert!(
        shared.skip_quick.crates.is_empty(),
        "crate touched by two cars must still run quick tests: {:?}",
        shared.skip_quick.crates
    );

    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("train-skip-quick-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let (cargo, calls) = (dir.join("cargo"), dir.join("calls"));
    let meta = json!({
        "workspace_root": dir.display().to_string(),
        "packages": [
            {"name": "prw-pr", "manifest_path": dir.join("crates/features/pr/Cargo.toml").display().to_string(), "features": {}},
            {"name": "prw-guard", "manifest_path": dir.join("crates/features/guard/Cargo.toml").display().to_string(), "features": {}},
            {"name": "codeguard", "manifest_path": dir.join("crates/codeguard/Cargo.toml").display().to_string(), "features": {}}
        ]
    });
    fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    fs::write(
        &cargo,
        "#!/bin/sh\nif [ \"$1\" = metadata ]; then cat \"${0%/*}/meta.json\"; exit 0; fi\necho \"$*\" >> \"${0%/*}/calls\"\n",
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();

    let old_cargo = std::env::var_os("CARGO");
    std::env::set_var("CARGO", &cargo);
    let run_steps = |steps: Steps| -> Vec<String> {
        fs::write(&calls, "").unwrap();
        let bad = Cargo {
            root: &dir,
            log: &dir.join("cargo.log"),
            program: &cargo,
        }
        .run_only(steps, &combined, &mut |run| run(), &mut |_| {});
        assert!(bad.is_empty(), "{bad:?}");
        fs::read_to_string(&calls)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    };
    let quick = run_steps(Steps::Quick);
    let rest = run_steps(Steps::Rest);
    match old_cargo {
        Some(v) => std::env::set_var("CARGO", v),
        None => std::env::remove_var("CARGO"),
    }
    assert!(
        !quick
            .iter()
            .any(|c| c == "nextest run --no-fail-fast --manifest-path dev/board-window/Cargo.toml"),
        "covered board-window test must be skipped in quick: {quick:?}"
    );
    assert!(
        quick
            .iter()
            .any(|c| c == "nextest run --no-fail-fast --manifest-path dev/cargo-slot/Cargo.toml"),
        "uncovered cargo-slot test must still run in quick: {quick:?}"
    );
    assert!(
        !quick.iter().any(|c| c.contains("package(=prw-pr)")),
        "covered touched crate test must be skipped in quick: {quick:?}"
    );
    assert!(
        !quick.iter().any(|c| c.contains("package(=prw-guard)")),
        "covered skills guard test must be skipped in quick: {quick:?}"
    );
    assert!(
        rest.iter().any(|c| c.contains("rdeps(=prw-pr)")),
        "rest must keep full checks.touched rdeps narrowing: {rest:?}"
    );
}

#[test]
fn skipped_own_macos_car_is_not_covered_until_quick_checked() {
    use prw_dev::ship::cargo::Platform;

    let marker_file = "crates/window/src/app.rs";
    let mut w = shipkit::kit();
    w.changed_ranges = vec![
        (
            "origin/main...car-mac-marker".into(),
            vec![marker_file.into()],
        ),
        (
            "origin/main...car-linux".into(),
            vec!["dev/cargo-slot/src/lib.rs".into()],
        ),
    ];
    w.files = vec![(
        marker_file.into(),
        "#[cfg(target_os = \"macos\")]\npub fn mac() {}\n".into(),
    )];

    let car_mac = StackedCar {
        car: real_car("", "app", "car-mac-marker", "Mac marker", "", "base"),
        tip: "tip1".into(),
    };
    let car_linux = StackedCar {
        car: real_car("", "tools", "car-linux", "Linux car", "", "base"),
        tip: "tip2".into(),
    };
    let stacked = [car_mac.clone(), car_linux];

    let mut checks = Checks {
        app: true,
        touched: vec!["crates/window".to_string()].into(),
        crates: vec!["dev/cargo-slot"],
        platform: Platform::MacOs,
        ..Default::default()
    };
    shipkit::with_kit(&mut w, |c| {
        TrainReal::narrow_quick_for_cars(
            c,
            &stacked,
            |car| {
                if car.sha == "car-mac-marker" {
                    Some(Own::Green)
                } else {
                    Some(Own::Running)
                }
            },
            &mut checks,
        );
    });
    assert!(
        checks.skip_quick.touched.is_empty(),
        "macOS marker car with Own::Green but not quick_checked must not skip quick tests: {:?}",
        checks.skip_quick.touched
    );
    assert_eq!(
        checks.skip_quick.crates,
        ["dev/cargo-slot"],
        "Linux-safe car with Own::Running still skips quick crate tests"
    );

    w.quick_checked = vec!["car-mac-marker".into()];
    let mut checked_again = Checks {
        app: true,
        touched: vec!["crates/window".to_string()].into(),
        crates: vec!["dev/cargo-slot"],
        platform: Platform::MacOs,
        ..Default::default()
    };
    shipkit::with_kit(&mut w, |c| {
        TrainReal::narrow_quick_for_cars(c, &stacked, |_| Some(Own::Green), &mut checked_again);
    });
    assert_eq!(
        checked_again.skip_quick.touched,
        ["crates/window"],
        "macOS car with quick_checked skips quick tests"
    );
}

#[test]
fn partial_quick_check_with_skip_quick_does_not_record_quick_checked() {
    use prw_dev::ship::cargo::{Platform, QuickSkip};

    let mut partial = shipkit::kit();
    partial.ci_checks = vec![CiOutcome::Unavailable("ci down".into())];
    let checks = Checks {
        app: true,
        crates: vec!["dev/board-window"],
        platform: Platform::MacOs,
        skip_quick: QuickSkip {
            crates: vec!["dev/board-window"],
            ..Default::default()
        },
        ..Default::default()
    };
    let outcome = shipkit::with_kit(&mut partial, |c| {
        TrainReal::check_ci(c, c, c, "tip-partial", checks, &|| false)
    });
    assert_eq!(outcome, Ok(TrainCheck::NoCi));
    assert!(
        partial.quick_checked.is_empty(),
        "partial quick check must not record quick_checked: {:?}",
        partial.quick_checked
    );

    let mut full = shipkit::kit();
    full.ci_checks = vec![CiOutcome::Unavailable("ci down".into())];
    let full_checks = Checks {
        app: true,
        crates: vec!["dev/board-window"],
        platform: Platform::MacOs,
        ..Default::default()
    };
    let full_outcome = shipkit::with_kit(&mut full, |c| {
        TrainReal::check_ci(c, c, c, "tip-full", full_checks, &|| false)
    });
    assert_eq!(full_outcome, Ok(TrainCheck::NoCi));
    assert_eq!(full.quick_checked, ["tip-full"]);
}

#[test]
fn devboard_dep_car_prevents_skipping_board_crate_in_quick() {
    let car_board = Checks::of(&["dev/board-window/src/tray/mod.rs".to_string()]);
    let car_dep = Checks::of(&["crates/ui/src/lib.rs".to_string()]);
    assert!(car_dep.devboard && car_dep.crates.is_empty());

    let mut combined = Checks::of(&[
        "dev/board-window/src/tray/mod.rs".to_string(),
        "crates/ui/src/lib.rs".to_string(),
    ]);
    combined.skip_covered_quick(&[(car_board.clone(), true), (car_dep.clone(), false)]);
    assert!(
        combined.skip_quick.crates.is_empty(),
        "uncovered BOARD_CRATES dep must prevent skipping dev/board-window in quick: {:?}",
        combined.skip_quick.crates
    );

    let mut both_covered = Checks::of(&[
        "dev/board-window/src/tray/mod.rs".to_string(),
        "crates/ui/src/lib.rs".to_string(),
    ]);
    both_covered.skip_covered_quick(&[(car_board, true), (car_dep, true)]);
    assert!(
        both_covered.skip_quick.crates.is_empty(),
        "two cars affecting devboard must still run dev/board-window in quick: {:?}",
        both_covered.skip_quick.crates
    );
}

#[test]
fn replayed_cloud_checked_macos_train_tip_runs_fmt_only_before_ci() {
    use prw_dev::ship::cargo::Platform;

    let checks = Checks {
        app: true,
        platform: Platform::MacOs,
        ..Default::default()
    };

    let mut green = shipkit::kit();
    green.cloud_checked = vec!["tip-old".into()];
    green.ci_checks = vec![CiOutcome::Green {
        tree: "tree1".into(),
    }];
    let res = shipkit::with_kit(&mut green, |c| {
        TrainReal::check_replayed_ci(c, c, c, "tip-old", "tip-moved", checks.clone(), &|| false)
    });
    assert_eq!(res, Ok(TrainCheck::Green));
    assert_eq!(green.ci_calls, ["tip-moved"]);
    assert_eq!(green.steps_of("cargo"), ["cargo fmt tip-moved"]);

    let mut down = shipkit::kit();
    down.cloud_checked = vec!["tip-old".into()];
    down.ci_checks = vec![CiOutcome::Unavailable("ci down".into())];
    let no_ci = shipkit::with_kit(&mut down, |c| {
        TrainReal::check_replayed_ci(c, c, c, "tip-old", "tip-moved", checks.clone(), &|| false)
    });
    assert_eq!(no_ci, Ok(TrainCheck::NoCi));
    assert_eq!(down.ci_calls, ["tip-moved"]);
    assert_eq!(down.steps_of("cargo"), ["cargo fmt tip-moved"]);

    let mut unchecked = shipkit::kit();
    unchecked.ci_checks = vec![CiOutcome::Green {
        tree: "tree2".into(),
    }];
    let full = shipkit::with_kit(&mut unchecked, |c| {
        TrainReal::check_replayed_ci(c, c, c, "tip-old", "tip-moved", checks, &|| false)
    });
    assert_eq!(full, Ok(TrainCheck::Green));
    assert_eq!(unchecked.ci_calls, ["tip-moved"]);
    assert_eq!(unchecked.steps_of("cargo"), ["cargo quick tip-moved"]);
}

fn github_like_origin(w: &queueworld::World) -> std::path::PathBuf {
    let gh = w.tmp.join("github.com/st4s1k/pr-watch.git");
    fs::create_dir_all(gh.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&w.origin, &gh).unwrap();
    queueworld::git(
        &w.clone,
        &["remote", "set-url", "origin", gh.to_str().unwrap()],
    );
    gh
}

fn seed_tiny_workspace(repo: &Path) -> String {
    fs::write(
        repo.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/core\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    fs::create_dir_all(repo.join("crates/core/src")).unwrap();
    fs::write(
        repo.join("crates/core/Cargo.toml"),
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(repo.join("crates/core/src/lib.rs"), "pub mod notifier;\n").unwrap();
    fs::write(
        repo.join("crates/core/src/notifier.rs"),
        "pub struct Pick {\n    pub a: u8,\n}\n\npub fn base_pick() -> Pick {\n    Pick { a: 1 }\n}\n",
    )
    .unwrap();
    queueworld::git(
        repo,
        &[
            "add",
            "Cargo.toml",
            "crates/core/Cargo.toml",
            "crates/core/src/lib.rs",
            "crates/core/src/notifier.rs",
        ],
    );
    queueworld::git(repo, &["commit", "-q", "-m", "Seed workspace"]);
    queueworld::git(repo, &["rev-parse", "HEAD"])
}

#[test]
fn own_start_checks_waiting_car_on_moved_main_and_marks_semantic_clash_red() {
    let w = queueworld::ready("train-own-moved-main-clash");
    let m0 = seed_tiny_workspace(&w.clone);
    queueworld::git(&w.clone, &["push", "-q", "origin", "HEAD:main"]);

    let wt = w.tmp.join("wt-car");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &m0,
        ],
    );
    let car_sha = commit_file(
        &wt,
        "crates/core/src/notifier.rs",
        "pub struct Pick {\n    pub a: u8,\n    pub b: u8,\n}\n\npub fn base_pick() -> Pick {\n    Pick { a: 1, b: 2 }\n}\n",
        "Add field b to Pick",
    );

    let other = queueworld::second(&w);
    fs::write(
        other.branch.repo.join("crates/core/src/lib.rs"),
        "pub mod extra;\npub mod notifier;\n",
    )
    .unwrap();
    fs::write(
        other.branch.repo.join("crates/core/src/extra.rs"),
        "use crate::notifier::Pick;\n\npub fn other_pick() -> Pick {\n    Pick { a: 3 }\n}\n",
    )
    .unwrap();
    queueworld::git(
        &other.branch.repo,
        &["add", "crates/core/src/lib.rs", "crates/core/src/extra.rs"],
    );
    queueworld::git(
        &other.branch.repo,
        &["commit", "-q", "-m", "Add extra Pick"],
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    github_like_origin(&w);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.cargo = w.tmp.join("cargo-home");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &car_sha, "Add field b to Pick", "", &m0)
    };

    train.own_start(&car);
    let Some(Own::Red(fail)) = train.own_of(&car) else {
        panic!(
            "semantic clash with moved main must turn Own::Red: {:?}",
            train.own_of(&car)
        );
    };
    assert_eq!(fail.bad, ["clippy"], "must fail in clippy, not guard test");
    let log = fs::read_to_string(&fail.log).unwrap_or_default();
    assert!(
        log.contains("missing field `b`"),
        "clippy log must report the semantic clash with moved main: {log}"
    );
    assert!(
        !ship.work.join(format!("own-{}", car.id)).exists(),
        "own worktree must be cleaned up after red quick check"
    );
}

struct FakeOwnCi<'a> {
    real: &'a Ship,
}

impl prw_dev::ship::cicheck::CiWorld for FakeOwnCi<'_> {
    fn tree_of(&self, sha: &str) -> Option<String> {
        prw_dev::ship::ciworld::RealCi::from(self.real, sha).tree_of(sha)
    }

    fn push_ref(&self, _sha: &str, _branch: &str) -> Result<(), prw_dev::Error> {
        Ok(())
    }

    fn list_runs(&self, _sha: &str, _branch: &str) -> Option<Vec<String>> {
        Some(vec!["run-1".to_string()])
    }

    fn run_status(&self, _run_id: &str) -> prw_dev::ship::cicheck::CiRunStatus {
        prw_dev::ship::cicheck::CiRunStatus::Green
    }

    fn cancel(&self, _run_id: &str) {}

    fn rerun(&self, _run_id: &str) -> bool {
        true
    }

    fn record_checked(&self, sha: &str, tree: &str) -> bool {
        prw_dev::ship::ciworld::RealCi::from(self.real, sha).record_checked(sha, tree)
    }

    fn sleep(&self, _seconds: u64) {}

    fn now(&self) -> u64 {
        100
    }

    fn stopped(&self) -> bool {
        false
    }

    fn say(&self, _line: &str) {}
}

#[test]
fn own_start_clean_on_moved_main_lands_via_proven_on_and_invalidates_on_next_main_move() {
    use prw_dev::ship::git::CloudChecks;

    let w = queueworld::ready("train-own-moved-main-green");
    let live_bin = Program::of(&w.q.tools);
    fs::create_dir_all(live_bin.parent().unwrap()).unwrap();
    fs::write(
        &live_bin,
        "#!/bin/sh\ngrep -q Bad work.md && exit 1\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&live_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let m0 = seed_tiny_workspace(&w.clone);
    queueworld::git(&w.clone, &["push", "-q", "origin", "HEAD:main"]);

    let wt_cure = w.tmp.join("wt-cure");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_cure.to_str().unwrap(),
            &m0,
        ],
    );
    let cure_sha = commit_file(
        &wt_cure,
        "crates/core/src/cure.rs",
        "pub fn cure() {}\n",
        "Clean cure on m0",
    );

    let other = queueworld::second(&w);
    let m1 = commit_file(
        &other.branch.repo,
        "crates/core/src/other.rs",
        "pub fn other() {}\n",
        "Main moved to m1",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let wt_bad = w.tmp.join("wt-bad");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "tools/bad-doc",
            wt_bad.to_str().unwrap(),
            &m0,
        ],
    );
    let bad_sha = commit_file(&wt_bad, "dev/work.md", "# Bad\n", "Bad tools doc");

    github_like_origin(&w);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.cargo = w.tmp.join("cargo-home");
    ship.loud = false;

    let cure_car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &cure_sha, "Clean cure on m0", "", &m0)
    };
    let own = OwnReal::of(&ship);
    let ci = FakeOwnCi { real: &ship };
    own.start_with_ci(&cure_car, &ci);
    assert_eq!(own.look_with_ci(&cure_car, &ci), Some(Own::Green));

    let checked_sha = own
        .green_tip_on(&cure_car, &m1)
        .expect("green_tip_on must match moved main m1");
    assert_ne!(checked_sha, cure_sha);
    assert!(ship.is_ancestor(&m1, &checked_sha));
    assert!(ship.cloud_checked(&checked_sha));
    assert!(ship.work.join(format!("own-{}", cure_car.id)).is_dir());

    let train = TrainReal::of(&ship);
    assert_eq!(
        train.stack_car(&m1, &cure_car),
        Some(checked_sha.clone()),
        "stack_car must reuse green_tip_on without re-cherry-picking"
    );

    train.enqueue(&cure_car);
    let mut bad_car = real_car("tools", "tools", &bad_sha, "Bad tools doc", "tools", &m0);
    bad_car.branch = "tools/bad-doc".to_string();
    MergeTrain::process_batch(&train, vec![bad_car]);
    assert_eq!(
        queueworld::git(&w.origin, &["rev-parse", "main"]),
        checked_sha
    );
    assert_eq!(
        train.read_result(&cure_car.id),
        Some(TrainResult::Shipped {
            sha: checked_sha.clone()
        })
    );

    let wt_late = w.tmp.join("wt-late");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt_late.to_str().unwrap(),
            &m0,
        ],
    );
    let late_sha = commit_file(
        &wt_late,
        "crates/core/src/late.rs",
        "pub fn late() {}\n",
        "Late clean car",
    );
    let late_car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &late_sha, "Late clean car", "", &m0)
    };
    let late_own = OwnReal::of(&ship);
    late_own.start_with_ci(&late_car, &ci);
    assert_eq!(late_own.look_with_ci(&late_car, &ci), Some(Own::Green));
    assert!(late_own.green_tip_on(&late_car, &checked_sha).is_some());
    train.enqueue(&late_car);

    queueworld::git(&other.branch.repo, &["fetch", "-q", "origin"]);
    queueworld::git(
        &other.branch.repo,
        &["reset", "-q", "--hard", "origin/main"],
    );
    let m2 = commit_file(
        &other.branch.repo,
        "crates/core/src/after.rs",
        "pub fn after() {}\n",
        "Further main move",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    let fresh_main = train.fetch_main();
    assert_eq!(fresh_main, m2);
    assert!(late_own.green_tip_on(&late_car, &fresh_main).is_none());
    assert!(train.proven_on(&fresh_main, &[]).is_none());

    train.own_end(&cure_car);
    assert!(!ship.work.join(format!("own-{}", cure_car.id)).exists());
    train.own_end(&late_car);
    assert!(!ship.work.join(format!("own-{}", late_car.id)).exists());
}

#[test]
fn own_start_skips_and_cleans_worktree_on_cherry_pick_conflict() {
    let w = queueworld::ready("train-own-moved-main-conflict");
    let m0 = seed_tiny_workspace(&w.clone);
    queueworld::git(&w.clone, &["push", "-q", "origin", "HEAD:main"]);

    let wt = w.tmp.join("wt-conflict");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &m0,
        ],
    );
    let car_sha = commit_file(
        &wt,
        "crates/core/src/notifier.rs",
        "pub struct Pick {\n    pub a: u16,\n}\n",
        "Car edits notifier",
    );

    let other = queueworld::second(&w);
    commit_file(
        &other.branch.repo,
        "crates/core/src/notifier.rs",
        "pub struct Pick {\n    pub a: u32,\n}\n",
        "Main edits notifier",
    );
    queueworld::git(&other.branch.repo, &["push", "-q", "origin", "HEAD:main"]);

    github_like_origin(&w);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.loud = false;
    let train = TrainReal::of(&ship);
    let car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &car_sha, "Car edits notifier", "", &m0)
    };

    train.own_start(&car);
    assert_eq!(train.own_of(&car), None);
    assert!(!ship.work.join(format!("own-{}", car.id)).exists());
}

#[test]
fn train_check_ci_cancels_before_cargo_when_stop_is_set() {
    let mut w = shipkit::kit();
    w.cargos = vec![vec!["clippy".into()]];
    w.ci_checks = vec![CiOutcome::Green {
        tree: "tree1".into(),
    }];
    let mac_checks = Checks {
        app: true,
        platform: prw_dev::ship::cargo::Platform::MacOs,
        ..Default::default()
    };
    let cancelled = shipkit::with_kit(&mut w, |c| {
        TrainReal::check_ci(c, c, c, "tip1", mac_checks, &|| true)
    });
    assert_eq!(cancelled, Err(RunCancelled));
    assert!(w.steps_of("cargo").is_empty(), "{:?}", w.steps_of("cargo"));
    assert!(w.ci_calls.is_empty(), "{:?}", w.ci_calls);

    let mut linux = shipkit::kit();
    linux.cargos = vec![vec!["fmt".into()]];
    let linux_checks = Checks {
        app: true,
        ..Default::default()
    };
    let linux_cancelled = shipkit::with_kit(&mut linux, |c| {
        TrainReal::check_ci(c, c, c, "tip2", linux_checks, &|| true)
    });
    assert_eq!(linux_cancelled, Err(RunCancelled));
    assert!(
        linux.steps_of("cargo").is_empty(),
        "{:?}",
        linux.steps_of("cargo")
    );
    assert!(linux.ci_calls.is_empty(), "{:?}", linux.ci_calls);
}

struct UnreachableCi;

impl prw_dev::ship::cicheck::CiWorld for UnreachableCi {
    fn tree_of(&self, _sha: &str) -> Option<String> {
        None
    }
    fn push_ref(&self, _sha: &str, _branch: &str) -> Result<(), prw_dev::Error> {
        Ok(())
    }
    fn list_runs(&self, _sha: &str, _branch: &str) -> Option<Vec<String>> {
        None
    }
    fn run_status(&self, _run_id: &str) -> prw_dev::ship::cicheck::CiRunStatus {
        prw_dev::ship::cicheck::CiRunStatus::Running
    }
    fn cancel(&self, _run_id: &str) {}
    fn rerun(&self, _run_id: &str) -> bool {
        false
    }
    fn record_checked(&self, _sha: &str, _tree: &str) -> bool {
        false
    }
    fn sleep(&self, _seconds: u64) {}
    fn now(&self) -> u64 {
        0
    }
    fn stopped(&self) -> bool {
        false
    }
    fn say(&self, _line: &str) {}
}

#[test]
fn own_start_saves_running_during_quick_for_own_and_clears_on_abort() {
    let w = queueworld::ready("train-own-running-quick");
    let m0 = seed_tiny_workspace(&w.clone);
    queueworld::git(&w.clone, &["push", "-q", "origin", "HEAD:main"]);

    let wt = w.tmp.join("wt-quick");
    queueworld::git(
        &w.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            &m0,
        ],
    );
    let car_sha = commit_file(
        &wt,
        "crates/core/src/quick.rs",
        "pub fn quick() {}\n",
        "Quick change",
    );
    github_like_origin(&w);

    let car = TrainCar {
        pid: std::process::id(),
        ..real_car("", "app", &car_sha, "Quick change", "", &m0)
    };
    let own_file = w.clone.join(format!("dev/state/train-own/{}.json", car.id));
    let seen_during = w.tmp.join("seen-during-quick.txt");
    let cargo_home = w.tmp.join("fake-cargo");
    let cargo_bin = cargo_home.join("bin");
    fs::create_dir_all(&cargo_bin).unwrap();
    let fail_flag = w.tmp.join("fail-fmt");
    fs::write(&fail_flag, "").unwrap();
    fs::write(
        cargo_bin.join("cargo"),
        format!(
            "#!/bin/sh\nif [ -f '{}' ]; then cat '{}' > '{}'; else echo MISSING > '{}'; fi\nif [ -f '{}' ]; then exit 1; fi\nexit 0\n",
            own_file.display(),
            own_file.display(),
            seen_during.display(),
            seen_during.display(),
            fail_flag.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(cargo_bin.join("cargo"), fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("CARGO_HOME", &cargo_home);

    let mut ship = Ship::on(queueworld::queue_of(&w.clone), Lane::of("", "", "", ""));
    ship.work = w.tmp.join("work");
    ship.cargo = cargo_home.clone();
    ship.loud = false;

    let train = TrainReal::of(&ship);
    train.own_start(&car);
    assert_eq!(
        fs::read_to_string(&seen_during).unwrap().trim(),
        "\"Running\"",
        "Own::Running must be saved before quick_for_own runs"
    );
    assert!(matches!(train.own_of(&car), Some(Own::Red(_))));

    fs::remove_file(&fail_flag).unwrap();
    fs::remove_file(&seen_during).unwrap();
    let own2 = OwnReal::of(&ship);
    own2.start_with_ci(&car, &UnreachableCi);
    assert_eq!(
        fs::read_to_string(&seen_during).unwrap().trim(),
        "\"Running\"",
        "Own::Running must be saved before quick_for_own on second run"
    );
    assert_eq!(
        train.own_of(&car),
        None,
        "Own::Running must be cleared when CiCheck::own_start returns None"
    );
}

#[test]
fn bisect_cancels_when_any_stacked_car_turns_red_mid_bisect() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::RunEndsFirst;
    w.failing_cars = BTreeSet::from(["c3".to_string(), "c4".to_string()]);
    w.own_results
        .borrow_mut()
        .extend([None, Some(("c4".to_string(), red_alone("c4")))]);
    MergeTrain::process_batch(&w, four_cars());
    assert_eq!(w.read_result("c4"), Some(failed_alone("c4", "s4")));
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [
            vec!["c1", "c2", "c3", "c4"],
            vec!["c1", "c2"],
            vec!["c1", "c2", "c3"],
            vec!["c1", "c2"],
        ]
    );
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c1", "c2"]]);

    let mut cancelling = FakeTrain::new(1_000);
    cancelling.watch = Watch::CancelsOnRed;
    cancelling.failing_cars = BTreeSet::from(["c4".to_string()]);
    cancelling
        .own_results
        .borrow_mut()
        .extend([None, Some(("c4".to_string(), red_alone("c4")))]);
    MergeTrain::process_batch(&cancelling, four_cars());
    assert_eq!(cancelling.cancelled.get(), 1);
    assert_eq!(cancelling.read_result("c4"), Some(failed_alone("c4", "s4")));
    assert_eq!(
        cancelling.checked_tips.borrow().as_slice(),
        [
            vec!["c1", "c2", "c3", "c4"],
            vec!["c1", "c2"],
            vec!["c1", "c2", "c3"],
        ]
    );
    assert_eq!(
        cancelling.pushed.borrow().as_slice(),
        [vec!["c1", "c2", "c3"]]
    );
}

#[test]
fn post_bisect_tail_evicts_own_red_cars_before_restack() {
    let mut w = FakeTrain::new(1_000);
    w.watch = Watch::RunEndsFirst;
    w.failing_cars = BTreeSet::from(["c2".to_string(), "c4".to_string()]);
    w.own_results
        .borrow_mut()
        .extend([None, None, Some(("c4".to_string(), red_alone("c4")))]);
    MergeTrain::process_batch(&w, four_cars());
    assert_eq!(w.read_result("c4"), Some(failed_alone("c4", "s4")));
    assert!(matches!(
        w.read_result("c2"),
        Some(TrainResult::Failed { ref sha, .. }) if sha == "s2"
    ));
    assert_eq!(
        w.checked_tips.borrow().as_slice(),
        [
            vec!["c1", "c2", "c3", "c4"],
            vec!["c1", "c2"],
            vec!["c1"],
            vec!["c3"],
        ]
    );
    assert_eq!(w.pushed.borrow().as_slice(), [vec!["c1"], vec!["c3"]]);

    let mut lone_tail = FakeTrain::new(1_000);
    lone_tail.watch = Watch::RunEndsFirst;
    lone_tail.failing_cars = BTreeSet::from(["c2".to_string(), "c3".to_string()]);
    lone_tail.own_results.borrow_mut().extend([
        None,
        None,
        Some(("c3".to_string(), red_alone("c3"))),
    ]);
    MergeTrain::process_batch(&lone_tail, four_cars()[..3].to_vec());
    assert_eq!(lone_tail.read_result("c3"), Some(failed_alone("c3", "s3")));
    assert_eq!(
        lone_tail.checked_tips.borrow().as_slice(),
        [vec!["c1", "c2", "c3"], vec!["c1", "c2"], vec!["c1"]]
    );
    assert_eq!(lone_tail.pushed.borrow().as_slice(), [vec!["c1"]]);
}

#[test]
fn hold_any_until_cancels_cargo_lock_wait_within_one_poll_and_leaves_line() {
    use prw_dev::ship::hold::{line_of, LockWorld, Step, LOOK};

    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("train-hold-cancel-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let slot1 = dir.join("prw-test.lock");
    let slot2 = dir.join("prw-test.lock.2");
    for (slot, pid) in [(&slot1, "41"), (&slot2, "42")] {
        fs::create_dir_all(slot).unwrap();
        fs::write(slot.join("pid"), format!("{pid}\n")).unwrap();
        fs::write(slot.join("for"), "other: cargo\n").unwrap();
    }
    let sleeps = RefCell::new(vec![]);
    let cancel_now = Cell::new(false);
    let w = LockWorld {
        stopped: &String::new,
        alive: &|pid| matches!(pid, "41" | "42"),
        sleep: &|seconds| {
            sleeps.borrow_mut().push(seconds);
            cancel_now.set(true);
        },
        say: &|_| {},
        ahead: false,
    };
    let taken = w.hold_any_until(
        &[slot1.clone(), slot2.clone()],
        "77",
        &Step {
            who: "the bug runner",
            what: "cargo of tip",
            next: "runs cargo",
        },
        &|| cancel_now.get(),
    );
    assert!(taken.is_none(), "must cancel once stop fires");
    assert_eq!(sleeps.borrow().as_slice(), [LOOK]);
    let line_entries: Vec<_> = fs::read_dir(line_of(&slot1))
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    assert!(
        line_entries.is_empty(),
        "cancelled waiter must leave the line: {line_entries:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cargo_run_until_cancels_before_next_step_when_stop_fires() {
    use prw_dev::ship::cargo::{Cargo, CargoEnd};
    use prw_dev::ship::steps::Steps;

    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("train-cargo-cancel-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let (cargo, calls) = (dir.join("cargo"), dir.join("calls"));
    let meta = json!({
        "workspace_root": dir.display().to_string(),
        "packages": [
            {"name": "prw-core", "manifest_path": dir.join("crates/core/Cargo.toml").display().to_string(), "features": {}},
            {"name": "codeguard", "manifest_path": dir.join("crates/codeguard/Cargo.toml").display().to_string(), "features": {}}
        ]
    });
    fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    fs::write(
        &cargo,
        "#!/bin/sh\nif [ \"$1\" = metadata ]; then cat \"${0%/*}/meta.json\"; exit 0; fi\necho \"$*\" >> \"${0%/*}/calls\"\n",
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();

    let checks = Checks::of(&["crates/core/src/lib.rs".to_string()]);
    let cancelled_after_first = || {
        fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .count()
            >= 1
    };
    let end = Cargo {
        root: &dir,
        log: &dir.join("cargo.log"),
        program: &cargo,
    }
    .run_until(
        Steps::Quick,
        &checks,
        &mut |run| run(),
        &mut |_| {},
        &cancelled_after_first,
    );
    assert_eq!(end, CargoEnd::Cancelled);
    let ran: Vec<String> = fs::read_to_string(&calls)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        ran,
        ["fmt --check"],
        "must stop before clippy once cancel fires after fmt: {ran:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}
