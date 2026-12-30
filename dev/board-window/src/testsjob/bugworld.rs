use super::bugs::{BugWorld, Failed};
use super::item::Item;
use super::state::{JobFile, Step};
use super::JobWorld;
use crate::cmds::queueadd;
use crate::progress::jobwords::JobWords;
use crate::queue::text::text_of;
use crate::reader::log::PastLog;
use crate::reader::Kept;
use crate::ship::world::Real as Ship;
use crate::ship::{short, MAIN};
use jiff::Zoned;
use std::fs;
use std::io::Write;

const QUEUES: [&str; 4] = ["app", "bugs", "tests", "tools"];

pub struct Bugs<'a>(pub &'a Ship);

impl JobWorld for Bugs<'_> {
    fn now(&mut self) -> Zoned {
        Zoned::now()
    }

    fn say(&mut self, line: &str) {
        Ship::line_out(&self.0.q.tools, &self.0.lane.tag, line, self.0.loud);
    }

    fn add(&mut self, item: &Item, lane: &str) -> (bool, String) {
        queueadd::add_job(&self.0.q, &item.text, lane, false)
    }
}

impl BugWorld for Bugs<'_> {
    fn queue(&mut self) -> String {
        let q = &self.0.q;
        let queued = QUEUES
            .iter()
            .flat_map(|lane| q.pairs.in_dir(lane))
            .map(|item| text_of(&item, &q.pairs.md(&item)));
        queued.collect::<Vec<_>>().join("\n")
    }

    fn tests_job(&mut self, step: Step, tag: &str, test: &str) {
        JobFile {
            path: &self.0.state("tests-job.json"),
        }
        .write_step(step, tag, test, &Zoned::now());
    }

    fn flaky_log(&mut self) -> String {
        PastLog {
            path: &self.0.state("flaky.log"),
        }
        .lines(&mut Kept::default(), &Zoned::now().date().to_string())
        .join("\n")
    }

    fn flaky(&mut self, line: &str) {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.0.state("flaky.log"));
        if let Err(err) = log.and_then(|mut log| log.write_all(line.as_bytes())) {
            eprintln!("tests: could not append to flaky.log: {err}");
        }
    }

    fn fixed_after(&mut self, test: &str, run: &str) -> Option<String> {
        if run.is_empty() {
            return None;
        }
        let log = self
            .0
            .q
            .branch
            .git(&["log", "--format=%s", "--grep", "^done: "])
            .stdout;
        let fix = Failed::done_fix_in(&log, test)?;
        let ran = self.0.q.branch.run(
            &self.0.q.branch.repo,
            &["merge-base", "--is-ancestor", &fix, run],
            "",
        );
        (ran.status == 1).then(|| short(&fix))
    }

    fn on_main(&mut self, test: &str, sha: &str) -> bool {
        if sha.is_empty() {
            return true;
        }
        let repo = &self.0.q.branch.repo;
        let ancestor = self
            .0
            .q
            .branch
            .run(repo, &["merge-base", "--is-ancestor", sha, MAIN], "");
        if ancestor.status != 1 {
            return true;
        }
        let short_test = JobWords::short_test(test);
        if short_test.is_empty() {
            return true;
        }
        let found = self.0.q.branch.run(
            repo,
            &["grep", "-q", "-F", "-w", short_test, MAIN, "--", "*.rs"],
            "",
        );
        found.status != 1
    }
}
