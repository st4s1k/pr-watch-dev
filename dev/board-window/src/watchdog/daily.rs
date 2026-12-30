use super::clock::Clock;
use super::releases::Releases;
use super::sessions::Sessions;
use super::state::{read_holds, WatchState};
use super::trouble::CUT;
use crate::cmds::devhome::DevHome;
use crate::cmds::docsweep::sweep::DOCS_SWEEP;
pub use crate::cmds::groomcheck::SWEEP;
use crate::cmds::securityscan::state::{SecurityState, SECURITY_FILE};
use crate::loops::digs::DIG;
use crate::program::Program;
use crate::reader::holds::pause_id;
use crate::reader::jobclock::DAY;
use crate::ship::git::Git as Ship;
use crate::ship::release::ReleaseCut;
use crate::ship::world::KIND;
use std::path::Path;

const CUT_TRIED: &str = ".watchdog-cut";
const CUT_WAIT: &str = ".watchdog-cut-wait";
pub const GAP: i64 = 3600;
pub use prw_dev_reader::watchdog::daily::{
    FINDER, FINDER_DEMAND_GAP, FINDER_TRIED, OPTIMIZER, OPTIMIZER_DEMAND_GAP, OPTIMIZER_TRIED,
    SECURITY, SECURITY_TRIED, UX_AUDIT, UX_AUDIT_DEMAND_GAP, UX_AUDIT_TRIED,
};

pub struct Daily;

impl Daily {
    pub fn app_unreleased(w: &dyn Ship, sha: &str) -> bool {
        !w.shipped_since(sha).is_empty()
            && !ReleaseCut::next_version(&w.newest_tag(), &w.changelog_at(sha), "").is_empty()
    }

    pub fn cut_due(now: i64, tag_at: i64, feature: bool, fix_at: Option<i64>) -> bool {
        tag_at + GAP <= now && (feature || fix_at.is_some_and(|at| at + DAY <= now))
    }

    pub fn oldest_fix(log: &str) -> Option<i64> {
        for commit in log.split('\0').filter(|chunk| !chunk.is_empty()) {
            let mut lines = commit.lines();
            let Some(at) = lines
                .next()
                .and_then(|line| line.trim().parse::<i64>().ok())
            else {
                continue;
            };
            if lines
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .any(ReleaseCut::ships)
            {
                return Some(at);
            }
        }
        None
    }

    fn tried(state: &dyn WatchState, name: &str) -> i64 {
        state.read(name).trim().parse().unwrap_or(0)
    }

    fn say_wait_once(state: &dyn WatchState, line: &str) {
        if state.read(CUT_WAIT).trim() != line {
            state.write(CUT_WAIT, &format!("{line}\n"));
            state.say(line);
        }
    }

    fn clear_wait(state: &dyn WatchState) {
        if !state.read(CUT_WAIT).is_empty() {
            state.write(CUT_WAIT, "");
        }
    }

    pub fn cut_left(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        releases: &dyn Releases,
    ) {
        let now = clock.seconds();
        if sessions.has(CUT) {
            return;
        }
        if !releases.unreleased() {
            Self::clear_wait(state);
            return;
        }
        let Some(holds) = read_holds(state) else {
            return;
        };
        if let Some(pause) = holds.paused.get(pause_id("release")) {
            Self::say_wait_once(
                state,
                &format!("watchdog: release waits: {}", pause.since_and_why()),
            );
            return;
        }
        if Daily::tried(state, CUT_TRIED) + GAP > now || releases.tag_at() + GAP > now {
            return;
        }
        let feature = state.read(KIND).trim() == "minor";
        if !feature {
            let fix = releases.fix_at();
            if !Daily::cut_due(now, releases.tag_at(), false, fix) {
                if fix.is_some() {
                    Self::say_wait_once(
                        state,
                        "watchdog: release waits: a fix waits until it is 24 h old",
                    );
                }
                return;
            }
        }
        if let Some(why) = releases.cut_waits() {
            Self::say_wait_once(state, &format!("watchdog: {}", why.trim()));
            return;
        }
        Self::clear_wait(state);
        state.write(CUT_TRIED, &format!("{now}\n"));
        sessions.start(
            CUT,
            &format!(
                "LANE= {} release",
                Program::utility_line(Path::new(&state.tools()))
            ),
        );
        state.say("watchdog: unreleased commits on main: release cut");
    }

    fn start_refactor(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        session: &str,
        file: &str,
        command: &str,
    ) {
        let now = clock.seconds();
        state.write(file, &format!("{now}\n"));
        sessions.start(
            session,
            &format!(
                "LANE=refactor {} {command}",
                Program::utility_line(Path::new(&state.tools()))
            ),
        );
    }

    pub fn finder_due(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        releases: &dyn Releases,
    ) {
        if sessions.has(FINDER) || Daily::paused(state, "finder") || releases.held() {
            return;
        }
        let now = clock.seconds();
        let tried = Daily::tried(state, FINDER_TRIED);
        let daily = tried + DAY <= now;
        let demand = tried + FINDER_DEMAND_GAP <= now
            && releases.queued("refactor") <= 1
            && releases.job_room("finder");
        if !daily && !demand {
            return;
        }
        Daily::start_refactor(
            clock,
            state,
            sessions,
            FINDER,
            FINDER_TRIED,
            "refactor-find",
        );
    }

