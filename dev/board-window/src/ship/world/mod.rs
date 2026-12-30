mod git;
mod locks;
mod queue;
mod release;
mod shipworld;

use super::cargo::Cargo;
use super::lane::Lane;
use super::queueby::QueueBy;
use super::release::ShipRelease;
use super::shipenv::ShipEnv;
use super::short;
use crate::cmds::devhome::DevHome;
use crate::cmds::lanemark::LaneMark;
use crate::cmds::{files, queuedir};
use crate::program::Program;
use crate::queue::pairs::Pairs;
use crate::queue::partfiles::PartFiles;
use crate::queue::ran::Ran;
use crate::queue::text::text_of;
use crate::queue::Queue;
use crate::reader::parts;
use crate::session::world::Real as SessionWorld;
use crate::session::Texts;
use crate::testsjob::bugs::Failed;
use crate::testsjob::bugworld::Bugs;
use crate::Error;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const LOCK: &str = ".ship.lock";
pub const LANDING: &str = ".landing.lock";
pub const KIND: &str = ".release-kind";
const CUT: &str = ".release.lock";
const SCAN_STOPPED_EXIT: i32 = 3;
const ASK_LIMIT: Duration = Duration::from_secs(10);
const LOOK: Duration = Duration::from_secs(30);
const ROOM_LOOK: u64 = 60;

pub const CLEAN_IGNORED: [&str; 8] = [
    "clean",
    "-fdxq",
    "-e",
    "target",
    "-e",
    "**/target",
    "-e",
    "target.gone",
];

pub struct Real {
    pub q: Queue,
    pub lane: Lane,
    pub work: PathBuf,
    pub home: PathBuf,
    pub cargo: PathBuf,
    pub coalesce: Option<u64>,
    pub draw: fn(&Real, &str, &str) -> bool,
    pub release_on_github: fn(&Real) -> bool,
    pub loud: bool,
    pub said: RefCell<Vec<String>>,
    pub answer: String,
    locked: RefCell<Option<(String, String)>>,
    landing: RefCell<Option<(String, String)>>,
}

pub(crate) struct RefusedPart<'a> {
    pub folder: &'a str,
    pub name: &'a str,
    pub title: &'a str,
    pub file: &'a Path,
    pub n: u32,
    pub why: &'a str,
    pub sha: &'a str,
}

impl Real {
    pub fn on(q: Queue, lane: Lane) -> Real {
        Real::on_with(q, lane, &ShipEnv::from_process())
    }

    pub fn on_with(q: Queue, lane: Lane, env: &ShipEnv) -> Real {
        let work = env.work.clone().unwrap_or_else(|| {
            q.branch
                .repo
                .parent()
                .unwrap_or(&q.branch.repo)
                .join("pr-watch-work")
        });
        let work = fs::canonicalize(&work).unwrap_or(work);
        Real {
            q,
            lane,
            work,
            home: env.home.clone(),
            cargo: Cargo::home(),
            coalesce: env.coalesce,
            draw: Real::draw_again,
            release_on_github: Real::github_builds_release,
            loud: true,
            said: RefCell::new(vec![]),
            answer: String::new(),
            locked: RefCell::new(None),
            landing: RefCell::new(None),
        }
    }

    fn shell(&self) -> Real {
        Real {
            q: self.q.clone(),
            lane: self.lane.clone(),
            work: self.work.clone(),
            home: self.home.clone(),
            cargo: self.cargo.clone(),
            coalesce: self.coalesce,
            draw: self.draw,
            release_on_github: self.release_on_github,
            loud: self.loud,
            said: RefCell::new(vec![]),
            answer: self.answer.clone(),
            locked: RefCell::new(None),
            landing: RefCell::new(None),
        }
    }

    pub fn mockup_part(&self, id: &str, brief: &str) -> Command {
        let end =
            crate::queue::pictures::Waits::end_file(&DevHome::of(&self.q.tools).join("state"), id);
        let repo = self.q.branch.repo.display().to_string();
        let end_path = end.display().to_string();
        let mut cmd = self.own_part(&["session", "mockup", &repo, &end_path, brief]);
        cmd.env_remove(crate::standing::ENV_FILE);
        cmd
    }

