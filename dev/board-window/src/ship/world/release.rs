use super::super::cargo::{Cargo, CargoEnd, Checks, SlotWait};
use super::super::clock::Clock;
use super::super::flight::Flight;
use super::super::git::{CutEnd, DraftRelease, ReleaseState};
use super::super::held::LandingTurn;
use super::super::lane::Lane;
use super::super::macwait::MacWait;
use super::super::process::Process;
use super::super::prw::Prw;
use super::super::release::{ReleaseCut, ScanStop, ShipRelease, SymbolsKeep};
use super::super::steps::Steps;
use super::super::suite::Suite;
use super::super::symbols::{self, Symbols};
use super::super::ShipWorld;
use super::{Real, ASK_LIMIT, KIND, LOCK, ROOM_LOOK, SCAN_STOPPED_EXIT};
use crate::actionsapi::{ActionsApi, HOST};
use crate::cmds::devhome::DevHome;
use crate::cmds::files;
use crate::cmds::githubrelease::{GithubRelease, Repo};
use crate::cmds::lanemark::LaneMark;
use crate::cmds::releasebuild;
use crate::control::start::STOPPED;
use crate::control::stop::StopAll;
use crate::github::Github;
use crate::githubrun::COPY;
use crate::loops::gate::GateAsk;
use crate::program::Program;
use crate::testsjob;
use crate::Error;
use std::fs;
use std::process::{Command, Stdio};

impl DraftRelease for Real {
    fn release_state(&self, version: &str) -> ReleaseState {
        if version.is_empty() {
            return ReleaseState::Published;
        }
        let repo = match Repo::from_git(&self.q.branch.repo) {
            Ok(repo) => repo,
            Err(why) => return ReleaseState::Unknown(why.to_string()),
        };
        Self::inspect_release_state(&Github::new(), &repo, version)
    }

    fn resume_draft(&self, version: &str) -> CutEnd {
        self.run_release_script(version, version, &[version, "--resume"], None)
    }
}

impl Real {
    pub fn inspect_release_state(gh: &Github, repo: &Repo, version: &str) -> ReleaseState {
        match GithubRelease::inspect_optional(gh, repo, version) {
            Ok(Some(view)) if !view.draft => ReleaseState::Published,
            Ok(Some(_) | None) => ReleaseState::Unpublished,
            Err(why) => ReleaseState::Unknown(why.to_string()),
        }
    }

    pub fn github_builds_release(&self) -> bool {
        self.github_builds_release_with(|| ActionsApi::new().variable(releasebuild::SWITCH))
    }

    pub fn github_builds_release_with(
        &self,
        switch: impl FnOnce() -> Result<Option<String>, Error>,
    ) -> bool {
        if std::env::var("PR_WATCH_LOCAL_REMOTES_ONLY").ok().as_deref() == Some("1") {
            return false;
        }
        let Ok(repo) = Repo::from_git(&self.q.branch.repo) else {
            return false;
        };
        if repo.host != HOST || repo.slug != COPY {
            return false;
        }
        matches!(switch(), Ok(Some(value)) if value == "on")
    }

