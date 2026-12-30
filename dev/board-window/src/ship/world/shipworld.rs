use super::super::cargo::{CargoEnd, Checks, SlotWait};
use super::super::devchecks::{DevChecks, DevEnd, DevParts};
use super::super::flight::Flight;
use super::super::freeze::Freeze;
use super::super::parsed::{Parsed, PARSE_SECONDS};
use super::super::process::{Process, WaitEnd};
use super::super::release::ShipRelease;
use super::super::sessionend::SessionEnd;
use super::super::steps::Steps;
use super::super::{short, Commit, ItemText, ShipWorld, MAIN};
use super::{Real, CLEAN_IGNORED, LOOK};
use crate::cmds::devhome::DevHome;
use crate::program::Program;
use crate::queue::text::slug_of;
use crate::reader::items::same_title;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::time::Duration;

impl DevParts for Real {
    fn dev_parts(&self, sha: &str, parts: &[&str]) -> DevEnd {
        if !self.fix_tree(sha) {
            return DevEnd::NoFolder;
        }
        DevChecks {
            ship: self,
            dev: &self.fix().join("dev"),
            sha,
            log: Path::new(&self.log_of("dev", sha)),
            program: &|| Program::part(&self.q.tools),
        }
        .run(parts, false)
    }
}

impl ShipWorld for Real {
    fn is_commit(&self, sha: &str) -> bool {
        (4..=40).contains(&sha.len())
            && sha.bytes().all(|b| b.is_ascii_hexdigit())
            && self
                .git(&["cat-file", "-e", &format!("{sha}^{{commit}}")])
                .ok()
    }

    fn changed(&self, sha: &str) -> Option<Vec<String>> {
        let diff = self.git(&["diff", "--name-only", &format!("{MAIN}...{sha}")]);
        diff.ok().then(|| {
            diff.stdout
                .lines()
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
    }

    fn file_at(&self, sha: &str, path: &str) -> Option<String> {
        let shown = self.git(&["show", &format!("{sha}:{path}")]);
        shown.ok().then_some(shown.stdout)
    }

    fn parse(&self, path: &str, text: &str) -> Parsed {
        Parsed::of_file(path, text, Duration::from_secs(PARSE_SECONDS))
    }

    fn write(&self, path: &str, text: &str) {
        if let Some(parent) = Path::new(path).parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("ship: could not create {}: {err}", parent.display());
            }
        }
        if let Err(err) = fs::write(path, text) {
            eprintln!("ship: could not write {path}: {err}");
        }
    }

    fn log_of(&self, kind: &str, sha: &str) -> String {
        DevHome::of(&self.q.tools)
            .join("sessions")
            .join(format!("{kind}-{}.log", short(sha)))
            .display()
            .to_string()
    }

    fn fix_tree(&self, sha: &str) -> bool {
        let fix = self.fix();
        match self
            .q
            .branch
            .keep_work(&fix, "fix", "Left in the fix folder")
        {
            Ok(Some(branch)) => self.say(&format!(
                "kept what the fix folder had uncommitted: branch {branch}"
            )),
            Ok(None) => {}
            Err(why) => self.say(&format!(
                "could not keep what the fix folder had uncommitted ({why}): wiped all the same"
            )),
        }
        self.tree_at(&fix, sha) && self.q.branch.run(&fix, &CLEAN_IGNORED, "").ok()
    }

    fn cargo(&self, sha: &str, log: &str, checks: &Checks, steps: Steps) -> Vec<String> {
        match self.run_cargo(sha, log, checks, steps, SlotWait::Block, &|| false) {
            CargoEnd::Ran(bad) => bad,
            CargoEnd::Skipped | CargoEnd::Cancelled => vec![],
        }
    }

    fn base_commits(&self, sha: &str) -> Vec<Commit> {
        let log = self.out(&[
            "log",
            "--reverse",
            "--format=%H %s",
            &format!("{MAIN}..{sha}"),
        ]);
        let commit = |line: &str| {
            line.split_once(' ').map(|(sha, subject)| Commit {
                sha: sha.to_string(),
                subject: subject.to_string(),
            })
        };
        log.lines().filter_map(commit).collect()
    }

    fn names_item(&self, subject: &str) -> bool {
        self.q
            .items_in("queued", &self.lane.folder)
            .iter()
            .any(|item| same_title(&item.title, subject))
    }

    fn item_text(&self, title: &str) -> ItemText {
        let names = self.q.exact(&self.lane.folder, title);
        match names.as_slice() {
            [name] => match self.words(&self.lane.folder, name) {
                Some(text) => ItemText::Text(text),
                None => ItemText::Unreadable,
            },
            [] => {
                if self.q.listed(&self.lane.folder, title) == Some(false) {
                    ItemText::Gone
                } else {
                    ItemText::Unreadable
                }
            }
            _ => ItemText::Unreadable,
        }
    }

    fn item_done(&self, title: &str, sha: &str) -> bool {
        let shas = self.q.shipped_shas(&self.lane.folder, title);
        if shas.is_empty() {
            return false;
        }
        let cherry = self.out(&["cherry", MAIN, sha]);
        shas.iter().any(|done| sha.starts_with(done.as_str()))
            || (!cherry.is_empty() && !cherry.contains('+'))
    }

    fn parked_slug(&self, title: &str) -> Option<String> {
        self.q
            .find(&self.lane.folder, title, "parked", true)
            .map(|_| slug_of(title))
    }

    fn bugs_queued(&self) -> Option<usize> {
        if std::env::var("LIFTED").is_ok_and(|lifted| lifted == "1") {
            return Some(0);
        }
        Freeze::count(self, "bugs")
    }

    fn fix_session(
        &self,
        prompt: &str,
        retry: bool,
        sha: &str,
        title: &str,
        seen: Option<&str>,
    ) -> SessionEnd {
        let _wait = tracing::info_span!("wait", "for" = "fix", sha = short(sha), retry).entered();
        let dir = Process::temp_dir("pr-watch-fix");
        let (end, over) = (dir.join("end.json"), dir.join("over"));
        let mut part = self.own_part(&["session", "fix"]);
        part.arg(&self.q.branch.repo)
            .arg(&end)
            .arg(self.filled(prompt));
        part.args(retry.then_some("--retry"))
            .arg("--over")
            .arg(&over);
        if !title.is_empty() {
            part.args(["--item", title]);
        }
        if !self.answer.is_empty() {
            part.args(["--started", &self.answer]);
        }
        part.env("PRW_SESSION_LOOP", std::process::id().to_string());
        let look = || {
            if !over.exists() && Flight::item_ended(self, sha, title, seen).is_some() {
                if let Err(err) = fs::write(&over, "") {
                    eprintln!("ship: could not write {}: {err}", over.display());
                }
            }
        };
        look();
        let status = part.spawn().ok().and_then(|mut child| loop {
            match Process::ended_within(&mut child, LOOK) {
                WaitEnd::Ended(ended) => break ended,
                WaitEnd::Running => look(),
            }
        });
        let json = fs::read_to_string(&end)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if let Err(err) = fs::remove_dir_all(&dir) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("ship: could not remove {}: {err}", dir.display());
            }
        }
        match json.filter(|_| status.is_some_and(|status| status.success())) {
            Some(json) => SessionEnd::of(&json),
            None => Process::give_up(&format!(
                "the fix session's part failed in prw-dev ({})",
                status
                    .and_then(|s| s.code())
                    .map_or("no exit status".to_string(), |code| code.to_string())
            )),
        }
    }
}