    pub fn draw_again(&self, id: &str, brief: &str) -> bool {
        let end_file =
            crate::queue::pictures::Waits::end_file(&DevHome::of(&self.q.tools).join("state"), id);
        if let Err(err) = fs::remove_file(&end_file) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("ship: could not remove {}: {err}", end_file.display());
            }
        }
        let mut part = self.mockup_part(id, brief);
        part.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }

    pub fn at(tools: &Path, folder: &str) -> Real {
        Real::at_with(tools, folder, &ShipEnv::from_process())
    }

    pub fn at_with(tools: &Path, folder: &str, env: &ShipEnv) -> Real {
        Real::on_with(
            Queue::at_for_lane(tools, &env.lane, env),
            Lane::of(&env.lane, &env.worker, &env.who, folder),
            env,
        )
    }

    pub(crate) fn say_seeds(&self) {
        let (tools, tag, loud) = (self.q.tools.clone(), self.lane.tag.clone(), self.loud);
        crate::warmseed::WarmSeed::say_through(move |line| {
            Self::line_out(&tools, &tag, line, loud);
        });
    }

    pub fn filled(&self, text: &str) -> String {
        Texts::fill(
            text,
            &self.q.tools,
            &SessionWorld::app_state_dir(&self.home),
            &self.work,
            &self.q.branch.repo,
        )
    }

    pub(crate) fn state(&self, name: &str) -> PathBuf {
        DevHome::of(&self.q.tools).join("state").join(name)
    }

    fn quick_checked_path(&self, sha: &str) -> PathBuf {
        let full = self.out(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{sha}^{{commit}}"),
        ]);
        let name = if full.is_empty() { sha } else { full.as_str() };
        self.state("quick-checked").join(name)
    }

    pub(crate) fn git(&self, args: &[&str]) -> Ran {
        self.q.branch.run(&self.q.branch.repo, args, "")
    }

    pub(super) fn out(&self, args: &[&str]) -> String {
        self.git(args).stdout.trim().to_string()
    }

    pub(super) fn quiet(&self, args: &[&str]) -> bool {
        self.q.branch.quiet(&self.q.branch.repo, args, self.loud)
    }

    pub(crate) fn words(&self, folder: &str, name: &str) -> Option<String> {
        let item = self
            .q
            .pairs
            .read(&Pairs::rel_of("queued", folder, name))
            .ok()?;
        Some(text_of(&item, &self.q.pairs.md(&item)))
    }

    pub fn own_part(&self, words: &[&str]) -> Command {
        let mut part = Program::part(&self.q.tools);
        part.args(words);
        if QueueBy::runner_named() {
            part.env_remove("QUEUE_BY");
        }
        part
    }

    fn release_log(&self, version: &str) -> PathBuf {
        DevHome::of(&self.q.tools)
            .join("sessions")
            .join(format!("release-{version}.log"))
    }

    fn freeze_file(&self, folder: &str) -> PathBuf {
        let state = DevHome::of(&self.q.tools).join("state");
        state.join(LaneMark::file_name(folder))
    }

    fn flight_file(&self, folder: &str) -> PathBuf {
        self.state(&format!("shipping-{folder}.json"))
    }

    pub fn format_line_out(now: &str, tag: &str, line: &str) -> String {
        let clean = files::redact_line(&format!("{tag}{line}"));
        format!("{now} {clean}")
    }

    pub(crate) fn line_out(tools: &Path, tag: &str, line: &str, loud: bool) {
        let clean = files::redact_line(&format!("{tag}{line}"));
        files::say(tools, &clean);
        if loud {
            println!("{} {clean}", Queue::now());
        }
    }

    fn queuedir(&self, words: &[&str]) -> Result<String, Error> {
        queuedir::run_on(
            &self.q,
            &words
                .iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>(),
        )
    }

    pub(super) fn fix(&self) -> PathBuf {
        self.work.join(&self.lane.fix)
    }

    fn flaky(&self, sha: &str, tests: &[String]) {
        Failed::queue_flakes(&mut Bugs(self), sha, tests);
    }

    pub(crate) fn left_queue(
        &self,
        folder: &str,
        title: &str,
        went: &Result<String, Error>,
    ) -> bool {
        let Err(why) = went else {
            return true;
        };
        self.say(&format!("  {why}"));
        !matches!(why, Error::Refused(_)) && self.q.listed(folder, title) == Some(false)
    }

    pub(crate) fn park_refused_part(&self, part: &RefusedPart) -> bool {
        let files = PartFiles::new(&self.q.tools, part.folder, part.title);
        let Some(kept) = files.set_aside(part.n, part.file) else {
            return false;
        };
        let note = format!(
            "part {}'s new words were refused: {}; the words are kept in {}; its commit {} is on main: put the words in, then unpark",
            part.n,
            part.why.split_whitespace().collect::<Vec<_>>().join(" "),
            kept.display(),
            short(part.sha)
        );
        if let Err(why) = self.queuedir(&["park", part.folder, part.name, &note]) {
            self.say(&format!("  {why}"));
            if matches!(why, Error::Refused(_)) {
                if let Err(err) = fs::rename(&kept, part.file) {
                    eprintln!("ship: could not restore {}: {err}", part.file.display());
                }
                return false;
            }
        }
        self.drop_parked_ref(part.title);
        self.say(&format!(
            "  parked \"{}\": {note} (dev/queue/parked; the queue goes on)",
            part.title
        ));
        true
    }

    fn all_parts_committed(&self, title: &str, sha: &str, total: u32) -> bool {
        let head = parts::head_of(title);
        let limit = (total + 10).to_string();
        self.out(&["log", "-n", &limit, "--format=%s", sha])
            .lines()
            .filter_map(parts::part_said)
            .any(|(said_head, part_n, _)| said_head == head && part_n >= total)
    }
}
