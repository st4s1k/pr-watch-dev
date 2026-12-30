use super::super::cicheck::CiCheck;
use super::super::ciworld::RealCi;
use super::super::clash::Clash;
use super::super::clock::Clock;
use super::super::cloudcheck::CloudCheck;
use super::super::flight::Flight;
use super::super::freeze::Freeze;
use super::super::git::{CloudChecks, CutEnd, Git, HandRefusal};
use super::super::queueby::QueueBy;
use super::super::rebase::{Rebase, RebaseWorld as _};
use super::super::release::{ReleaseCut, ShipRelease};
use super::super::underway::{CiStart, NotStarted};
use super::super::undoes::UndoesMain;
use super::super::{short, Replayed, ShipWorld, MAIN};
use super::{Real, LOCK};
use crate::cmds::files;
use crate::program::Program;
use crate::queue::pairs::Pairs;
use crate::queue::text::slug_of;
use crate::reader::itemcosts;
use crate::reader::releases::newest_release;
use crate::reader::Kept;
use crate::session::cmd::SessionCmd;
use crate::session::flags::Flags;
use crate::session::{End, Opts};
use jiff::{Timestamp, Zoned};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

impl Real {
    pub(crate) fn add_detached_tree(&self, dir: &Path, rev: &str) -> bool {
        let folder = dir.display().to_string();
        self.git(&["worktree", "unlock", &folder]);
        self.git(&["worktree", "prune"]);
        self.git(&["worktree", "add", "-q", "--detach", &folder, rev])
            .ok()
    }

    fn prepare_tree(&self, dir: PathBuf) -> PathBuf {
        if !dir.is_dir() {
            self.add_detached_tree(&dir, MAIN);
        }
        self.q.branch.run(&dir, &["rebase", "--abort"], "");
        self.q.branch.run(&dir, &["reset", "-q", "--hard"], "");
        dir
    }

    fn ship_tree(&self) -> PathBuf {
        self.prepare_tree(self.work.join("ship"))
    }

    fn replay_tree(&self) -> PathBuf {
        if self.locked.borrow().is_some() {
            self.ship_tree()
        } else {
            self.prepare_tree(self.fix())
        }
    }

    pub fn replay_with(
        &mut self,
        dir: &Path,
        sha: &str,
        onto: &str,
        from: &str,
        session: &mut dyn FnMut(&str, &str) -> End,
    ) -> String {
        Rebase::replay(&mut Clash { w: self, session }, dir, sha, onto, from)
    }

    pub fn clash_flags(&self, held: bool) -> Flags {
        Flags {
            held: held.then(|| self.state(LOCK).display().to_string()),
            ..Flags::default()
        }
    }

