use super::cargo::{Checks, SlotWait};
use super::cicheck::{CiOutcome, RunCancelled};
use super::ciworld::RealCi;
use super::clash::Clash;
use super::clock::Clock;
use super::devchecks::{CheckParts, DevChecks, DevEnd};
use super::flight::Flight;
use super::git::{CloudChecks, Git};
use super::held::{Door, Held};
use super::lane::Lane;
use super::ownchecks::{Own, OwnChecks, OwnReal};
use super::push::Push;
use super::release::ShipRelease;
use super::savedchecks::SavedChecks;
use super::short;
use super::train::{
    Landed, MergeTrain, StackedCar, TrainCar, TrainCheck, TrainLog, TrainResult, TrainWorld,
};
use super::trylock::TryLock;
use super::world::{Real, CLEAN_IGNORED};
use super::wrong::Failing;
use super::{ShipWorld as _, MAIN};
use crate::cmds::devhome::DevHome;
use crate::cmds::files;
use crate::cmds::lanemark::LaneMark;
use crate::control::start::STOPPED;
use crate::control::stop::StopAll;
use crate::program::Program;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

const TRAIN_LOCK: &str = ".train.lock";
const TRAIN_REPLAYS: u32 = 3;

#[derive(Serialize, Deserialize)]
enum SavedResult {
    Shipped {
        sha: String,
    },
    Failed {
        sha: String,
        bad: Vec<String>,
        log: String,
        checks: Option<SavedChecks>,
    },
    Conflict {
        why: String,
        #[serde(default)]
        tip: Option<String>,
    },
    NoCi,
    Stopping,
}

impl SavedResult {
    fn from_result(result: &TrainResult) -> Self {
        match result {
            TrainResult::Shipped { sha } => Self::Shipped { sha: sha.clone() },
            TrainResult::Failed {
                sha,
                bad,
                log,
                failing,
            } => Self::Failed {
                sha: sha.clone(),
                bad: bad.clone(),
                log: log.clone(),
                checks: SavedChecks::of(failing),
            },
            TrainResult::Conflict { why, tip } => Self::Conflict {
                why: why.clone(),
                tip: tip.clone(),
            },
            TrainResult::NoCi => Self::NoCi,
            TrainResult::Stopping => Self::Stopping,
        }
    }

    fn into_result(self) -> TrainResult {
        match self {
            Self::Shipped { sha } => TrainResult::Shipped { sha },
            Self::Failed {
                sha,
                bad,
                log,
                checks,
            } => TrainResult::Failed {
                sha,
                bad,
                log,
                failing: SavedChecks::failing(checks),
            },
            Self::Conflict { why, tip } => TrainResult::Conflict { why, tip },
            Self::NoCi => TrainResult::NoCi,
            Self::Stopping => TrainResult::Stopping,
        }
    }
}

pub struct TrainReal<'a> {
    real: &'a Real,
    seen_shas: RefCell<Vec<String>>,
    own: OwnReal<'a>,
}

impl<'a> TrainReal<'a> {
    pub fn check_ci(
        clock: &dyn Clock,
        git: &dyn Git,
        release: &dyn ShipRelease,
        tip: &str,
        checks: Checks,
        stop: &dyn Fn() -> bool,
    ) -> Result<TrainCheck, RunCancelled> {
        Self::check_ci_mode(clock, git, release, tip, checks, false, stop)
    }

    pub fn check_replayed_ci(
        clock: &dyn Clock,
        git: &dyn Git,
        release: &dyn ShipRelease,
        old: &str,
        tip: &str,
        checks: Checks,
        stop: &dyn Fn() -> bool,
    ) -> Result<TrainCheck, RunCancelled> {
        Self::check_ci_mode(
            clock,
            git,
            release,
            tip,
            checks,
            git.cloud_checked(old),
            stop,
        )
    }

