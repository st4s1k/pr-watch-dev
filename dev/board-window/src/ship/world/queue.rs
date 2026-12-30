use super::super::lane::Lane;
use super::super::queue::{ParkOutcome, QueuedFailures, ShipQueue, Topics};
use super::super::queueby::QueueBy;
use super::super::release::ShipRelease;
use super::super::{short, ShipJoins};
use super::{Real, RefusedPart};
use crate::cmds::devhome::DevHome;
use crate::cmds::lanemark::LaneMark;
use crate::cmds::{files, queuedir};
use crate::control::holds::{Holds, ALL};
use crate::control::id_of;
use crate::queue::joined::Joined;
use crate::queue::partfiles::PartFiles;
use crate::queue::priority::Priorities;
use crate::queue::text::{slug_of, text_of};
use crate::queue::BRANCH;
use crate::reader::items::{self, Priority};
use crate::reader::order::Order;
use crate::reader::parts::{self, Parts};
use crate::reader::queue::{known, text_in, At};
use crate::reader::Kept;
use crate::testsjob;
use crate::testsjob::bugs::{Failed, Found};
use crate::Error;
use jiff::Timestamp;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::Path;

impl ShipQueue for Real {
    fn queue_parked(&self, names: &[String], why: &str, build: &str) -> ParkOutcome {
        let folder = self.lane.folder.clone();
        let Some(name) = names
            .iter()
            .find_map(|n| self.q.find(&folder, n, "queued", false))
        else {
            return ParkOutcome::NotFound;
        };
        let title = self.q.title_in(&folder, &name, "queued");
        let slug = slug_of(&title);
        let note = if build == "-" {
            why.to_string()
        } else {
            format!("{why}; its build is refs/parked/{slug} ({build})")
        };
        let note = if folder == "tests" {
            format!("{note}; the maintainer decides")
        } else {
            note
        };
        match queuedir::run_on(
            &self.q,
            &["park".to_string(), folder.clone(), name.clone(), note],
        ) {
            Ok(_) => ParkOutcome::Parked { title, slug },
            Err(refused @ Error::Refused(_)) => ParkOutcome::Refused(refused.to_string()),
            Err(why) => {
                if self.q.find(&folder, &name, "parked", true).is_some() {
                    self.say(&format!("  {why}"));
                    ParkOutcome::Parked { title, slug }
                } else {
                    ParkOutcome::Refused(why.to_string())
                }
            }
        }
    }

    fn mark_parked(&self, slug: &str, sha: &str) {
        self.git(&["update-ref", &format!("refs/parked/{slug}"), sha]);
    }

    fn queued_as(&self, folder: &str, title: &str) -> bool {
        self.q.exact(folder, title).len() == 1
    }

    fn not_last_part(&self, folder: &str, title: &str, ahead: u32) -> bool {
        let names = self.q.exact(folder, title);
        let [name] = names.as_slice() else {
            return false;
        };
        let words = self.words(folder, name).unwrap_or_default();
        let part = PartFiles::new(&self.q.tools, folder, title).text(Parts::hand(&words) + ahead);
        if part.is_empty() {
            Parts::not_last_after(&words, ahead)
        } else {
            Parts::more(&part)
        }
    }