    pub fn clash_opts(folder: &str, held: bool) -> Opts<'static> {
        Opts {
            ends: if held {
                String::new()
            } else {
                folder.to_string()
            },
            ..Opts::default()
        }
    }

    pub fn replay_or_wait(
        &mut self,
        dir: &Path,
        sha: &str,
        onto: &str,
        from: &str,
        session: &mut dyn FnMut(&str, &str) -> End,
    ) -> Replayed {
        let mut waits = false;
        let mut run = |task: &str, label: &str| {
            let end = session(task, label);
            waits |= end.cannot_start();
            end
        };
        match self.replay_with(dir, sha, onto, from, &mut run) {
            _ if waits => Replayed::WaitsForSource,
            moved if moved.is_empty() => Replayed::Failed,
            moved => Replayed::On(moved),
        }
    }

    fn replay_by_hand(&mut self, dir: &Path, sha: &str, onto: &str, from: &str) -> Replayed {
        let session = &mut |_: &str, _: &str| End::default();
        let mut clash = Clash { w: self, session };
        if clash.rebase(dir, sha, onto, from) {
            return Replayed::On(clash.head(dir));
        }
        let files = clash.conflicts(dir).join(" ");
        clash.abort(dir);
        if files.is_empty() {
            return Replayed::Failed;
        }
        self.say(&format!("  {} clashes with main in {files}", short(sha)));
        Replayed::Clashes
    }

    pub(crate) fn replay_in(
        &mut self,
        dir: &Path,
        sha: &str,
        onto: &str,
        from: &str,
        held: bool,
    ) -> Replayed {
        if self.lane.is_hand() {
            return self.replay_by_hand(dir, sha, onto, from);
        }
        let (tools, repo, flags) = (
            self.q.tools.clone(),
            self.q.branch.repo.clone(),
            self.clash_flags(held),
        );
        let folder = self.lane.folder.clone();
        let title = Flight::record_of(self, self, &folder, sha)
            .and_then(|record| record.titles.into_iter().next())
            .unwrap_or_default();
        self.replay_or_wait(dir, sha, onto, from, &mut |task: &str, label: &str| {
            let end = QueueBy::as_no_runner(|| {
                SessionCmd::start_as(
                    &tools,
                    &repo,
                    task,
                    label,
                    Self::clash_opts(&folder, held),
                    flags.clone(),
                )
            });
            if !title.is_empty() {
                itemcosts::rebased_now(&tools, &folder, &title, &end.answer);
            }
            end
        })
    }

    pub(super) fn tree_at(&self, dir: &Path, sha: &str) -> bool {
        if dir.is_dir() {
            let prev = crate::watchdog::branches::current_local_branch(dir);
            let ok = self
                .q
                .branch
                .run(dir, &["checkout", "-q", "-f", "--detach", sha], "")
                .ok()
                && self
                    .q
                    .branch
                    .run(dir, &["reset", "-q", "--hard", sha], "")
                    .ok();
            if ok {
                if let Some(branch) = prev {
                    crate::watchdog::branches::delete_local_if_unused(
                        &self.q.branch.repo,
                        &self.state(""),
                        &branch,
                    );
                }
            }
            return ok;
        }
        self.add_detached_tree(dir, sha)
    }

    pub fn words_changed_at(&self, title: &str) -> Option<u64> {
        let name = self.q.exact(&self.lane.folder, title).into_iter().next()?;
        let item = self
            .q
            .pairs
            .read(&Pairs::rel_of("queued", &self.lane.folder, &name))
            .ok()?;
        let at = fs::metadata(self.q.pairs.root.join(item.text_path()))
            .ok()?
            .modified()
            .ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())
    }

    pub fn parked_build(&self, title: &str) -> Option<String> {
        let slug = slug_of(title);
        let ran = self.git(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/parked/{slug}^{{commit}}"),
        ]);
        let sha = ran.stdout.trim().to_string();
        if !ran.ok() || sha.is_empty() {
            return None;
        }
        let built: u64 = self
            .out(&["log", "-1", "--format=%ct", &sha])
            .parse()
            .ok()?;
        self.words_changed_at(title)
            .is_none_or(|changed| changed <= built)
            .then_some(sha)
    }

    pub fn keep_parked_ref(&self, title: &str, rev: &str) {
        let slug = slug_of(title);
        self.git(&["update-ref", &format!("refs/parked/{slug}"), rev]);
    }

    pub fn drop_parked_ref(&self, title: &str) {
        let parked = format!("refs/parked/{}", slug_of(title));
        let kept = self.out(&["rev-parse", "--verify", "--quiet", &parked]);
        if !kept.is_empty() {
            self.git(&["update-ref", "-d", &format!("refs/parked-from/{kept}")]);
        }
        self.git(&["update-ref", "-d", &parked]);
    }
}

impl Clock for Real {
    fn sleep(&self, seconds: u64) {
        std::thread::sleep(Duration::from_secs(seconds));
    }

    fn seconds(&self) -> i64 {
        Timestamp::now().as_second()
    }

    fn tag_at(&self) -> Option<i64> {
        let tag = self.newest_tag();
        if tag.is_empty() {
            return None;
        }
        self.git(&["log", "-1", "--format=%ct", &tag])
            .stdout
            .trim()
            .parse()
            .ok()
    }

    fn gate_wait(&self) -> Option<i64> {
        let held: Option<serde_json::Value> = fs::read_to_string(self.state("gate-held.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        Freeze::gate_wait_in(held.as_ref(), &Zoned::now())
    }
}

impl CloudChecks for Real {
    fn cloud_checked(&self, sha: &str) -> bool {
        let full = self.out(&["rev-parse", sha]);
        let tree = self.out(&["rev-parse", &format!("{sha}^{{tree}}")]);
        if full.is_empty() || tree.is_empty() {
            return false;
        }
        let checked_ref = CiCheck::checked_ref_of(&full);
        let raw = self
            .git(&[
                "for-each-ref",
                "--format=%(parent)%00%(contents)%1e",
                "refs/remotes/origin/cloud/",
                &checked_ref,
            ])
            .stdout;
        let tips = CloudCheck::tips_from_refs(&raw);
        CloudCheck::trusts(&tips, &full, &tree)
    }

    fn ci_start(&self, sha: &str, stop: &dyn Fn() -> bool) -> CiStart<'_> {
        if let Some(started) = super::super::gcpci::GcpCi::start_on_real(self, sha, stop) {
            return started;
        }
        if !RealCi::has_github_origin(self) {
            return Err(NotStarted::Unavailable("no github origin".to_string()));
        }
        CiCheck::start(Box::new(RealCi::from(self, sha)), sha, stop)
    }

    fn has_github_origin(&self) -> bool {
        RealCi::has_github_origin(self)
    }

    fn quick_checked(&self, sha: &str) -> bool {
        self.quick_checked_path(sha).is_file()
    }

    fn note_quick_checked(&self, sha: &str) {
        let path = self.quick_checked_path(sha);
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("ship: could not create {}: {err}", parent.display());
            }
        }
        if let Err(err) = files::put_unique(&path, "") {
            eprintln!("ship: could not write {}: {err}", path.display());
        }
    }
}

