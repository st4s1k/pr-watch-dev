use super::super::cargo::{Cargo, CargoEnd, Checks, RunUntil, SlotWait, BOARD_CRATE};
use super::super::held::{CutLock, LandingTurn, RunsSince};
use super::super::hold::{LockWorld, OnStop, Slot, Step};
use super::super::leftovers::Leftovers;
use super::super::release::ShipRelease;
use super::super::short;
use super::super::steps::Steps;
use super::super::trylock::TryLock;
use super::{Real, CUT, LANDING, LOCK};
use crate::cmds::devhome::DevHome;
use crate::cmds::files;
use crate::cmds::targetsweep::TargetSweep;
use crate::cmds::testsweep::TestSweep;
use crate::program::Program;
use crate::progress::lines::Lines;
use crate::watchdog::pressure;
use jiff::Timestamp;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

impl Real {
    fn lock_kind(lock: &Path) -> &'static str {
        match lock.file_name().and_then(|n| n.to_str()) {
            Some(LOCK) => "ship-lock",
            Some(LANDING) => "landing-lock",
            _ => "lock",
        }
    }

    pub fn take_lock(&self, lock: &Path, what: &str, next: &str, log: Option<&Path>) {
        self.take_any(
            &[lock.to_path_buf()],
            Self::lock_kind(lock),
            what,
            next,
            log,
            OnStop::EndWait,
        );
    }

    pub fn take_slot(&self, first: &Path, what: &str, next: &str, log: Option<&Path>) -> Slot {
        self.take_slot_until(first, what, next, log, &|| false)
            .unwrap_or_else(|| Slot(first.to_path_buf()))
    }

    pub fn take_slot_until(
        &self,
        first: &Path,
        what: &str,
        next: &str,
        log: Option<&Path>,
        cancel: &dyn Fn() -> bool,
    ) -> Option<Slot> {
        if !self.wait_for_processes_until(what, cancel) {
            return None;
        }
        self.take_any_until(
            &Cargo::slots_beside(first),
            "cargo-lock",
            &Step {
                who: &self.lane.who,
                what,
                next,
            },
            log,
            OnStop::EndWait,
            cancel,
        )
        .map(Slot)
    }

    pub fn try_take_slot(&self, first: &Path, what: &str, next: &str) -> Option<Slot> {
        let state = DevHome::of(&self.q.tools).join("state");
        if pressure::held_in(&state) {
            return None;
        }
        let locks = Cargo::slots_beside(first);
        if let Some(parent) = locks[0].parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("ship: could not create {}: {err}", parent.display());
            }
        }
        let stopped = self.state(crate::control::start::STOPPED);
        let pid = std::process::id().to_string();
        let w = LockWorld {
            stopped: &|| fs::read_to_string(&stopped).unwrap_or_default(),
            alive: &|pid| pid.parse::<i32>().is_ok_and(|p| p > 0 && files::alive(p)),
            sleep: &|_| {},
            say: &|_| {},
            ahead: false,
        };
        w.try_hold_any(
            &locks,
            &pid,
            &Step {
                who: &self.lane.who,
                what,
                next,
            },
        )
        .map(Slot)
    }

    pub fn whole_sweep_roots(steps: Steps, checks: &Checks) -> Vec<&'static str> {
        if steps != Steps::All {
            return vec![];
        }
        let mut roots = vec![];
        if checks.app && checks.touched.is_empty() {
            roots.push("");
        }
        if checks.devboard || checks.crates.contains(&BOARD_CRATE) {
            roots.push(BOARD_CRATE);
        }
        roots
    }

    pub(super) fn run_cargo(
        &self,
        sha: &str,
        log: &str,
        checks: &Checks,
        steps: Steps,
        wait: SlotWait,
        cancel: &dyn Fn() -> bool,
    ) -> CargoEnd {
        let (fix, tools, build) = (self.fix(), self.q.tools.clone(), short(sha));
        let lock = Cargo::slots_in(&self.cargo)[0].clone();
        let sweeper = self.cargo.clone();
        let sweep_roots = Self::whole_sweep_roots(steps, checks);
        let mut stamped = false;
        let mut flakes: Vec<String> = vec![];
        let mut around = |run: &mut RunUntil| {
            let what = format!("cargo of {build}");
            let _slot = match wait {
                SlotWait::Block => {
                    self.say(&format!("  {build} waits for the cargo lock"));
                    let Some(slot) = self.take_slot_until(
                        &lock,
                        &what,
                        &format!("runs {what}"),
                        Some(Path::new(log)),
                        cancel,
                    ) else {
                        return CargoEnd::Cancelled;
                    };
                    slot
                }
                SlotWait::SkipIfBusy => {
                    let Some(slot) = self.try_take_slot(&lock, &what, &format!("runs {what}"))
                    else {
                        self.say(&format!(
                            "  {build} skips quick checks (cargo slots busy, cloud check runs)"
                        ));
                        return CargoEnd::Skipped;
                    };
                    slot
                }
            };
            if cancel() {
                return CargoEnd::Cancelled;
            }
            if !sweep_roots.is_empty() {
                if let Err(why) = TargetSweep::stamp_roots(&sweeper, &tools, &fix, &sweep_roots) {
                    self.say(&format!("  target-sweep: {why}"));
                } else {
                    stamped = true;
                }
            }
            self.say(&format!("  {build} runs {}", steps.name()));
            let end = run();
            let ended = Leftovers::end(&fix, "cargo check", &tools);
            if !ended.is_empty() {
                self.say(&ended);
            }
            if let Err(err) = TestSweep::run(&tools, &[fix.display().to_string()]) {
                eprintln!("ship: test-sweep failed: {err}");
            }
            end
        };
        let (root, program) = (Cargo::rust_root(&fix), Program::cargo());
        let cargo = Cargo {
            root: &root,
            log: Path::new(log),
            program: &program,
        };
        let mut on_flakes = |tests: &[String]| flakes.extend_from_slice(tests);
        let end = cargo.run_until(steps, checks, &mut around, &mut on_flakes, cancel);
        if !flakes.is_empty() {
            self.flaky(sha, &flakes);
        }
        if stamped && matches!(&end, CargoEnd::Ran(bad) if bad.is_empty()) {
            if let Err(why) = TargetSweep::used_roots(&tools, &sweeper, &fix, &sweep_roots) {
                self.say(&format!("  target-sweep: {why}"));
            }
        }
        end
    }

    fn wait_for_processes_until(&self, what: &str, cancel: &dyn Fn() -> bool) -> bool {
        let state = DevHome::of(&self.q.tools).join("state");
        let stopped = self.state(crate::control::start::STOPPED);
        pressure::wait_for_room(
            &|| pressure::held_in(&state),
            &|| stopped.is_file() || cancel(),
            &|line| {
                let line = format!("  {what} waits: {line}");
                Self::line_out(&self.q.tools, &self.lane.tag, &line, self.loud);
            },
            &|seconds| std::thread::sleep(Duration::from_secs(seconds)),
        );
        !cancel()
    }

    fn take_any(
        &self,
        locks: &[PathBuf],
        kind: &str,
        what: &str,
        next: &str,
        log: Option<&Path>,
        on_stop: OnStop,
    ) -> PathBuf {
        self.take_any_until(
            locks,
            kind,
            &Step {
                who: &self.lane.who,
                what,
                next,
            },
            log,
            on_stop,
            &|| false,
        )
        .unwrap_or_else(|| locks[0].clone())
    }

    fn take_any_until(
        &self,
        locks: &[PathBuf],
        kind: &str,
        step: &Step,
        log: Option<&Path>,
        on_stop: OnStop,
        cancel: &dyn Fn() -> bool,
    ) -> Option<PathBuf> {
        let _wait = tracing::info_span!("wait", "for" = kind, what = step.what).entered();
        if let Some(parent) = locks[0].parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("ship: could not create {}: {err}", parent.display());
            }
        }
        let stopped = self.state(crate::control::start::STOPPED);
        let (tools, tag, loud) = (&self.q.tools, &self.lane.tag, self.loud);
        let pid = std::process::id().to_string();
        let holds = |name: &str| {
            fs::read_to_string(self.state(name).join("pid")).is_ok_and(|on| on.trim() == pid)
        };
        let w = LockWorld {
            stopped: &|| match on_stop {
                OnStop::EndWait => fs::read_to_string(&stopped).unwrap_or_default(),
                OnStop::KeepWaiting => String::new(),
            },
            alive: &|pid| pid.parse::<i32>().is_ok_and(|p| p > 0 && files::alive(p)),
            sleep: &|seconds| std::thread::sleep(Duration::from_secs(seconds)),
            say: &|line| {
                Self::line_out(tools, tag, line, loud);
                let file = log.and_then(|log| {
                    fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(log)
                        .ok()
                });
                if let Some(mut file) = file {
                    if let Err(err) = writeln!(file, "{}", line.trim()) {
                        eprintln!("ship: could not write lock log: {err}");
                    }
                }
            },
            ahead: on_stop == OnStop::EndWait && (holds(LOCK) || holds(LANDING)),
        };
        w.hold_any_until(locks, &pid, step, cancel)
    }
}