    fn check_ci_mode(
        clock: &dyn Clock,
        git: &dyn Git,
        release: &dyn ShipRelease,
        tip: &str,
        checks: Checks,
        linux_only: bool,
        stop: &dyn Fn() -> bool,
    ) -> Result<TrainCheck, RunCancelled> {
        let pre = if checks.needs_macos() && !linux_only && !git.quick_checked(tip) {
            Push::quick_checked_until(clock, git, release, tip, &checks, SlotWait::Block, stop)?
                .map(|_| ())
        } else {
            Push::fmt_checked_until(clock, release, tip, &checks, stop)?
        };
        match pre {
            Ok(()) => {}
            Err(Some(b)) => {
                return Ok(TrainCheck::Red {
                    bad: b.bad,
                    log: b.log,
                    failing: b.failing,
                });
            }
            Err(None) => return Ok(TrainCheck::Stopping),
        }
        if stop() {
            return Err(RunCancelled);
        }
        match git.ci_check(tip, stop)? {
            CiOutcome::Green { .. } => Ok(TrainCheck::Green),
            CiOutcome::Red { bad, log } => Ok(TrainCheck::Red {
                bad,
                log,
                failing: Failing::Cargo(Box::new(checks)),
            }),
            CiOutcome::Unavailable(_) => Ok(TrainCheck::NoCi),
        }
    }

    pub fn narrow_quick_for_cars(
        git: &dyn Git,
        stacked: &[StackedCar],
        own_saved: impl Fn(&TrainCar) -> Option<Own>,
        checks: &mut Checks,
    ) {
        let cars: Vec<(Checks, bool)> = stacked
            .iter()
            .map(|item| {
                let car_files = git.changed_in(&format!("{MAIN}...{}", item.car.sha));
                let car_checks = Checks::of_at(car_files.as_deref(), |path| {
                    git.file_at(&item.car.sha, path)
                });
                let covered = git.quick_checked(&item.car.sha)
                    || (!car_checks.needs_macos()
                        && matches!(own_saved(&item.car), Some(Own::Running | Own::Green)));
                (car_checks, covered)
            })
            .collect();
        checks.skip_covered_quick(&cars);
    }

    fn checked(
        &self,
        stacked: &[StackedCar],
        replayed_from: Option<&str>,
        stop: &dyn Fn() -> bool,
    ) -> Result<TrainCheck, RunCancelled> {
        let Some(last) = stacked.last() else {
            return Ok(TrainCheck::Green);
        };
        if self.stopped() {
            return Ok(TrainCheck::Stopping);
        }
        if stop() {
            return Err(RunCancelled);
        }
        let tip = &last.tip;
        let files = self.real.changed_in(&format!("{MAIN}...{tip}"));
        let mut checks = Checks::of_at(files.as_deref(), |path| Git::file_at(self.real, tip, path));
        let already_checked = self.real.cloud_checked(tip)
            || (stacked.len() == 1
                && tip != &last.car.sha
                && self.real.cloud_checked(&last.car.sha)
                && Push::moved(self.real, &last.car.sha, tip).is_empty());
        let replayed_checked = replayed_from.is_some_and(|old| self.real.cloud_checked(old));
        if !checks.is_empty() && !already_checked {
            if !RealCi::has_github_origin(self.real) {
                return Ok(TrainCheck::NoCi);
            }
            if checks.needs_macos() && !replayed_checked && !self.real.quick_checked(tip) {
                Self::narrow_quick_for_cars(
                    self.real,
                    stacked,
                    |car| self.own.saved(car),
                    &mut checks,
                );
            }
            let outcome = match replayed_from {
                Some(old) => Self::check_replayed_ci(
                    self.real, self.real, self.real, old, tip, checks, stop,
                )?,
                None => Self::check_ci(self.real, self.real, self.real, tip, checks, stop)?,
            };
            match outcome {
                TrainCheck::Green => {}
                other => return Ok(other),
            }
        }
        if stop() {
            return Err(RunCancelled);
        }
        Ok(match self.dev_checked(tip, files.as_deref()) {
            DevEnd::Passed => TrainCheck::Green,
            DevEnd::Red { bad, log } => TrainCheck::Red {
                bad,
                log,
                failing: Failing::Dev,
            },
            DevEnd::NoFolder => {
                self.real.say(&DevEnd::no_folder("train", tip));
                TrainCheck::Stopping
            }
        })
    }

