use super::batch::BatchItem;
use super::gatewait::GateWait;
use super::nap::Nap;
use super::pack::PlanPack;
use super::passworld::{LockGate, LoopEnd, PassWorld, Tries, BETWEEN};
use super::pick::Pick;
use super::plan::{Ask, Build, PlanBuild, Plans};
use super::prompts::On;
use super::toolstree::Unfinished;
use crate::cmds::devhome::DevHome;
use crate::queue::text::{free_name, slug_of};
use crate::reader::items::{same_title, Priority};
use crate::reader::parts::Parts;
use crate::session::{End, Session};
use crate::ship::short;
use crate::standing::{Stage, Stop, WaitWhy};

pub const AGAIN_WAIT: u64 = 1800;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Built {
    Built,
    Again,
    Stopping,
}

pub trait ToolsWorld: PassWorld {
    fn t(&self) -> String;
    fn wt(&self) -> String;
    fn flight(&mut self, args: &[&str]);
    fn session(&mut self, task: &str, label: &str, size: &str, item: &str, ask: &Ask) -> End;
    fn read(&mut self, path: &str) -> String;
    fn head(&mut self, dir: &str) -> String;
    fn part_path(&mut self, item: &str, n: u32) -> String;
    fn drop_part(&mut self, item: &str, n: u32);
    fn leave_build(&mut self, branch: &str, how: Unfinished);
    fn built_before(&mut self, item: &str, branch: &str) -> bool;
    fn unready(&mut self, branch: &str) -> Option<String>;
    fn name_part(&mut self, item: &str);
    fn ship_beside(&mut self, sha: &str, title: &str, lifted: bool) -> String;
    fn park_unpushed(&mut self, sha: &str, title: &str) -> bool;
    fn finish_land(&mut self, branch: &str, shipped: bool);
    fn park_item(&mut self, item: &str, branch: &str, why: &str);
    fn stopped_parked(&mut self, item: &str, branch: &str);
    fn settle_live(&mut self);
    fn off_subscription(&mut self) -> bool;
    fn off_subscription_for(&mut self, _size: &str) -> bool {
        self.off_subscription()
    }
    fn groom(&mut self, added: &[String]);
    fn turn(&mut self, item: &str);
    fn first_item(&mut self) -> Option<Pick>;
    fn queued_items(&mut self) -> Vec<Pick> {
        self.first_item().into_iter().collect()
    }
    fn hail_mary(&mut self) -> bool {
        false
    }
    fn first_lifted(&mut self) -> Option<Pick>;
    fn picture_ready(&mut self, pick: &Pick) -> bool {
        let _ = pick;
        true
    }
    fn unread_line(&mut self) -> String;
    fn new_items(&mut self) -> Vec<String>;
    fn branch_exists(&mut self, branch: &str) -> bool;
    fn fresh_tree(&mut self, branch: &str) -> bool;
    fn prompt(&mut self) -> String;
    fn plan_prompt(&mut self) -> String;
    fn review_prompt(&mut self) -> String;
    fn review_on(&mut self, size: &str) -> String;
    fn plan_file(&mut self, slug: &str) -> String;
    fn plan_path(&mut self, slug: &str) -> String;
    fn write(&mut self, path: &str, text: &str);
    fn touched(&mut self, from: &str, to: &str, paths: &[String]) -> Option<Vec<String>>;
    fn ready(&mut self) -> crate::session::waits::Ready;
    fn hold_while(&mut self);
    fn claim(&mut self, item: &str) -> bool;
    fn over(&mut self) -> Option<u32>;
    fn leave(&mut self);
    fn parked_build(&mut self, _item: &str) -> Option<String> {
        None
    }
    fn on_main(&mut self, _sha: &str) -> bool {
        false
    }
    fn drop_parked(&mut self, _item: &str) {}
    fn rebase_parked(&mut self, _branch: &str, _sha: &str) -> bool {
        false
    }
    fn subjects(&mut self, _from: &str, _to: &str) -> Vec<String> {
        vec![]
    }
    fn retry_alone(&mut self, _title: &str, _why: &str) -> bool {
        true
    }
}

pub struct Tree<'a> {
    pub wt: &'a str,
    pub branch: &'a str,
    pub head: &'a str,
}