impl LandingTurn for Real {
    fn enter(&self, what: &str, next: &str) {
        self.take_lock(&self.state(LANDING), what, next, None);
        *self.landing.borrow_mut() = Some((what.to_string(), next.to_string()));
    }

    fn leave(&self) {
        if self.landing.borrow_mut().take().is_some() {
            if let Err(err) = fs::remove_dir_all(self.state(LANDING)) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("ship: could not remove {LANDING}: {err}");
                }
            }
        }
    }
}

impl CutLock for Real {
    fn take_cut(&self) -> Result<(), RunsSince> {
        let lock = self.state(CUT);
        if TryLock::take(&lock) {
            return Ok(());
        }
        let since = fs::metadata(lock.join("pid"))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| Timestamp::try_from(t).ok())
            .map_or_else(|| "earlier".to_string(), Lines::hm);
        Err(RunsSince(since))
    }

    fn free_cut(&self) {
        TryLock::free(&self.state(CUT));
    }

    fn hold_past_stop(&self, what: &str, next: &str) {
        let lock = self.state(LOCK);
        let kind = Self::lock_kind(&lock);
        self.take_any(&[lock], kind, what, next, None, OnStop::KeepWaiting);
        *self.locked.borrow_mut() = Some((what.to_string(), next.to_string()));
    }
}