    pub fn of(real: &'a Real) -> Self {
        Self {
            real,
            seen_shas: RefCell::new(vec![]),
            own: OwnReal::of(real),
        }
    }

    fn waiting_cars(&self) -> Vec<TrainCar> {
        let mut files: Vec<PathBuf> = fs::read_dir(self.queue_dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        files
            .into_iter()
            .filter_map(|file| {
                let car = serde_json::from_str(&fs::read_to_string(&file).ok()?);
                if car.is_err() {
                    if let Err(err) = fs::remove_file(&file) {
                        if err.kind() != std::io::ErrorKind::NotFound {
                            eprintln!("trainworld: could not remove {}: {err}", file.display());
                        }
                    }
                }
                car.ok()
            })
            .collect()
    }

    fn stays_out(&self, car: &TrainCar) -> bool {
        let red = matches!(self.own.saved(car), Some(Own::Red(_)));
        if red {
            self.record_seen(&car.sha);
        }
        if !OwnReal::alive(car) {
            self.own.forget(car);
            if red {
                self.take_out(car);
            }
        }
        red
    }

    fn record_seen(&self, sha: &str) {
        if sha.is_empty() {
            return;
        }
        let mut seen = self.seen_shas.borrow_mut();
        if !seen.iter().any(|s| s == sha) {
            seen.push(sha.to_string());
        }
    }

    fn car_commits(&self, car: &TrainCar) -> Vec<String> {
        let mut args = vec![
            "rev-list".to_string(),
            "--reverse".to_string(),
            car.sha.clone(),
            "--not".to_string(),
            MAIN.to_string(),
        ];
        if !car.base.is_empty() {
            args.push(car.base.clone());
        }
        let seen = self.seen_shas.borrow();
        for other in seen.iter() {
            if other != &car.sha && self.real.is_ancestor(other, &car.sha) {
                args.push(other.clone());
            }
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.real
            .out(&refs)
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    }

    fn update_lane_marks(&self, stacked: &[StackedCar], tip: &str) {
        for item in stacked {
            if Lane::hand_pid(&item.car.folder).is_some() {
                continue;
            }
            let marks = if item.car.marks.is_empty() {
                Lane::of(&item.car.lane, "", "", &item.car.folder).marks
            } else {
                item.car.marks.clone()
            };
            if let Err(why) = LaneMark::run(
                &self.real.q.tools,
                &[marks, "shipped".to_string(), tip.to_string()],
            ) {
                self.real
                    .say(&format!("  the last shipped sha was not kept: {why}"));
            }
        }
    }

    fn state(&self, rel: &str) -> PathBuf {
        DevHome::of(&self.real.q.tools).join("state").join(rel)
    }

    fn queue_dir(&self) -> PathBuf {
        self.state("train")
    }

    fn done_dir(&self) -> PathBuf {
        self.state("train-done")
    }

    fn train_tree(&self) -> PathBuf {
        self.real.work.join("train")
    }

    fn car_file_name(car: &TrainCar) -> String {
        format!(
            "{:020}-{}-{}-{}.json",
            car.queued_at.max(0),
            car.pid,
            short(&car.sha),
            Self::safe_id(&car.id)
        )
    }

    pub(super) fn safe_id(id: &str) -> String {
        id.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect()
    }

    fn prepare_train_tree(&self, base: &str) -> bool {
        let dir = self.train_tree();
        if !dir.is_dir() {
            if let Some(parent) = dir.parent() {
                if let Err(err) = fs::create_dir_all(parent) {
                    eprintln!("trainworld: could not create {}: {err}", parent.display());
                }
            }
            if !self
                .real
                .git(&[
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    &dir.display().to_string(),
                    base,
                ])
                .ok()
            {
                return false;
            }
        }
        let prev = crate::watchdog::branches::current_local_branch(&dir);
        let branch = &self.real.q.branch;
        branch.run(&dir, &["cherry-pick", "--abort"], "");
        branch.run(&dir, &["rebase", "--abort"], "");
        let ok = branch
            .run(&dir, &["checkout", "-q", "-f", "--detach", base], "")
            .ok()
            && branch.run(&dir, &["reset", "-q", "--hard", base], "").ok()
            && branch.run(&dir, &CLEAN_IGNORED, "").ok();
        if ok {
            if let Some(prev_branch) = prev {
                crate::watchdog::branches::delete_local_if_unused(
                    &self.real.q.branch.repo,
                    &self.real.state(""),
                    &prev_branch,
                );
            }
        }
        ok
    }

    fn dev_checked(&self, sha: &str, files: Option<&[String]>) -> DevEnd {
        if !self.prepare_train_tree(sha) {
            return DevEnd::NoFolder;
        }
        DevChecks {
            ship: self.real,
            dev: &self.train_tree().join("dev"),
            sha,
            log: Path::new(&self.real.log_of("train-dev", sha)),
            program: &|| Program::part(&self.real.q.tools),
        }
        .run(&CheckParts::asked_by(files), false)
    }

    pub(super) fn led_by_other(real: &Real) -> bool {
        let lock = DevHome::of(&real.q.tools).join("state").join(TRAIN_LOCK);
        fs::read_to_string(lock.join("pid"))
            .is_ok_and(|pid| pid.trim() != std::process::id().to_string())
            && !TryLock::dead(&lock)
    }

    fn fast_forward(&self, base: &str, car: &TrainCar, commits: &[String]) -> bool {
        if commits.is_empty() || !self.real.is_ancestor(base, &car.sha) {
            return false;
        }
        let between: Vec<String> = self
            .real
            .out(&["rev-list", "--reverse", &format!("{base}..{}", car.sha)])
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        let expected = self.real.out(&["config", "user.email"]);
        let authors_ok = expected.is_empty()
            || self
                .real
                .out(&["log", "--format=%ae", &format!("{base}..{}", car.sha)])
                .lines()
                .filter(|l| !l.is_empty())
                .all(|e| e.trim() == expected.trim());
        between == commits && authors_ok
    }

    fn reusable_green_tip(&self, base: &str, car: &TrainCar, commits: &[String]) -> Option<String> {
        let tip = self.own.green_tip_on(car, base)?;
        if tip == car.sha {
            return self.fast_forward(base, car, commits).then_some(tip);
        }
        let count = self
            .real
            .out(&["rev-list", "--count", &format!("{base}..{tip}")])
            .parse::<usize>()
            .ok()?;
        (count == commits.len()).then_some(tip)
    }

    fn restack_all(&self, stacked: &[StackedCar]) -> Option<Vec<StackedCar>> {
        let mut base = self.real.main_head();
        let mut moved = Vec::with_capacity(stacked.len());
        for item in stacked {
            base = self.stack_car(&base, &item.car)?;
            moved.push(StackedCar {
                car: item.car.clone(),
                tip: base.clone(),
            });
        }
        Some(moved)
    }
}

impl TrainWorld for TrainReal<'_> {
    fn enqueue(&self, car: &TrainCar) {
        let dir = self.queue_dir();
        if let Err(err) = fs::create_dir_all(&dir) {
            eprintln!("trainworld: could not create {}: {err}", dir.display());
        }
        let path = dir.join(Self::car_file_name(car));
        if let Ok(json) = serde_json::to_string(car) {
            if let Err(err) = files::put_unique(&path, &format!("{json}\n")) {
                eprintln!("trainworld: could not write {}: {err}", path.display());
            }
        }
    }

    fn dequeue_batch(&self, max: usize) -> Vec<TrainCar> {
        let mut waiting = self.waiting_cars();
        waiting.retain(|car| !self.stays_out(car));
        let mut batch = MergeTrain::boards(waiting, &|car| self.own.saved(car), &|base, sha| {
            self.real.is_ancestor(base, sha)
        });
        batch.truncate(max);
        batch.retain(|car| self.take_out(car));
        for car in &batch {
            self.record_seen(&car.sha);
        }
        batch
    }

    fn try_lead(&self) -> bool {
        TryLock::take(&self.state(TRAIN_LOCK))
    }

    fn release_lead(&self) {
        TryLock::free(&self.state(TRAIN_LOCK));
    }

    fn write_result(&self, id: &str, result: &TrainResult) {
        self.own.unmark(id);
        let dir = self.done_dir();
        if let Err(err) = fs::create_dir_all(&dir) {
            eprintln!("trainworld: could not create {}: {err}", dir.display());
        }
        let path = dir.join(format!("{}.json", Self::safe_id(id)));
        if let Ok(json) = serde_json::to_string(&SavedResult::from_result(result)) {
            if let Err(err) = files::put_unique(&path, &format!("{json}\n")) {
                eprintln!("trainworld: could not write {}: {err}", path.display());
            }
        }
    }

    fn read_result(&self, id: &str) -> Option<TrainResult> {
        let path = self.done_dir().join(format!("{}.json", Self::safe_id(id)));
        let text = fs::read_to_string(&path).ok()?;
        let saved: SavedResult = serde_json::from_str(&text).ok()?;
        if let Err(err) = fs::remove_file(&path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("trainworld: could not remove {}: {err}", path.display());
            }
        }
        Some(saved.into_result())
    }