    pub(super) fn run_release_script(
        &self,
        version: &str,
        rev: &str,
        args: &[&str],
        release_tests: Option<&str>,
    ) -> CutEnd {
        let rel = self.work.join("release");
        let log = self.release_log(version);
        let sessions = DevHome::of(&self.q.tools).join("sessions");
        if let Err(err) = fs::create_dir_all(&sessions) {
            eprintln!("ship: could not create {}: {err}", sessions.display());
        }
        let Ok(file) = fs::File::create(&log) else {
            return CutEnd::Failed;
        };
        let Ok(errors) = file.try_clone() else {
            return CutEnd::Failed;
        };
        let on_github = (self.release_on_github)(self);
        let _slot = (!on_github).then(|| {
            let first = Cargo::slots_in(&self.cargo)[0].clone();
            self.take_slot(
                &first,
                &format!("release {version}"),
                "cuts the release",
                None,
            )
        });
        if !rel.is_dir() {
            self.add_detached_tree(&rel, rev);
        }
        if self
            .q
            .branch
            .run(
                &rel,
                &["checkout", "-q", "-f", "-B", "release-cut", rev],
                "",
            )
            .ok()
        {
            self.q
                .branch
                .run(&rel, &["branch", "-q", "--set-upstream-to=origin/main"], "");
        }
        let mut script = Command::new(Program::of(&self.q.tools));
        script.args(["run", "release-cut"]).args(args);
        script
            .current_dir(&rel)
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(errors);
        Process::own_env(&mut script);
        if on_github {
            script.env_remove(Process::SLOT_HELD);
        }
        let (tools, run) = (self.q.tools.display(), Program::run_line(&self.q.tools));
        script
            .env("PRW_DEV", Program::of(&self.q.tools))
            .env("SHIP_LOCK_FOR", format!("the runner's release {version}"))
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "core.attributesFile")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("{tools}/runner/changelog.attributes"),
            )
            .env("GIT_CONFIG_KEY_1", "merge.changelog.driver")
            .env(
                "GIT_CONFIG_VALUE_1",
                format!("{run} changelog-merge %O %A %B"),
            );
        if let Some(tests) = release_tests {
            script.env("RELEASE_TESTS", tests);
        }
        match script.status() {
            Ok(status) if status.success() => CutEnd::Released,
            Ok(status) if status.code() == Some(SCAN_STOPPED_EXIT) => {
                let said = fs::read_to_string(&log)
                    .ok()
                    .and_then(|text| {
                        text.lines()
                            .rev()
                            .map(str::trim)
                            .find(|line| !line.is_empty())
                            .map(String::from)
                    })
                    .unwrap_or_else(|| "it said nothing".to_string());
                CutEnd::ScanStopped(said)
            }
            _ => CutEnd::Failed,
        }
    }
}

impl ScanStop for Real {
    fn scan_pause(&self, why: &str) -> Result<(), Error> {
        let stamp = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S").to_string();
        let pause = crate::control::holds::Pause {
            at: stamp,
            why: why.trim().to_string(),
            by_scan: true,
        };
        crate::control::holds::Holds::set(
            &DevHome::of(&self.q.tools).join("state"),
            crate::control::holds::Kind::Paused,
            "release",
            &pause.value(),
        )
    }

    fn lift_scan_pause(&self) {
        let state = DevHome::of(&self.q.tools).join("state");
        if crate::control::holds::Holds::read(&state)
            .ok()
            .and_then(|holds| holds.paused.get("release").map(|p| p.by_scan))
            .unwrap_or(false)
        {
            if let Err(why) = crate::control::holds::Holds::set_text(
                &state,
                crate::control::holds::Kind::Paused,
                "release",
                "",
            ) {
                self.say(&format!("holds: release pause not saved: {why}"));
            }
        }
    }
}

impl SymbolsKeep for Real {
    fn keep_symbols(&self, version: &str) {
        let dev_home = DevHome::of(&self.q.tools);
        let source = self.work.join("release").join(symbols::BUILT);
        if let Err(why) = Symbols::keep(&dev_home, &source, version) {
            self.say(&format!("  symbols {version}: not kept ({why})"));
        }
    }
}

impl ShipRelease for Real {
    fn hold(&self, what: &str, next: &str) {
        self.take_lock(&self.state(LOCK), what, next, None);
        *self.locked.borrow_mut() = Some((what.to_string(), next.to_string()));
    }