impl Tree<'_> {
    pub fn free_branch(title: &str, taken: &mut dyn FnMut(&str) -> bool) -> String {
        free_name(&format!("tools/{}", slug_of(title)), taken)
    }

    pub fn build_prompt(&self, prompt: &str, item: &str, text: &str) -> String {
        let Tree { wt, branch, head } = self;
        format!("{}\n\nRUNNER NOTE: your folder is {wt}, on branch {branch}, made from main at {}. Your item: {item}{text}", prompt.trim_end(), short(head))
    }

    pub fn item_note(t: &str, name: &str, part: &str) -> String {
        if name.is_empty() {
            return String::new();
        }
        let home = DevHome::of(t);
        let home = home.display();
        let pair = if let Some(id) = name.strip_suffix(".json") {
            format!("; a pair: its words are in {home}/queue/items/{id}.md")
        } else {
            String::new()
        };
        let change = if part.is_empty() {
            ".".to_string()
        } else {
            format!(
                "; to change it (a part built, a new title) write its whole new text to {part}."
            )
        };
        format!(" Your item's text: {home}/queue/tools/{name} (read only{pair}){change}")
    }

    pub fn plan_prompt(
        &self,
        prompt: &str,
        file: &str,
        wrong: &str,
        item: &str,
        text: &str,
    ) -> String {
        let Tree { wt, branch, head } = self;
        let corrected = if wrong.is_empty() {
            String::new()
        } else {
            format!(" The build found your last plan wrong: {wrong}. Correct the plan.")
        };
        format!(
            "{}\n\nRUNNER NOTE: you plan for the tools runner: the tools live in the pr-watch-dev repo's dev/ folder; your folder is {wt}, on branch {branch}, made from main at {} (read in it; edit and commit nothing). Read BUILDING.md, DECISIONS.md, and dev/specs/ for your item; the item's own text is in its file in the queue folder (named below; read it, never change it). Never touch the live folder, its state/ or sessions/ (the plan file below is the one thing you write there). Write the plan to {file}.{corrected} Your item: {item}{text}",
            prompt.trim_end(),
            short(head)
        )
    }
}

struct OneItem<'a> {
    w: &'a mut dyn ToolsWorld,
    pick: &'a Pick,
    branch: String,
    batch: &'a [BatchItem],
    hail_mary: bool,
}

impl OneItem<'_> {
    fn free_branch(w: &mut dyn ToolsWorld, pick: &Pick) -> String {
        Tree::free_branch(&pick.title, &mut |branch| w.branch_exists(branch))
    }

    fn task(&mut self, part: &str, told: impl FnOnce(&Tree, &str) -> String) -> String {
        let wt = self.w.wt();
        let head = self.w.head(&wt);
        let note = Tree::item_note(&self.w.t(), &self.pick.name, part);
        told(
            &Tree {
                wt: &wt,
                branch: &self.branch,
                head: &head,
            },
            &note,
        )
    }
}

impl Plans for OneItem<'_> {
    fn say(&mut self, line: &str) {
        self.w.say(line);
    }

    fn read(&mut self, path: &str) -> String {
        self.w.read(path)
    }

    fn plan_file(&mut self) -> String {
        self.w.plan_path(&slug_of(&self.pick.title))
    }

    fn session(&mut self, task: &str, label: &str, size: &str, ask: &Ask) -> End {
        self.w.session(task, label, size, &self.pick.title, ask)
    }

    fn size(&self) -> String {
        BatchItem::batch_size(self.batch, &self.pick.size, self.hail_mary)
    }

    fn plan_task(&mut self, file: &str, wrong: &str) -> String {
        let (prompt, item) = (self.w.plan_prompt(), self.pick.title.clone());
        self.task("", |tree, note| {
            tree.plan_prompt(&prompt, file, wrong, &item, note)
        })
    }

    fn stage(&mut self, note: &str) {
        self.w.flight(&["build", "--note", note]);
    }

    fn pick(&self) -> Pick {
        self.pick.clone()
    }

    fn base(&mut self) -> String {
        let wt = self.w.wt();
        self.w.head(&wt)
    }

    fn touched(&mut self, from: &str, to: &str, paths: &[String]) -> Option<Vec<String>> {
        self.w.touched(from, to, paths)
    }

    fn write(&mut self, path: &str, text: &str) {
        self.w.write(path, text);
    }
}