    fn coalesce_secs(&self) -> u64 {
        self.real.coalesce.unwrap_or(super::train::COALESCE_SECS)
    }

    fn fetch_main(&self) -> String {
        self.real.fetch();
        self.real.main_head()
    }

    fn stack_car(&self, base: &str, car: &TrainCar) -> Option<String> {
        self.record_seen(&car.sha);
        let commits = self.car_commits(car);
        if commits.is_empty() {
            return self.prepare_train_tree(base).then(|| base.to_string());
        }
        if let Some(tip) = self.reusable_green_tip(base, car, &commits) {
            return self.prepare_train_tree(&tip).then_some(tip);
        }
        if self.fast_forward(base, car, &commits) {
            return self.prepare_train_tree(&car.sha).then(|| car.sha.clone());
        }
        if !self.prepare_train_tree(base) {
            return None;
        }
        let dir = self.train_tree();
        let with = Clash::drivers(&self.real.q.tools);
        let branch = &self.real.q.branch;
        for commit in &commits {
            let mut args: Vec<&str> = with.iter().map(String::as_str).collect();
            args.extend(["cherry-pick", commit.as_str()]);
            if !branch.run(&dir, &args, "").ok()
                || !branch
                    .run(
                        &dir,
                        &[
                            "commit",
                            "--amend",
                            "--no-edit",
                            "--reset-author",
                            "--no-verify",
                        ],
                        "",
                    )
                    .ok()
            {
                branch.run(&dir, &["cherry-pick", "--abort"], "");
                branch.run(&dir, &["reset", "-q", "--hard", base], "");
                return None;
            }
        }
        let head = branch
            .run(&dir, &["rev-parse", "HEAD"], "")
            .stdout
            .trim()
            .to_string();
        (!head.is_empty()).then_some(head)
    }

