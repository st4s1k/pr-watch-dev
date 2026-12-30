use super::cargo::{Checks, SlotWait};
use super::cicheck::{CiCheck, CiOutcome, CiWorld, OWN_BRANCHES};
use super::cirun::CiRun;
use super::ciworld::RealCi;
use super::clash::Clash;
use super::clock::Clock;
use super::git::{CloudChecks, Git};
use super::push::Push;
use super::release::ShipRelease;
use super::savedchecks::SavedChecks;
use super::train::{RedFail, StackedCar, TrainCar};
use super::trainworld::TrainReal;
use super::trylock::TryLock;
use super::world::{Real, CLEAN_IGNORED};
use super::wrong::Failing;
use super::MAIN;
use crate::cmds::files;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Own {
    Running,
    Green,
    Red(RedFail),
}

pub trait OwnChecks {
    fn own_start(&self, _car: &TrainCar) {}
    fn own_of(&self, _car: &TrainCar) -> Option<Own> {
        None
    }
    fn own_end(&self, _car: &TrainCar) {}
    fn take_out(&self, _car: &TrainCar) -> bool {
        false
    }
    fn a_car_is_red_alone(&self, stacked: &[StackedCar]) -> bool {
        stacked.len() >= 2
            && stacked
                .iter()
                .any(|item| matches!(self.own_of(&item.car), Some(Own::Red(_))))
    }
    fn proven_on(&self, main: &str, stacked: &[StackedCar]) -> Option<StackedCar>;
}

#[derive(Serialize, Deserialize)]
enum SavedOwn {
    Running,
    Green,
    GreenOn {
        base: String,
        tip: String,
    },
    Red {
        bad: Vec<String>,
        log: String,
        checks: Option<SavedChecks>,
    },
}

impl SavedOwn {
    fn from_own(own: &Own) -> Self {
        match own {
            Own::Running => Self::Running,
            Own::Green => Self::Green,
            Own::Red(fail) => Self::Red {
                bad: fail.bad.clone(),
                log: fail.log.clone(),
                checks: SavedChecks::of(&fail.failing),
            },
        }
    }

    fn into_own(self) -> Own {
        match self {
            Self::Running => Own::Running,
            Self::Green | Self::GreenOn { .. } => Own::Green,
            Self::Red { bad, log, checks } => Own::Red(RedFail {
                bad,
                log,
                failing: SavedChecks::failing(checks),
            }),
        }
    }
}

struct CheckedTip {
    base: String,
    tip: String,
}

struct Prepared {
    base: String,
    tip: String,
    checks: Checks,
}

struct Going {
    id: String,
    branch: &'static str,
    base: String,
    tip: String,
    checks: Checks,
    run: CiRun,
}

enum Turn {
    New,
    Ready(Box<Prepared>),
    Going(Box<Going>),
    Over,
}

pub struct OwnReal<'a> {
    real: &'a Real,
    turn: RefCell<Turn>,
}

impl<'a> OwnReal<'a> {
    pub fn of(real: &'a Real) -> Self {
        Self {
            real,
            turn: RefCell::new(Turn::New),
        }
    }

    pub fn green_tip_on(&self, car: &TrainCar, base: &str) -> Option<String> {
        match self.saved_raw(car)? {
            SavedOwn::GreenOn { base: on, tip }
                if on == base && !tip.is_empty() && self.real.is_ancestor(base, &tip) =>
            {
                Some(tip)
            }
            _ => None,
        }
    }

    pub fn quick_for_own(
        clock: &dyn Clock,
        cloud: &dyn CloudChecks,
        release: &dyn ShipRelease,
        sha: &str,
        checks: &Checks,
    ) -> Result<(), Option<Own>> {
        let pre = if checks.needs_macos() {
            Push::quick_checked(clock, cloud, release, sha, checks, SlotWait::SkipIfBusy)
                .map(|_| ())
        } else {
            Push::fmt_checked(clock, release, sha, checks)
        };
        match pre {
            Ok(()) => Ok(()),
            Err(Some(b)) => Err(Some(Own::Red(RedFail {
                bad: b.bad,
                log: b.log,
                failing: b.failing,
            }))),
            Err(None) => Err(None),
        }
    }

    pub(super) fn start(&self, car: &TrainCar) {
        self.start_using(car, None);
    }

    pub fn start_with_ci(&self, car: &TrainCar, ci: &dyn CiWorld) {
        self.start_using(car, Some(ci));
    }