    fn let_go(&self) {
        if self.locked.borrow_mut().take().is_some() {
            if let Err(err) = fs::remove_dir_all(self.state(LOCK)) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("ship: could not remove {LOCK}: {err}");
                }
            }
        }
    }

    fn say(&self, line: &str) {
        Self::line_out(&self.q.tools, &self.lane.tag, line, self.loud);
        self.said.borrow_mut().push(line.to_string());
    }

    fn shipped(&self, sha: &str) {
        if self.lane.is_hand() {
            return;
        }
        if let Err(why) = LaneMark::run(
            &self.q.tools,
            &[
                self.lane.marks.clone(),
                "shipped".to_string(),
                sha.to_string(),
            ],
        ) {
            self.say(&format!("  the last shipped sha was not kept: {why}"));
        }
    }

    fn kind_left(&self) -> String {
        fs::read_to_string(self.state(KIND))
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn keep_kind(&self, kind: &str) {
        let path = self.state(KIND);
        if kind.is_empty() {
            if let Err(err) = fs::remove_file(&path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("ship: could not remove {}: {err}", path.display());
                }
            }
        } else if let Err(err) = files::put_unique(&path, &format!("{kind}\n")) {
            eprintln!("ship: could not write {}: {err}", path.display());
        }
    }

    fn keep_failed(&self, version: &str) -> String {
        ReleaseCut::keep_failed(&self.release_log(version), jiff::Timestamp::now())
            .display()
            .to_string()
    }

    fn mac_waits(&self) -> Result<Vec<MacWait>, Error> {
        MacWait::list_of(&Prw::ask(
            &Prw::path(&self.q.tools),
            &["mac-waits", "--json"],
            ASK_LIMIT,
        )?)
    }

    fn wait_for_source(&self) -> bool {
        let (held, door) = (self.locked.borrow().clone(), self.landing.borrow().clone());
        self.let_go();
        self.leave();
        loop {
            Clock::sleep(self, ROOM_LOOK);
            if StopAll::stops_now(&fs::read_to_string(self.state(STOPPED)).unwrap_or_default()) {
                return false;
            }
            let (tools, lane) = (
                self.q.tools.clone(),
                Lane::state_of(&self.lane.env).to_string(),
            );
            if GateAsk::has_room_at(&tools, &lane, &mut |line| ShipRelease::say(self, line)) {
                break;
            }
        }
        if let Some((what, next)) = door {
            self.enter(&what, &next);
        }
        if let Some((what, next)) = held {
            self.hold(&what, &next);
        }
        true
    }

    fn cargo_steps(
        &self,
        sha: &str,
        checks: &Checks,
        steps: Steps,
        wait: SlotWait,
        cancel: &dyn Fn() -> bool,
    ) -> Option<(CargoEnd, String)> {
        let log = self.log_of(steps.log(), sha);
        if cancel() {
            return Some((CargoEnd::Cancelled, log));
        }
        self.fix_tree(sha)
            .then(|| (self.run_cargo(sha, &log, checks, steps, wait, cancel), log))
    }

    fn flight(&self, folder: &str) -> Option<Flight> {
        serde_json::from_str(&fs::read_to_string(self.flight_file(folder)).ok()?).ok()
    }

    fn set_flight(&self, folder: &str, record: Option<&Flight>) {
        if Lane::hand_pid(folder).is_some() {
            return;
        }
        let file = self.flight_file(folder);
        match record.and_then(|r| serde_json::to_string(r).ok()) {
            Some(line) => {
                if let Err(err) = files::put_unique(&file, &format!("{line}\n")) {
                    eprintln!("ship: could not write {}: {err}", file.display());
                }
            }
            None => {
                if let Err(err) = fs::remove_file(&file) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("ship: could not remove {}: {err}", file.display());
                    }
                }
            }
        }
    }

    fn suite(&self, sha: &str) -> Suite {
        testsjob::world::Real::at(&self.q.tools).release_suite(sha)
    }

    fn test_passes(&self, sha: &str, tests: &[String]) -> bool {
        testsjob::world::Real::at(&self.q.tools).test_passes(sha, tests)
    }
}