    fn check_tip(
        &self,
        stacked: &[StackedCar],
        stop: &dyn Fn() -> bool,
    ) -> Result<TrainCheck, RunCancelled> {
        self.checked(stacked, None, stop)
    }

    fn push_tip(&self, stacked: &[StackedCar]) -> Landed {
        let Some(last) = stacked.last() else {
            return Landed::Refused;
        };
        let mut cars = stacked.to_vec();
        let mut tip = last.tip.clone();
        let mut last_checked = self.real.cloud_checked(&tip).then(|| tip.clone());
        let mut replays = 0;
        let _door = Door::take(
            self.real,
            &format!("train landing of {}", short(&tip)),
            "lands the merge train",
        );
        self.real.fetch();
        loop {
            if !self.real.is_ancestor(MAIN, &tip) {
                if replays == TRAIN_REPLAYS {
                    return Landed::Refused;
                }
                let Some(moved) = self.restack_all(&cars) else {
                    return Landed::Refused;
                };
                let Some(moved_tip) = moved.last().map(|item| item.tip.clone()) else {
                    return Landed::Refused;
                };
                let changed = !Push::moved(self.real, &tip, &moved_tip).is_empty();
                replays += u32::from(changed);
                cars = moved;
                tip = moved_tip;
                if changed {
                    match self.checked(&cars, last_checked.as_deref(), &|| {
                        self.a_car_is_red_alone(&cars)
                    }) {
                        Ok(TrainCheck::Green) => {
                            if self.real.cloud_checked(&tip) {
                                last_checked = Some(tip.clone());
                            }
                        }
                        checked => {
                            return Landed::Rechecked {
                                stacked: cars,
                                checked,
                            }
                        }
                    }
                }
            }
            let held = Held::take(
                self.real,
                &format!("train push of {}", short(&tip)),
                "pushes the merge train",
            );
            self.real.fetch();
            if !self.real.is_ancestor(MAIN, &tip) {
                drop(held);
                continue;
            }
            if !self.real.push(&tip) {
                return Landed::Refused;
            }
            self.real.say(&format!("  pushed {} to main", short(&tip)));
            for item in &cars {
                Flight::note_pushed_for(
                    self.real,
                    self.real,
                    &item.car.folder,
                    &item.car.sha,
                    &tip,
                );
            }
            let mut kind = self.real.kind_left();
            for item in &cars {
                if Push::bumps(&item.car.lane) {
                    let bump = Push::bump_of(
                        self.real,
                        self.real,
                        self.real,
                        &item.car.lane,
                        Some(&item.car.folder),
                        &item.car.sha,
                    );
                    kind = Push::bigger(&kind, bump);
                }
            }
            self.real.keep_kind(&kind);
            self.update_lane_marks(&cars, &tip);
            return Landed::Pushed(tip);
        }
    }