    pub fn optimizer_due(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        releases: &dyn Releases,
    ) {
        if sessions.has(OPTIMIZER) || Daily::paused(state, "optimizer") || releases.held() {
            return;
        }
        let now = clock.seconds();
        let tried = Daily::tried(state, OPTIMIZER_TRIED);
        let daily = tried + DAY <= now;
        let demand = tried + OPTIMIZER_DEMAND_GAP <= now
            && !releases.optimizer_pending()
            && releases.job_room("optimizer");
        if !daily && !demand {
            return;
        }
        state.write(OPTIMIZER_TRIED, &format!("{now}\n"));
        sessions.start(
            OPTIMIZER,
            &format!(
                "LANE=tools {} optimizer",
                Program::utility_line(Path::new(&state.tools()))
            ),
        );
    }

    pub fn security_due(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        releases: &dyn Releases,
    ) {
        if sessions.has(SECURITY)
            || Daily::paused(state, "security")
            || releases.held()
            || !releases.job_room("security")
        {
            return;
        }
        let now = clock.seconds();
        let saved = SecurityState::of(&state.read(SECURITY_FILE));
        let full_due = saved.last_full_at == 0 || saved.last_full_at + DAY <= now;
        let head = releases.main_head();
        let commit_due = !head.is_empty() && head != saved.last_commit_sha;
        if !full_due && !commit_due {
            return;
        }
        state.write(SECURITY_TRIED, &format!("{now}\n"));
        let extra = if full_due { " --full" } else { "" };
        sessions.start(
            SECURITY,
            &format!(
                "LANE=tools {} security-scan{extra}",
                Program::utility_line(Path::new(&state.tools()))
            ),
        );
    }

    pub fn ux_due(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        releases: &dyn Releases,
    ) {
        if sessions.has(UX_AUDIT) || Daily::paused(state, "ux") || releases.held() {
            return;
        }
        let now = clock.seconds();
        let tried = Daily::tried(state, UX_AUDIT_TRIED);
        let daily = tried + DAY <= now;
        let demand = tried + UX_AUDIT_DEMAND_GAP <= now
            && releases.queued("app") <= 1
            && releases.job_room("ux");
        if !daily && !demand {
            return;
        }
        state.write(UX_AUDIT_TRIED, &format!("{now}\n"));
        sessions.start(
            UX_AUDIT,
            &format!(
                "LANE=tools {} ux-audit",
                Program::utility_line(Path::new(&state.tools()))
            ),
        );
    }

    pub fn docs_due(
        clock: &dyn Clock,
        state: &dyn WatchState,
        sessions: &dyn Sessions,
        releases: &dyn Releases,
    ) {
        if sessions.has(DOCS_SWEEP) || releases.held() {
            return;
        }
        let state_dir = DevHome::of(Path::new(&state.tools())).join("state");
        let mark = |name: &str| state_dir.join(name).display().to_string();
        let (tag, now) = (releases.tag_at(), clock.seconds());
        let seconds_of = |ms: i64| ms / 1000;
        let release = releases
            .mtime(&mark(".docswept"))
            .map_or(tag > 0, |at| tag > seconds_of(at));
        let (kind, command) = if release && !Daily::paused(state, "docsweep") {
            ("release", "docsweep run")
        } else if !Daily::paused(state, "docsfull")
            && releases
                .mtime(&mark(".docswept-all"))
                .is_none_or(|at| seconds_of(at) + DAY <= now)
        {
            ("full", "docsweep run --full")
        } else {
            return;
        };
        sessions.start(
            DOCS_SWEEP,
            &format!("{} {command}", Program::run_line(Path::new(&state.tools()))),
        );
        state.say(&format!("watchdog: docs sweep: {kind} started"));
    }

    pub(super) fn paused(state: &dyn WatchState, job_key: &str) -> bool {
        read_holds(state).is_none_or(|holds| holds.paused.contains_key(pause_id(job_key)))
    }

    pub fn dig_look(state: &dyn WatchState, sessions: &dyn Sessions, releases: &dyn Releases) {
        if Daily::paused(state, "dig")
            || sessions.has(DIG)
            || releases.held()
            || releases.queued("dig") == 0
            || !releases.job_room("dig")
        {
            return;
        }
        sessions.start(
            DIG,
            &format!("{} dig", Program::run_line(Path::new(&state.tools()))),
        );
        state.say("watchdog: dig: a topic waits, started");
    }

    pub fn groom_look(state: &dyn WatchState, sessions: &dyn Sessions, releases: &dyn Releases) {
        if Daily::paused(state, "groom") {
            return;
        }
        let said = releases.groom_tick();
        let due = said.lines().find_map(|line| {
            line.strip_prefix("sweep due: ")
                .filter(|kind| matches!(*kind, "daily" | "weekly" | "refill"))
        });
        let Some(kind) = due.filter(|_| !sessions.has(SWEEP) && !releases.held()) else {
            return;
        };
        sessions.start(
            SWEEP,
            &format!(
                "{} groom sweep",
                Program::run_line(Path::new(&state.tools()))
            ),
        );
        state.say(&format!("watchdog: groom: a {kind} sweep is due, started"));
    }
}