impl Build for OneItem<'_> {
    fn build_task(&mut self, plan: &str) -> String {
        let (prompt, item) = (self.w.prompt(), self.pick.title.clone());
        let part = self.w.part_path(&item, Parts::hand(&self.pick.text));
        let task = self.task(&part, |tree, note| tree.build_prompt(&prompt, &item, note));
        let wt = self.w.wt();
        let batch_note = if self.hail_mary && self.batch.len() > 1 {
            let head = self.w.head(&wt);
            BatchItem::hail_mary_note(self.batch, &head)
        } else {
            String::new()
        };
        let task = task + &batch_note;
        if plan.is_empty() {
            task
        } else {
            let packed = PlanPack::pack(plan, &mut |rel| self.w.read(&format!("{wt}/{rel}")));
            task + &PlanBuild::note(plan, "PARKED ") + &packed
        }
    }

    fn planned(&self, size: &str, multi_part: bool) -> bool {
        if self.hail_mary {
            return false;
        }
        PlanBuild::planned(size, multi_part)
    }

    fn reviewed(&self, size: &str, multi_part: bool) -> bool {
        if self.hail_mary {
            return false;
        }
        Session::reviewed(size, multi_part)
    }

    fn fresh(&mut self, first: bool) -> bool {
        if first {
            return true;
        }
        self.w.leave_build(&self.branch, Unfinished::WrongPlan);
        let free = Self::free_branch(self.w, self.pick);
        if free != self.branch {
            self.branch = free;
            self.w.flight(&["build", "--branch", &self.branch]);
        }
        self.w.fresh_tree(&self.branch)
    }

    fn review_file(&mut self) -> String {
        self.w
            .plan_file(&format!("{}-review", slug_of(&self.pick.title)))
    }

    fn review_task(&mut self, file: &str, sha: &str) -> String {
        let (prompt, item) = (self.w.review_prompt(), self.pick.title.clone());
        self.task("", |tree, note| {
            let from = (tree.head, sha);
            On::review_prompt(
                &prompt,
                tree.wt,
                from,
                file,
                &format!("{item}{note}"),
                false,
            )
        })
    }

    fn review_on(&mut self, size: &str) -> String {
        self.w.review_on(size)
    }
}

pub struct ToolsLoop;

impl ToolsLoop {
    pub fn run(w: &mut dyn ToolsWorld) -> LoopEnd {
        w.standing_init();
        let mut built = Tries::default();
        let mut lock = LockGate::default();
        let mut heard = String::new();
        let code = w.code();
        w.say("started: the queue folder");
        Nap::start_wait(w);
        loop {
            w.settle_live();
            if w.came() {
                return LoopEnd::stopped(w, "stopped (STOP-tools file)");
            }
            if let Some(count) = w.over() {
                w.leave();
                w.standing_stop(Stop::Done);
                w.say(&format!(
                    "stopped: the lane's workers went down to {count}; this one ends"
                ));
                return LoopEnd::Stopped;
            }
            let lifted = w.first_lifted();
            let off = match lifted.as_ref().filter(|p| !p.size.is_empty()) {
                Some(p) => w.off_subscription_for(&p.size),
                None => w.off_subscription(),
            };
            if GateWait::shut(w, lifted.as_ref(), off) {
                GateWait::run(w);
                continue;
            }
            if !lock.take(w) {
                lock.wait(w);
                continue;
            }
            let added = w.new_items();
            w.groom(&added);
            let hail_mary = w.hail_mary();
            let work = if hail_mary && lifted.as_ref().is_none_or(|p| p.level < Priority::Urgent) {
                w.queued_items()
            } else if lifted.is_some() {
                vec![]
            } else {
                w.first_item().into_iter().collect()
            };
            let pick = if lifted.is_some() {
                lifted.clone()
            } else {
                work.first().cloned()
            };
            heard = Self::unread_said(w, &heard);
            let Some(pick) = pick else {
                let words = if heard.is_empty() {
                    "the tools' queue is empty: waiting for an item"
                } else {
                    "the tools' queue holds no item it can read: waiting for one"
                };
                if Nap::idle(w, words, &code, &mut |w| {
                    w.first_lifted().is_some() || w.first_item().is_some()
                }) {
                    return LoopEnd::Stopped;
                }
                continue;
            };
            w.set_idle(false);
            if lifted.is_none() && built.stuck(&pick.text) {
                w.standing_stop(Stop::NoProgress);
                w.say(&format!(
                    "no progress on \"{}\" twice: stopping",
                    pick.title
                ));
                return LoopEnd::Stopping;
            }
            if Nap::pause_here(w, &pick) {
                built.again();
                continue;
            }
            if w.ready() != (crate::session::waits::Ready::Go { waited: false }) {
                continue;
            }
            if w.first_lifted().map(|now| now.name) != lifted.as_ref().map(|p| p.name.clone()) {
                continue;
            }
            if !w.claim(&pick.title) {
                built.again();
                continue;
            }
            if !w.picture_ready(&pick) {
                w.claim("");
                built.again();
                continue;
            }
            let batch = if hail_mary && pick.level < Priority::Urgent {
                let pause_at = w.pause_mark();
                let mut candidates = vec![pick.clone()];
                for item in &work {
                    if !same_title(&item.title, &pick.title) && w.picture_ready(item) {
                        candidates.push(item.clone());
                    }
                }
                BatchItem::pick_hail_mary(&candidates, pause_at.trim())
            } else {
                vec![]
            };
            let done = Self::build_batch(w, &pick, &batch, lifted.is_some(), hail_mary);
            w.claim("");
            if done == Built::Stopping {
                return if w.came() {
                    LoopEnd::stopped(w, "stopped (STOP-tools file)")
                } else {
                    LoopEnd::Stopping
                };
            }
            if done == Built::Again {
                built.again();
            }
            Nap::of(w, BETWEEN);
            if Nap::new_code(w, &code) {
                return LoopEnd::Stopped;
            }
        }
    }