    fn mark_shipped(&self, stacked: &[StackedCar], sha: &str) {
        for item in stacked {
            Flight::note_pushed_for(self.real, self.real, &item.car.folder, &item.car.sha, sha);
            Flight::mark_shipped(
                self.real,
                self.real,
                self.real,
                &item.car.folder,
                &item.car.titles,
                sha,
            );
        }
    }

    fn sleep(&self, seconds: u64) {
        self.real.sleep(seconds);
    }

    fn now(&self) -> i64 {
        self.real.seconds()
    }

    fn stopped(&self) -> bool {
        StopAll::stops_now(&fs::read_to_string(self.state(STOPPED)).unwrap_or_default())
    }
}

impl TrainLog for TrainReal<'_> {
    fn say(&self, line: &str) {
        self.real.say(line);
    }
}

impl OwnChecks for TrainReal<'_> {
    fn own_start(&self, car: &TrainCar) {
        self.own.start(car);
    }

    fn own_of(&self, car: &TrainCar) -> Option<Own> {
        self.own.look(car)
    }

    fn own_end(&self, car: &TrainCar) {
        self.own.end(car);
    }

    fn take_out(&self, car: &TrainCar) -> bool {
        fs::remove_file(self.queue_dir().join(Self::car_file_name(car))).is_ok()
    }

    fn proven_on(&self, main: &str, stacked: &[StackedCar]) -> Option<StackedCar> {
        let tip_for = |car: &TrainCar| {
            let commits = self.car_commits(car);
            self.reusable_green_tip(main, car, &commits).or_else(|| {
                (self.own.saved(car) == Some(Own::Green) && self.fast_forward(main, car, &commits))
                    .then(|| car.sha.clone())
            })
        };
        if let Some(found) = stacked.iter().find_map(|item| {
            tip_for(&item.car).map(|tip| StackedCar {
                car: item.car.clone(),
                tip,
            })
        }) {
            return Some(found);
        }
        let mut waiting = self.waiting_cars();
        waiting.retain(|car| !self.stays_out(car));
        waiting
            .into_iter()
            .find_map(|car| tip_for(&car).map(|tip| StackedCar { car, tip }))
    }
}