    fn queue_done(&self, folder: &str, title: &str, sha: &str) -> String {
        if Lane::hand_pid(folder).is_some() {
            return String::new();
        }
        let names = self.q.exact(folder, title);
        let [name] = names.as_slice() else {
            let why = if names.is_empty() {
                "no queued item has that title".to_string()
            } else {
                format!("{} queued items have that title", names.len())
            };
            self.say(&format!("  could not mark {title} done: {why}"));
            return String::new();
        };
        let words = self.words(folder, name).unwrap_or_default();
        let (files, n) = (
            PartFiles::new(&self.q.tools, folder, title),
            Parts::hand(&words),
        );
        let mut done_title = title.to_string();
        if let Some(part) = files.of(n) {
            let text = fs::read_to_string(&part).unwrap_or_default();
            if let Err(refused) = QueueBy::as_runner(|| {
                self.queuedir(&["replace", folder, name, &part.display().to_string()])
            }) {
                self.say(&format!("  {refused}"));
                if let Error::Refused(why) = &refused {
                    let parked = self.park_refused_part(&RefusedPart {
                        folder,
                        name,
                        title,
                        file: &part,
                        n,
                        why,
                        sha,
                    });
                    return if parked {
                        String::new()
                    } else {
                        "the queue folder refused the part's new words (see queue.log)".to_string()
                    };
                }
            }
            files.remove(n);
            if Parts::more(&text) {
                self.drop_parked_ref(title);
                return String::new();
            }
            let renamed = crate::queue::text::title_of_text(&text);
            if !renamed.is_empty() {
                done_title = renamed;
            }
        } else if Parts::not_last(&words)
            && !parts::parts_of(&words)
                .and_then(|p| p.total)
                .is_some_and(|total| self.all_parts_committed(title, sha, total))
        {
            self.drop_parked_ref(title);
            self.say(&format!(
                "  '{title}' has parts left and its build wrote no part text: it stays queued"
            ));
            return String::new();
        }
        let went = self.queuedir(&["done", folder, name, &short(sha)]);
        if self.left_queue(folder, &done_title, &went) {
            self.drop_parked_ref(title);
            String::new()
        } else {
            "the queue folder did not take it (see queue.log)".to_string()
        }
    }

    fn queued_now(&self, folder: &str) -> Option<Vec<String>> {
        let fetched = files::with_lock(&self.state("queue-folder.lock.d"), || {
            let remote = self.q.branch.queue_remote();
            self.q.branch.git(&["fetch", "-q", remote, BRANCH])
        });
        if !fetched.is_ok_and(|fetch| fetch.ok()) {
            return None;
        }
        let listed = self.q.branch.git(&[
            "ls-tree",
            "--name-only",
            &self.q.branch.pushed_ref(),
            &format!("{folder}/"),
        ]);
        if !listed.ok() {
            return None;
        }
        let pushed: Vec<String> = self
            .flight(folder)
            .filter(|f| f.pushed)
            .map_or(vec![], |f| {
                f.titles
                    .iter()
                    .flat_map(|t| self.q.exact(folder, t))
                    .collect()
            });
        let stems = listed
            .stdout
            .lines()
            .filter(|name| {
                Path::new(name)
                    .extension()
                    .is_some_and(|e| e == "item" || e == "json")
            })
            .filter_map(|name| {
                let file = name.rsplit('/').next()?;
                Some(file.rsplit_once('.')?.0.to_string())
            });
        Some(stems.filter(|id| !pushed.contains(id)).collect())
    }

    fn unmet_needs(&self, folder: &str) -> Vec<String> {
        let queue = &self.q.pairs.root;
        let mut kept = Kept::default();
        let found: Vec<_> = items::folder(&mut kept, queue, folder)
            .rows
            .into_iter()
            .map(|(item, ..)| item)
            .collect();
        if !found.iter().any(|item| !item.needs.is_empty()) {
            return vec![];
        }
        let known = known(&mut kept, queue);
        let done = |id: &str| known.get(id).is_some_and(|(_, at)| *at == At::Done);
        found
            .into_iter()
            .filter(|item| {
                !parts::unmet(&item.needs, done, |id| {
                    text_in(&mut kept, queue, &known, id)
                })
                .is_empty()
            })
            .map(|item| item.id)
            .collect()
    }

    fn held_by_hand(&self, folder: &str) -> Vec<String> {
        let state = DevHome::of(&self.q.tools).join("state");
        let mut kept = Kept::default();
        let found: Vec<_> = items::folder(&mut kept, &self.q.pairs.root, folder)
            .rows
            .into_iter()
            .map(|(item, ..)| item)
            .collect();
        let paused = Holds::shown(&state).paused;
        if paused.contains_key(ALL) || paused.contains_key(&id_of(folder)) {
            return found.into_iter().map(|item| item.id).collect();
        }
        let mark = LaneMark::pause_here(&state, folder);
        let mark = mark.trim();
        let turn = Order::saved_turn(&mut kept, &state, folder);
        let picks = Order {
            items: &found,
            turn,
            now: Timestamp::now(),
        }
        .picks();
        let at = picks
            .iter()
            .position(|&i| !mark.is_empty() && found[i].id == mark);
        at.map_or(vec![], |at| {
            picks[at..].iter().map(|&i| found[i].id.clone()).collect()
        })
    }