impl Git for Real {
    fn undoes_main(&self, sha: &str) -> UndoesMain {
        UndoesMain::check_repo(&|args| self.out(args), MAIN, sha)
    }

    fn file_at(&self, sha: &str, path: &str) -> Option<String> {
        ShipWorld::file_at(self, sha, path)
    }

    fn fetch(&self) {
        self.quiet(&["fetch", "-q", "origin"]);
    }

    fn main_head(&self) -> String {
        self.out(&["rev-parse", MAIN])
    }

    fn subject(&self, sha: &str) -> String {
        self.out(&["log", "-1", "--format=%s", sha])
    }

    fn newest_tag(&self) -> String {
        newest_release(&mut Kept::default(), &self.q.branch.repo)
    }

    fn tag_out(&self, version: &str) -> bool {
        self.git(&[
            "ls-remote",
            "--exit-code",
            "--tags",
            "origin",
            &format!("refs/tags/{version}"),
        ])
        .ok()
    }

    fn changelog_at(&self, sha: &str) -> String {
        self.git(&["show", &format!("{sha}:CHANGELOG.md")]).stdout
    }

    fn shipped_since(&self, sha: &str) -> Vec<String> {
        let tag = self.newest_tag();
        let files = if tag.is_empty() {
            self.out(&["ls-tree", "-r", "--name-only", sha])
        } else {
            self.out(&["diff", "--name-only", &tag, sha])
        };
        files
            .lines()
            .filter(|path| ReleaseCut::ships(path))
            .map(String::from)
            .collect()
    }

    fn is_ancestor(&self, a: &str, b: &str) -> bool {
        self.git(&["merge-base", "--is-ancestor", a, b]).ok()
    }

    fn replay(&self, sha: &str) -> Replayed {
        let held = self.locked.borrow().is_some() || self.landing.borrow().is_some();
        let tree = self.replay_tree();
        {
            let mut tmp = self.shell();
            let out = tmp.replay_in(&tree, sha, MAIN, "", held);
            self.said.borrow_mut().extend(tmp.said.into_inner());
            out
        }
    }

    fn changed_in(&self, range: &str) -> Option<Vec<String>> {
        let diff = self.git(&["diff", "--name-only", range]);
        if !diff.ok() {
            self.say(&format!(
                "  git could not list the files of {range}: read as every file changed"
            ));
            return None;
        }
        Some(
            diff.stdout
                .lines()
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect(),
        )
    }

    fn push(&self, sha: &str) -> bool {
        self.quiet(&["push", "-q", "origin", &format!("{sha}:main")])
    }

    fn cut(&self, version: &str, sha: &str, _behind: bool) -> CutEnd {
        let folder = self.work.join("release").display().to_string();
        let run = Program::run_line(&self.q.tools);
        let tests = format!(
            "test \"$(git rev-parse HEAD)\" = {sha} && {run} docs-pictures {folder} --version {version}"
        );
        self.run_release_script(version, sha, &[version, "--at-head"], Some(&tests))
    }
}

impl HandRefusal for Real {
    fn on_main(&self, sha: &str) -> bool {
        self.fetch();
        self.is_ancestor(sha, MAIN)
    }

    fn rebase_stopped(&self, sha: &str) -> Option<String> {
        let full = self.out(&["rev-parse", &format!("{sha}^{{commit}}")]);
        let listed = self.out(&["worktree", "list", "--porcelain"]);
        let mut tree = "";
        for line in listed.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                tree = path;
            } else if line.strip_prefix("HEAD ") == Some(full.as_str()) {
                let dir =
                    self.q
                        .branch
                        .run(Path::new(tree), &["rev-parse", "--absolute-git-dir"], "");
                let dir = Path::new(dir.stdout.trim());
                if dir.join("rebase-merge").exists() || dir.join("rebase-apply").exists() {
                    return Some(tree.to_string());
                }
            }
        }
        None
    }
}