    fn batch_ship_title<'a>(
        w: &mut dyn ToolsWorld,
        item: &'a str,
        batch: &'a [BatchItem],
        from: &str,
    ) -> &'a str {
        if batch.len() <= 1 {
            return item;
        }
        let wt = w.wt();
        let head = w.head(&wt);
        let made = w.subjects(from, &head);
        for entry in batch {
            if !made.iter().any(|subject| same_title(subject, &entry.title)) {
                w.retry_alone(&entry.title, "its batch build made no commit for it");
            }
        }
        batch
            .iter()
            .find(|entry| made.iter().any(|subject| same_title(subject, &entry.title)))
            .map_or(item, |entry| entry.title.as_str())
    }

    fn land(
        w: &mut dyn ToolsWorld,
        item: &str,
        batch: &[BatchItem],
        from: &str,
        branch: &str,
        lifted: bool,
    ) -> Built {
        if w.built_before(item, branch) {
            return Built::Built;
        }
        if let Some(why) = w.unready(branch) {
            w.park_item(item, branch, &why);
            return Built::Built;
        }
        let ship_title = Self::batch_ship_title(w, item, batch, from);
        w.name_part(ship_title);
        let wt = w.wt();
        let sha = w.head(&wt);
        match w.ship_beside(&sha, ship_title, lifted).as_str() {
            "shipped" => {
                w.finish_land(branch, true);
                Built::Built
            }
            "parked" => {
                w.finish_land(branch, false);
                Built::Built
            }
            "held" => {
                w.finish_land(branch, false);
                Built::Again
            }
            "unpushed" => {
                if w.park_unpushed(&sha, ship_title) {
                    w.finish_land(branch, false);
                    Built::Built
                } else {
                    w.standing_stop(Stop::Error);
                    w.say(&format!(
                        "stopping: could not park unpushed \"{ship_title}\"; keeping branch {branch}"
                    ));
                    Built::Stopping
                }
            }
            _ => {
                if !w.came() {
                    w.standing_stop(Stop::Error);
                    w.say("stopping: the ship ended without an answer");
                }
                Built::Stopping
            }
        }
    }

    fn resume_parked(
        w: &mut dyn ToolsWorld,
        item: &str,
        branch: &str,
        lifted: bool,
    ) -> Option<Built> {
        let parked = w.parked_build(item)?;
        if w.on_main(&parked) {
            w.drop_parked(item);
            return None;
        }
        if !w.rebase_parked(branch, &parked) {
            w.say(&format!(
                "  parked build {} for \"{item}\" does not rebase onto main, building again from its plan",
                short(&parked)
            ));
            return None;
        }
        w.flight(&[
            "build", "--item", item, "--branch", branch, "--by", "runner",
        ]);
        w.say(&format!(
            "start: {item} (from its parked build {})",
            short(&parked)
        ));
        w.turn(item);
        w.hold_while();
        Some(Self::land(w, item, &[], "", branch, lifted))
    }

    fn no_tree(w: &mut dyn ToolsWorld, branch: &str) -> Built {
        let line = format!(
            "stopping: no worktree at {} for {branch} (see queue.log)",
            w.wt()
        );
        w.standing_stop(Stop::Error);
        w.say(&line);
        Built::Stopping
    }

    pub fn build_item(w: &mut dyn ToolsWorld, pick: &Pick, lifted: bool) -> Built {
        let hail_mary = w.hail_mary();
        Self::build_batch(w, pick, &[], lifted, hail_mary)
    }

    fn build_batch(
        w: &mut dyn ToolsWorld,
        pick: &Pick,
        batch: &[BatchItem],
        lifted: bool,
        hail_mary: bool,
    ) -> Built {
        let item = pick.title.as_str();
        let branch = OneItem::free_branch(w, pick);
        w.drop_part(item, Parts::hand(&pick.text));
        if let Some(done) = Self::resume_parked(w, item, &branch, lifted) {
            return done;
        }
        if !w.fresh_tree(&branch) {
            return Self::no_tree(w, &branch);
        }
        let wt = w.wt();
        let from = w.head(&wt);
        w.flight(&[
            "build", "--item", item, "--branch", &branch, "--by", "runner",
        ]);
        let batch_titles: Vec<String> = batch.iter().map(|entry| entry.title.clone()).collect();
        w.standing_batch(hail_mary, &batch_titles);
        let note = if hail_mary && batch.len() > 1 {
            format!(" (hail mary batch of {} items)", batch.len())
        } else {
            String::new()
        };
        w.say(&format!("start: {item}{note}"));
        w.turn(item);
        let mut one = OneItem {
            w: &mut *w,
            pick,
            branch,
            batch,
            hail_mary,
        };
        let end = PlanBuild::run(&mut one);
        let branch = one.branch;
        let Some(end) = end else {
            return Self::no_tree(w, &branch);
        };
        if end.result.starts_with("READY") {
            w.hold_while();
            return Self::land(w, item, batch, &from, &branch, lifted);
        } else if !end.result.is_empty() {
            w.park_item(
                item,
                &branch,
                &format!("the build session says: {}", Self::said(&end.result)),
            );
        } else if end.stopped {
            w.stopped_parked(item, &branch);
            w.standing_stage(Stage::Idle, "");
            return Built::Again;
        } else if end.cut_off() {
            w.say(&if end.limited {
                format!(
                    "  the account's usage limit: the same item {}",
                    end.limit_wait.again
                )
            } else if end.cutoff.login {
                "  the login failed: the same item again once it works".to_string()
            } else {
                "  the network or the API is down: the same item again in 30 min".to_string()
            });
            w.leave_build(&branch, Unfinished::CutOff);
            w.flight(&["clear"]);
            let why = if end.limited {
                WaitWhy::Room
            } else if end.cutoff.login {
                WaitWhy::Login
            } else {
                WaitWhy::Network
            };
            w.standing_wait(Some(why), None);
            Nap::of(
                w,
                if end.limited {
                    end.limit_wait.seconds
                } else if end.cutoff.login {
                    0
                } else {
                    AGAIN_WAIT
                },
            );
            w.standing_wait(None, None);
            w.standing_stage(Stage::Idle, "");
            return Built::Again;
        } else {
            w.park_item(
                item,
                &branch,
                "the build session did not finish (no result line)",
            );
        }
        Built::Built
    }

    pub fn unread_said(w: &mut dyn ToolsWorld, heard: &str) -> String {
        let line = w.unread_line();
        if line == heard {
            return line;
        }
        if !line.is_empty() {
            w.say(&format!("the tools' queue has a file it cannot read as an item (its first line begins \"**<title>**\"): {line}"));
        }
        w.set_idle(false);
        line
    }

    fn said(result: &str) -> &str {
        result.split_once(' ').map_or(result, |(_, words)| words)
    }
}