    fn freeze(&self, folder: &str) -> Option<Vec<String>> {
        let record: Value =
            serde_json::from_str(&fs::read_to_string(self.freeze_file(folder)).ok()?).ok()?;
        record.get("freeze")?.as_array().map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().map(String::from))
                .collect()
        })
    }

    fn keep_freeze(&self, folder: &str, ids: &[String]) {
        if let Err(err) = files::update_record(&self.freeze_file(folder), |record| {
            record.insert("freeze".into(), ids.into());
        }) {
            eprintln!("ship: could not save freeze for {folder}: {err}");
        }
    }

    fn mark_high(&self, folder: &str, ids: &[String]) {
        let q = &self.q;
        let priorities = Priorities::of(q);
        if let Err(err) = priorities.locked(|| {
            for id in ids {
                if let Ok(title) = priorities.put(Priority::High, folder, id, "release") {
                    priorities.say(Priority::High, folder, &title, "the release");
                }
            }
            q.branch.save("priority high: the release's fixes")
        }) {
            eprintln!("ship: could not mark high in {folder}: {err}");
        }
    }

    fn queue_failures(
        &self,
        sha: &str,
        log: &str,
        failed: &[String],
        found: Found,
    ) -> QueuedFailures {
        let tag = format!("main {}", short(sha));
        let queued = Failed::queue_bugs(
            &mut testsjob::world::Real::at(&self.q.tools),
            &tag,
            sha,
            log,
            failed,
            found,
        );
        let tests: Vec<String> = failed.iter().map(|line| Failed::of(line).test).collect();
        let ids = self
            .q
            .pairs
            .in_dir("tests")
            .into_iter()
            .filter(|item| {
                let text = text_of(item, &self.q.pairs.md(item));
                tests.iter().any(|test| Failed::matches_text(test, &text))
            })
            .map(|item| item.id)
            .collect();
        QueuedFailures {
            ids,
            skipped: queued.skipped,
        }
    }

    fn parked_text(&self, folder: &str, id: &str) -> Option<(String, String)> {
        let item = self
            .q
            .pairs
            .in_dir(&format!("parked/{folder}"))
            .into_iter()
            .find(|item| item.id == id)?;
        Some((item.title.clone(), text_of(&item, &self.q.pairs.md(&item))))
    }

    fn queued_text(&self, folder: &str, id: &str) -> Option<(String, String)> {
        let item = self
            .q
            .pairs
            .in_dir(folder)
            .into_iter()
            .find(|item| item.id == id)?;
        Some((item.title.clone(), text_of(&item, &self.q.pairs.md(&item))))
    }
}

impl Topics for Real {
    fn write_topic(&self, name: &str, text: &str) -> bool {
        let file = DevHome::of(&self.q.tools)
            .join("topics")
            .join(format!("{name}.md"));
        let topics = DevHome::of(&self.q.tools).join("topics");
        if let Err(err) = fs::create_dir_all(&topics) {
            eprintln!("ship: could not create {}: {err}", topics.display());
        }
        let made = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(file);
        made.and_then(|mut file| file.write_all(text.as_bytes()))
            .is_ok()
    }

    fn append_topic(&self, name: &str, text: &str) -> bool {
        let file = DevHome::of(&self.q.tools)
            .join("topics")
            .join(format!("{name}.md"));
        let opened = fs::OpenOptions::new().append(true).open(file);
        opened
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .is_ok()
    }
}

impl ShipJoins for Real {
    fn joined(&self, title: &str) -> Option<String> {
        Joined::of(&DevHome::of(&self.q.tools).join("state"), title)
    }

    fn add_joined(&self, title: &str, text: &str) {
        if let Err(err) = Joined::add(&DevHome::of(&self.q.tools).join("state"), title, text) {
            eprintln!("ship: could not add joined note for {title}: {err}");
        }
    }

    fn drop_joined(&self, title: &str) {
        Joined::drop(&DevHome::of(&self.q.tools).join("state"), title);
    }

    fn close_joins(&self, title: &str) -> Option<String> {
        Joined::close(&DevHome::of(&self.q.tools).join("state"), title)
    }

    fn open_joins(&self, title: &str) {
        Joined::open(&DevHome::of(&self.q.tools).join("state"), title);
    }
}