    fn start_using(&self, car: &TrainCar, custom_ci: Option<&dyn CiWorld>) {
        let prepared = match self.turn.replace(Turn::Over) {
            Turn::New => match self
                .prepare_checked(car)
                .and_then(|checked| self.needs(car, checked))
            {
                Some(prepared) => prepared,
                None => return,
            },
            Turn::Ready(prepared) => *prepared,
            other => {
                self.turn.replace(other);
                return;
            }
        };
        let Some(branch) = OWN_BRANCHES
            .into_iter()
            .find(|branch| TryLock::take(&self.slot(branch)))
        else {
            let file = self.file(car);
            if let Err(err) = fs::remove_file(&file) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("ownchecks: could not remove {}: {err}", file.display());
                }
            }
            self.turn.replace(Turn::Ready(Box::new(prepared)));
            return;
        };
        self.save(car, &Own::Running);
        match Self::quick_for_own(
            self.real,
            self.real,
            self.real,
            &prepared.tip,
            &prepared.checks,
        ) {
            Ok(()) => {}
            Err(Some(red)) => {
                TryLock::free(&self.slot(branch));
                self.remove_tree(&car.id);
                self.save(car, &red);
                return;
            }
            Err(None) => {
                TryLock::free(&self.slot(branch));
                self.forget(car);
                return;
            }
        }
        let real_ci = RealCi::from(self.real, &prepared.tip);
        let ci: &dyn CiWorld = custom_ci.unwrap_or(&real_ci);
        let Some(run) = CiCheck::own_start(ci, &prepared.tip, branch) else {
            TryLock::free(&self.slot(branch));
            self.forget(car);
            return;
        };
        self.turn.replace(Turn::Going(Box::new(Going {
            id: car.id.clone(),
            branch,
            base: prepared.base,
            tip: prepared.tip,
            checks: prepared.checks,
            run,
        })));
    }

    pub(super) fn look(&self, car: &TrainCar) -> Option<Own> {
        self.look_using(car, None)
    }

    pub fn look_with_ci(&self, car: &TrainCar, ci: &dyn CiWorld) -> Option<Own> {
        self.look_using(car, Some(ci))
    }

    fn look_using(&self, car: &TrainCar, custom_ci: Option<&dyn CiWorld>) -> Option<Own> {
        if car.pid == std::process::id() && self.mark(&car.id).exists() {
            self.stop(Turn::Over);
            self.forget(car);
            return None;
        }
        let turn = self.turn.replace(Turn::Over);
        let next = match turn {
            Turn::Going(going) if going.id == car.id => self.step(car, going, custom_ci),
            other => other,
        };
        self.turn.replace(next);
        self.saved(car)
    }

    pub(super) fn end(&self, car: &TrainCar) {
        if car.pid == std::process::id() {
            self.stop(Turn::New);
            self.forget(car);
        } else {
            let mark = self.mark(&car.id);
            if let Some(parent) = mark.parent() {
                if let Err(err) = fs::create_dir_all(parent) {
                    eprintln!("ownchecks: could not create {}: {err}", parent.display());
                }
            }
            if let Err(err) = files::put_unique(&mark, "") {
                eprintln!("ownchecks: could not write {}: {err}", mark.display());
            }
        }
    }

    fn saved_raw(&self, car: &TrainCar) -> Option<SavedOwn> {
        let text = fs::read_to_string(self.file(car)).ok()?;
        serde_json::from_str::<SavedOwn>(&text).ok()
    }

    pub(super) fn saved(&self, car: &TrainCar) -> Option<Own> {
        let own = self.saved_raw(car)?.into_own();
        (own != Own::Running || Self::alive(car)).then_some(own)
    }

    pub(super) fn forget(&self, car: &TrainCar) {
        let file = self.file(car);
        if let Err(err) = fs::remove_file(&file) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("ownchecks: could not remove {}: {err}", file.display());
            }
        }
        self.unmark(&car.id);
        self.remove_tree(&car.id);
    }

    pub(super) fn unmark(&self, id: &str) {
        let mark = self.mark(id);
        if let Err(err) = fs::remove_file(&mark) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("ownchecks: could not remove {}: {err}", mark.display());
            }
        }
    }

    pub(super) fn alive(car: &TrainCar) -> bool {
        i32::try_from(car.pid).is_ok_and(|pid| pid > 0 && files::alive(pid))
    }

    fn prepare_checked(&self, car: &TrainCar) -> Option<CheckedTip> {
        self.real.fetch();
        let main = self.real.main_head();
        if main.is_empty() || self.real.is_ancestor(&main, &car.sha) {
            return Some(CheckedTip {
                base: main,
                tip: car.sha.clone(),
            });
        }
        let commits = self.car_commits(car);
        if commits.is_empty() {
            return None;
        }
        let tip = self.cherry_pick_onto(&car.id, &main, &commits)?;
        Some(CheckedTip { base: main, tip })
    }

    fn car_commits(&self, car: &TrainCar) -> Vec<String> {
        let mut args = vec!["rev-list", "--reverse", car.sha.as_str(), "--not", MAIN];
        if !car.base.is_empty() {
            args.push(car.base.as_str());
        }
        self.real
            .out(&args)
            .lines()
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect()
    }

    fn prepare_own_tree(&self, id: &str, base: &str) -> Option<PathBuf> {
        let dir = self.tree(id);
        if !dir.is_dir() {
            if let Some(parent) = dir.parent() {
                if let Err(err) = fs::create_dir_all(parent) {
                    eprintln!("ownchecks: could not create {}: {err}", parent.display());
                }
            }
            if !self.real.add_detached_tree(&dir, base) {
                self.remove_tree(id);
                return None;
            }
        }
        let branch = &self.real.q.branch;
        branch.run(&dir, &["cherry-pick", "--abort"], "");
        branch.run(&dir, &["rebase", "--abort"], "");
        let ready = branch
            .run(&dir, &["checkout", "-q", "-f", "--detach", base], "")
            .ok()
            && branch.run(&dir, &["reset", "-q", "--hard", base], "").ok()
            && branch.run(&dir, &CLEAN_IGNORED, "").ok();
        if ready {
            Some(dir)
        } else {
            self.remove_tree(id);
            None
        }
    }

    fn cherry_pick_onto(&self, id: &str, base: &str, commits: &[String]) -> Option<String> {
        let dir = self.prepare_own_tree(id, base)?;
        let with = Clash::drivers(&self.real.q.tools);
        let branch = &self.real.q.branch;
        for commit in commits {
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
                self.remove_tree(id);
                return None;
            }
        }
        let head = branch
            .run(&dir, &["rev-parse", "HEAD"], "")
            .stdout
            .trim()
            .to_string();
        if head.is_empty() {
            self.remove_tree(id);
            None
        } else {
            Some(head)
        }
    }

    fn remove_tree(&self, id: &str) {
        let dir = self.tree(id);
        if !dir.exists() {
            return;
        }
        let folder = dir.display().to_string();
        self.real.git(&["worktree", "remove", "--force", &folder]);
        if dir.exists() {
            if let Err(err) = fs::remove_dir_all(&dir) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("ownchecks: could not remove {}: {err}", dir.display());
                }
            }
        }
        self.real.git(&["worktree", "prune"]);
    }

    fn needs(&self, car: &TrainCar, checked: CheckedTip) -> Option<Prepared> {
        if self.real.cloud_checked(&checked.tip) {
            self.save_green(car, &checked.base, &checked.tip);
            return None;
        }
        let files = self.real.changed_in(&format!("{MAIN}...{}", checked.tip));
        let checks = Checks::of_at(files.as_deref(), |path| {
            self.real.file_at(&checked.tip, path)
        });
        if !checks.is_empty() && RealCi::has_github_origin(self.real) {
            Some(Prepared {
                base: checked.base,
                tip: checked.tip,
                checks,
            })
        } else {
            self.remove_tree(&car.id);
            None
        }
    }

    fn stop(&self, after: Turn) {
        if let Turn::Going(mut going) = self.turn.replace(after) {
            going.run.cancel(&RealCi::from(self.real, &going.tip));
            TryLock::free(&self.slot(going.branch));
        }
    }

    fn step(&self, car: &TrainCar, mut going: Box<Going>, custom_ci: Option<&dyn CiWorld>) -> Turn {
        let real_ci = RealCi::from(self.real, &going.tip);
        let ci: &dyn CiWorld = custom_ci.unwrap_or(&real_ci);
        let Some(outcome) = CiCheck::own_look(ci, &mut going.run) else {
            return Turn::Going(going);
        };
        match outcome {
            CiOutcome::Green { .. } => self.save_green(car, &going.base, &going.tip),
            CiOutcome::Red { bad, log } => {
                self.remove_tree(&car.id);
                self.save(
                    car,
                    &Own::Red(RedFail {
                        bad,
                        log,
                        failing: Failing::Cargo(Box::new(going.checks)),
                    }),
                );
            }
            CiOutcome::Unavailable(_) => self.forget(car),
        }
        TryLock::free(&self.slot(going.branch));
        Turn::Over
    }

    fn save_green(&self, car: &TrainCar, base: &str, tip: &str) {
        let saved = if base.is_empty() {
            SavedOwn::Green
        } else {
            SavedOwn::GreenOn {
                base: base.to_string(),
                tip: tip.to_string(),
            }
        };
        self.save_raw(car, &saved);
    }

    fn save(&self, car: &TrainCar, own: &Own) {
        self.save_raw(car, &SavedOwn::from_own(own));
    }

    fn save_raw(&self, car: &TrainCar, saved: &SavedOwn) {
        let path = self.file(car);
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("ownchecks: could not create {}: {err}", parent.display());
            }
        }
        if let Ok(json) = serde_json::to_string(saved) {
            if let Err(err) = files::put_unique(&path, &format!("{json}\n")) {
                eprintln!("ownchecks: could not write {}: {err}", path.display());
            }
        }
    }

    fn tree(&self, id: &str) -> PathBuf {
        self.real
            .work
            .join(format!("own-{}", TrainReal::safe_id(id)))
    }

    fn file(&self, car: &TrainCar) -> PathBuf {
        self.path(&car.id, "json")
    }

    fn mark(&self, id: &str) -> PathBuf {
        self.path(id, "stop")
    }

    fn path(&self, id: &str, kind: &str) -> PathBuf {
        self.real
            .state("train-own")
            .join(format!("{}.{kind}", TrainReal::safe_id(id)))
    }

    fn slot(&self, branch: &str) -> PathBuf {
        let name = branch.rsplit('/').next().unwrap_or(branch);
        self.real.state(&format!(".{name}.lock"))
    }
}
