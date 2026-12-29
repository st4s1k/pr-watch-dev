use crate::common::Tools;
use crate::shipkit::{kit as ship_kit, ship as ship_run, with_kit};
use jiff::civil::date;
use jiff::tz::TimeZone;
use jiff::Zoned;
use prw_dev::cmds::setsetting::SetSetting;
use prw_dev::control::worker::LaneWorker;
use prw_dev::loops::batch::BatchItem;
use prw_dev::loops::build::cloud::BuildCloud;
use prw_dev::loops::build::git::Git;
use prw_dev::loops::build::queue::{BuildQueue, QueueListed};
use prw_dev::loops::build::sessions::Sessions;
use prw_dev::loops::build::ship::{BuildShip, ParkedBuilds};
use prw_dev::loops::build::BuildLoop;
use prw_dev::loops::passworld::{LoopEnd, PassWorld};
use prw_dev::loops::pick::Pick;
use prw_dev::loops::plan::Ask;
use prw_dev::loops::tools::{ToolsLoop, ToolsWorld};
use prw_dev::loops::toolstree::Unfinished;
use prw_dev::reader::items::Priority;
use prw_dev::reader::settings::{self, LaneSet};
use prw_dev::reader::Kept;
use prw_dev::session::end::Cutoff;
use prw_dev::session::limitwait::LimitWait;
use prw_dev::session::waits::Ready;
use prw_dev::session::End;
use prw_dev::ship::each::Each;
use prw_dev::ship::lane::Lane as ShipLane;
use prw_dev::ship::shipped::Shipped;
use prw_dev::ship::taken::Taken;
use prw_dev::ship::{Commit, Replayed};
use serde_json::{json, Value};
use std::cell::RefCell;

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

fn make_pick(name: &str, title: &str, size: &str, body: &str) -> Pick {
    Pick {
        name: name.into(),
        title: title.into(),
        text: format!("**{title}** *({size} · bug)* {body}"),
        size: size.into(),
        level: Priority::Medium,
    }
}

fn ready_end(sha: &str, title: &str) -> End {
    End {
        result: format!("READY {sha} {title}"),
        answer: "/t/sessions/a.txt".into(),
        limited: false,
        offline: false,
        cutoff: Cutoff::default(),
        limit_wait: LimitWait {
            seconds: 1800,
            again: "again in 30 min".into(),
        },
        model: "opus".into(),
        stopped: false,
        ..End::default()
    }
}

#[test]
fn set_setting_persists_hail_mary_per_lane_and_caps_workers() {
    let t = Tools::new("hail-mary-set");
    let home = t.path().join("home");
    let state = t.path().join("state");
    let read = || {
        settings::read(
            &mut Kept::default(),
            &state,
            &t.path().join("sessions"),
            &home,
        )
    };

    assert!(!read().lanes["bugs"].hail_mary);
    assert!(!LaneSet::in_file(&state.join("sessions.json"), "bugs").hail_mary);

    SetSetting::run(t.path(), &args(&["bugs", "workers", "3"]), false).unwrap();
    SetSetting::run(t.path(), &args(&["bugs", "hailMary", "true"]), true).unwrap();
    assert!(read().lanes["bugs"].hail_mary);
    assert!(LaneSet::in_file(&state.join("sessions.json"), "bugs").hail_mary);
    assert_eq!(read().lanes["bugs"].workers, 3);

    let raw = std::fs::read_to_string(state.join("sessions.json")).unwrap();
    assert_eq!(LaneWorker::workers_of(&raw, "bugs"), 1);
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed["bugs"]["hailMary"], json!(true));

    SetSetting::run(t.path(), &args(&["bugs", "build.effort", "high"]), false).unwrap();
    assert!(read().lanes["bugs"].hail_mary);

    SetSetting::run(t.path(), &args(&["bugs", "hailMary", "false"]), true).unwrap();
    assert!(!read().lanes["bugs"].hail_mary);
    let raw_off = std::fs::read_to_string(state.join("sessions.json")).unwrap();
    assert_eq!(LaneWorker::workers_of(&raw_off, "bugs"), 3);
    let parsed_off: Value = serde_json::from_str(&raw_off).unwrap();
    assert!(parsed_off["bugs"].get("hailMary").is_none());

    SetSetting::run(t.path(), &args(&["runner", "hailMary"]), false).unwrap();
    assert!(read().lanes[""].hail_mary);
    SetSetting::run(t.path(), &args(&["runner", "hailMary"]), false).unwrap();
    assert!(!read().lanes[""].hail_mary);

    assert!(SetSetting::run(t.path(), &args(&["bugs", "hailMary", "maybe"]), false).is_err());

    let log = std::fs::read_to_string(state.join("queue.log")).unwrap_or_default();
    assert!(
        log.contains("setting: bugs hailMary: off → on, by you, on the board"),
        "{log}"
    );
    assert!(
        log.contains("setting: bugs hailMary: on → off, by you, on the board"),
        "{log}"
    );
}

#[test]
fn pick_hail_mary_batches_across_sizes_and_respects_boundaries() {
    let items = vec![
        make_pick("a.json", "Fix A.", "S", "First body."),
        make_pick("b.json", "Fix B.", "L", "Second body."),
        make_pick("c.json", "Fix C.", "XL", "Third body."),
        make_pick("d.json", "Fix D.", "M", "Fourth body."),
        make_pick("e.json", "Fix E.", "S", "Fifth body."),
        make_pick("f.json", "Fix F.", "S", "Sixth body."),
    ];
    let batch = BatchItem::pick_hail_mary(&items, "");
    let titles: Vec<&str> = batch.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, ["Fix A.", "Fix B.", "Fix C.", "Fix D.", "Fix E."]);
    assert_eq!(BatchItem::batch_size(&batch, "S", true), "XL");

    let paused = BatchItem::pick_hail_mary(&items, "c");
    let paused_titles: Vec<&str> = paused.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(paused_titles, ["Fix A.", "Fix B."]);

    let with_retry = vec![
        make_pick("a.json", "Fix A.", "S", "Body."),
        make_pick("b.json", "Fix B.", "M", "Retry alone: failed once."),
        make_pick("c.json", "Fix C.", "S", "Body."),
    ];
    let skipped_retry = BatchItem::pick_hail_mary(&with_retry, "");
    let skipped_retry_titles: Vec<&str> = skipped_retry.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(skipped_retry_titles, ["Fix A.", "Fix C."]);

    let first_retry = vec![
        make_pick("a.json", "Fix A.", "S", "Retry alone: failed once."),
        make_pick("b.json", "Fix B.", "S", "Body."),
    ];
    let solo_retry = BatchItem::pick_hail_mary(&first_retry, "");
    assert_eq!(solo_retry.len(), 1);
    assert_eq!(solo_retry[0].title, "Fix A.");

    let half_built = vec![
        make_pick("a.json", "Fix A.", "M", "Body."),
        make_pick(
            "b.json",
            "Fix B.",
            "L",
            "Built in 2 parts.\nPart 1 built 2026-12-27: done.",
        ),
        make_pick("c.json", "Fix C.", "S", "Body."),
    ];
    let skipped_half = BatchItem::pick_hail_mary(&half_built, "");
    let skipped_half_titles: Vec<&str> = skipped_half.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(skipped_half_titles, ["Fix A.", "Fix C."]);

    let first_half = vec![
        make_pick(
            "a.json",
            "Fix A.",
            "L",
            "Built in 2 parts.\nPart 1 built 2026-12-27: done.",
        ),
        make_pick("b.json", "Fix B.", "S", "Body."),
    ];
    assert_eq!(BatchItem::pick_hail_mary(&first_half, "").len(), 1);

    let mixed = vec![
        make_pick("a.json", "Fix A.", "S", "Body."),
        make_pick("b.json", "Fix B.", "M", "Retry alone: failed once."),
        make_pick("c.json", "Fix C.", "S", "Body."),
        make_pick(
            "d.json",
            "Fix D.",
            "L",
            "Built in 2 parts.\nPart 1 built 2026-12-27: done.",
        ),
        make_pick("e.json", "Fix E.", "S", "Body."),
        make_pick("f.json", "Fix F.", "S", "Body."),
        make_pick("g.json", "Fix G.", "S", "Body."),
        make_pick("h.json", "Fix H.", "S", "Body."),
    ];
    let filled = BatchItem::pick_hail_mary(&mixed, "");
    let filled_titles: Vec<&str> = filled.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(
        filled_titles,
        ["Fix A.", "Fix C.", "Fix E.", "Fix F.", "Fix G."]
    );

    let paused_after_skip = BatchItem::pick_hail_mary(&mixed, "e");
    let paused_after_skip_titles: Vec<&str> =
        paused_after_skip.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(paused_after_skip_titles, ["Fix A.", "Fix C."]);

    let note = BatchItem::hail_mary_note(&batch[..2], "abcdef1234567");
    assert!(note.contains("HAIL MARY BATCH (2 items)"), "{note}");
    assert!(note.contains("1. Fix A. 2. Fix B."), "{note}");
    assert!(note.contains("Second body."), "{note}");
}

#[derive(Default)]
struct HmBuild {
    lane: String,
    hail_mary: bool,
    runs_on: settings::RunsWhere,
    lifted: Option<Pick>,
    work: Vec<Pick>,
    pause_mark: String,
    unready_pictures: Vec<String>,
    sessions: Vec<End>,
    calls: Vec<(String, String, Ask)>,
    tasks: Vec<String>,
    subjects: Vec<String>,
    shipped: Vec<(String, String)>,
    finished_ships: usize,
    retried: Vec<String>,
    said: Vec<String>,
    stopping: bool,
    idling: bool,
}

struct HmPass<'a>(&'a RefCell<HmBuild>);
struct HmRoles<'a>(&'a RefCell<HmBuild>);

impl PassWorld for HmPass<'_> {
    fn say(&mut self, line: &str) {
        self.0.borrow_mut().said.push(line.into());
    }
    fn sleep(&mut self, _: u64) {
        self.0.borrow_mut().stopping = true;
    }
    fn came(&mut self) -> bool {
        self.0.borrow().stopping
    }
    fn restart_held(&mut self) -> bool {
        false
    }
    fn unstop(&mut self) {}
    fn gate(&mut self) -> bool {
        true
    }
    fn week_full(&mut self) -> bool {
        false
    }
    fn room(&mut self) -> String {
        String::new()
    }
    fn now(&mut self) -> Zoned {
        date(2026, 12, 27)
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
    }
    fn gate_file(&mut self) -> String {
        String::new()
    }
    fn lock(&mut self) -> String {
        String::new()
    }
    fn idle(&mut self) -> bool {
        self.0.borrow().idling
    }
    fn set_idle(&mut self, on: bool) {
        self.0.borrow_mut().idling = on;
    }
    fn pause_mark(&mut self) -> String {
        self.0.borrow().pause_mark.clone()
    }
    fn wait_now(&mut self) -> String {
        String::new()
    }
    fn waiting(&mut self, _: &str) {}
    fn code(&mut self) -> String {
        "a".into()
    }
    fn restart_me(&mut self) {}
}

impl Git for HmRoles<'_> {
    fn is_commit(&self, _: &str) -> bool {
        true
    }
    fn dev(&self) -> String {
        "/w/pr-watch-work/bugs".into()
    }
    fn on_main(&self, _: &str) -> bool {
        false
    }
    fn dev_tree(&self) {}
    fn fetch(&self) {}
    fn main_head(&self) -> String {
        "main000".into()
    }
    fn subjects(&self, _: &str, _: &str) -> Vec<String> {
        self.0.borrow().subjects.clone()
    }
    fn take_main(&self) -> Taken {
        Taken::Live
    }
    fn replay(&self, sha: &str, _: &str, _: &str) -> Replayed {
        Replayed::On(sha.into())
    }
    fn set_aside(&self, _: &str) {}
    fn keep(&self) {}
    fn touched(&self, _: &str, _: &str, _: &[String]) -> Option<Vec<String>> {
        Some(vec![])
    }
    fn read(&self, _: &str) -> String {
        String::new()
    }
    fn write(&self, _: &str, _: &str) {}
}

impl BuildCloud for HmRoles<'_> {
    fn runs_on(&self) -> settings::RunsWhere {
        self.0.borrow().runs_on
    }
    fn cloud_tries(&self, _: &str) -> usize {
        0
    }
    fn commit_here(&self, _: &str) -> bool {
        true
    }
    fn on_origin(&self, _: &str) -> bool {
        true
    }
    fn local_branches(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn push_branch(&self, _: &str) -> bool {
        true
    }
    fn cloud_prompt(&self) -> String {
        "CLOUD".into()
    }
}

impl QueueListed for HmRoles<'_> {
    fn listed(&self, _: &str) -> Option<bool> {
        Some(true)
    }
}

impl BuildQueue for HmRoles<'_> {
    fn lane(&self) -> String {
        self.0.borrow().lane.clone()
    }
    fn new_items(&self) -> Vec<String> {
        vec![]
    }
    fn groom(&self, _: &[String]) {}
    fn turn(&self, _: &str) {}
    fn work_at(&self, _: &str) -> Vec<Pick> {
        self.0.borrow().work.clone()
    }
    fn part_path(&self, _: &str, _: u32) -> String {
        String::new()
    }
    fn drop_part(&self, _: &str, _: u32) {}
    fn parts(&self, _: &str) -> usize {
        0
    }
    fn claim(&self, _: &str) -> bool {
        true
    }
    fn first_lifted(&self) -> Option<Pick> {
        self.0.borrow().lifted.clone()
    }
    fn picture_ready(&self, pick: &Pick) -> bool {
        !self
            .0
            .borrow()
            .unready_pictures
            .iter()
            .any(|t| t == &pick.title)
    }
    fn drop_item(&self, _: &str, _: &str) {}
    fn later_item(&self, _: &str, _: &str) {}
}

impl ParkedBuilds for HmRoles<'_> {}

impl BuildShip for HmRoles<'_> {
    fn test_rules(&self, _: &str) -> String {
        String::new()
    }
    fn ship(&self, sha: &str, title: &str, _: bool) {
        self.0.borrow_mut().shipped.push((sha.into(), title.into()));
    }
    fn resumable(&self) -> Option<(String, String)> {
        None
    }
    fn held_behind(&self) -> bool {
        false
    }
    fn follow(&self, sha: &str, _: &str, _: &str) -> String {
        sha.into()
    }
    fn shipped(&self) -> String {
        self.0.borrow_mut().finished_ships += 1;
        "shipped".into()
    }
    fn last_shipped(&self) -> String {
        "main000".into()
    }
    fn park(&self, _: &str, _: &str, _: &str) -> bool {
        true
    }
    fn retry_alone(&self, title: &str, _: &str) -> bool {
        self.0.borrow_mut().retried.push(title.into());
        true
    }
    fn sweep(&self, _: &str) {}
    fn recheck(&self, _: &str, _: &[String]) -> Option<Vec<String>> {
        None
    }
    fn bugs_queued(&self) -> Option<usize> {
        Some(0)
    }
    fn mark_bugs(&self, _: usize) {}
}

impl Sessions for HmRoles<'_> {
    fn off_subscription(&self) -> bool {
        false
    }
    fn prompt(&self) -> String {
        "BUILD PROMPT".into()
    }
    fn plan_prompt(&self) -> String {
        "PLAN PROMPT".into()
    }
    fn review_prompt(&self) -> String {
        "REVIEW PROMPT".into()
    }
    fn review_on(&self, _: &str) -> String {
        "opus high".into()
    }
    fn plan_file(&self, slug: &str) -> String {
        format!("/t/{slug}.md")
    }
    fn plan_path(&self, slug: &str) -> String {
        format!("/t/{slug}.md")
    }
    fn session(&self, task: &str, label: &str, size: &str, _: &str, ask: &Ask) -> End {
        let mut w = self.0.borrow_mut();
        w.calls.push((label.into(), size.into(), ask.clone()));
        w.tasks.push(task.into());
        if w.sessions.is_empty() {
            w.stopping = true;
            End::default()
        } else {
            w.sessions.remove(0)
        }
    }
    fn ready(&self) -> Ready {
        Ready::Go { waited: false }
    }
    fn hail_mary(&self) -> bool {
        self.0.borrow().hail_mary
    }
}

#[test]
fn build_loop_hail_mary_skips_plan_and_review_and_batches_in_warm_worktree() {
    let state = RefCell::new(HmBuild {
        lane: "bugs".into(),
        hail_mary: true,
        runs_on: settings::RunsWhere::Cloud,
        work: vec![
            make_pick("one.json", "Bug one.", "L", "Fix bug one."),
            make_pick("two.json", "Bug two.", "M", "Fix bug two."),
            make_pick("three.json", "Bug three.", "S", "Fix bug three."),
        ],
        sessions: vec![ready_end("abc1234", "Bug three.")],
        subjects: vec!["Bug one.".into(), "Bug two.".into(), "Bug three.".into()],
        ..HmBuild::default()
    });
    let mut pass = HmPass(&state);
    let roles = HmRoles(&state);
    let end = BuildLoop::new(&mut pass, &roles, &roles, &roles, &roles, &roles).run("");
    assert_eq!(end, LoopEnd::Stopped);

    let w = state.borrow();
    assert_eq!(w.calls.len(), 1);
    assert_eq!(w.calls[0].0, "build");
    assert_eq!(w.calls[0].1, "L");
    assert!(w.calls[0].2.cloud.is_none());
    assert!(w.tasks[0].contains("HAIL MARY BATCH (3 items)"));
    assert!(w.tasks[0].contains("Fix bug two."));
    assert!(w.tasks[0].contains("Fix bug three."));
    assert_eq!(w.shipped, vec![("abc1234".into(), "Bug one.".into())]);
    assert_eq!(w.finished_ships, 1);
    assert_eq!(w.retried, Vec::<String>::new());
    assert!(w
        .said
        .iter()
        .any(|line| line.contains("hail mary batch of 3 items")));
}

#[test]
fn build_loop_hail_mary_retries_unbuilt_items_alone() {
    let state = RefCell::new(HmBuild {
        lane: "bugs".into(),
        hail_mary: true,
        work: vec![
            make_pick("one.json", "Bug one.", "M", "Fix one."),
            make_pick("two.json", "Bug two.", "M", "Fix two."),
        ],
        sessions: vec![ready_end("def5678", "Bug two.")],
        subjects: vec!["Bug two.".into()],
        ..HmBuild::default()
    });
    let mut pass = HmPass(&state);
    let roles = HmRoles(&state);
    BuildLoop::new(&mut pass, &roles, &roles, &roles, &roles, &roles).run("");

    let w = state.borrow();
    assert_eq!(w.retried, vec!["Bug one.".to_string()]);
    assert_eq!(w.shipped, vec![("def5678".into(), "Bug two.".into())]);
    assert_eq!(w.finished_ships, 1);
}

#[derive(Default)]
struct HmTools {
    hail_mary: bool,
    lifted: Option<Pick>,
    items: Vec<Pick>,
    sessions: Vec<End>,
    calls: Vec<(String, String)>,
    tasks: Vec<String>,
    subjects: Vec<String>,
    retried: Vec<(String, String)>,
    landed: Vec<(String, String)>,
    said: Vec<String>,
    stopping: bool,
    idling: bool,
}

impl PassWorld for HmTools {
    fn say(&mut self, line: &str) {
        self.said.push(line.into());
    }
    fn sleep(&mut self, _: u64) {
        self.stopping = true;
    }
    fn came(&mut self) -> bool {
        self.stopping
    }
    fn restart_held(&mut self) -> bool {
        false
    }
    fn unstop(&mut self) {}
    fn gate(&mut self) -> bool {
        true
    }
    fn week_full(&mut self) -> bool {
        false
    }
    fn room(&mut self) -> String {
        String::new()
    }
    fn now(&mut self) -> Zoned {
        date(2026, 12, 27)
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
    }
    fn gate_file(&mut self) -> String {
        String::new()
    }
    fn lock(&mut self) -> String {
        String::new()
    }
    fn idle(&mut self) -> bool {
        self.idling
    }
    fn set_idle(&mut self, on: bool) {
        self.idling = on;
    }
    fn pause_mark(&mut self) -> String {
        String::new()
    }
    fn wait_now(&mut self) -> String {
        String::new()
    }
    fn waiting(&mut self, _: &str) {}
    fn code(&mut self) -> String {
        "a".into()
    }
    fn restart_me(&mut self) {}
}

impl ToolsWorld for HmTools {
    fn t(&self) -> String {
        "/c/pr-watch-dev/dev".into()
    }
    fn wt(&self) -> String {
        "/c/pr-watch-work/tools".into()
    }
    fn flight(&mut self, _: &[&str]) {}
    fn session(&mut self, task: &str, label: &str, size: &str, _: &str, _: &Ask) -> End {
        self.calls.push((label.into(), size.into()));
        self.tasks.push(task.into());
        if self.sessions.is_empty() {
            self.stopping = true;
            End::default()
        } else {
            self.sessions.remove(0)
        }
    }
    fn read(&mut self, _: &str) -> String {
        String::new()
    }
    fn head(&mut self, _: &str) -> String {
        "toolsha123".into()
    }
    fn part_path(&mut self, _: &str, _: u32) -> String {
        String::new()
    }
    fn drop_part(&mut self, _: &str, _: u32) {}
    fn leave_build(&mut self, _: &str, _: Unfinished) {}
    fn built_before(&mut self, _: &str, _: &str) -> bool {
        false
    }
    fn unready(&mut self, _: &str) -> Option<String> {
        None
    }
    fn name_part(&mut self, _: &str) {}
    fn ship_beside(&mut self, sha: &str, title: &str, _: bool) -> String {
        self.landed.push((sha.into(), title.into()));
        "shipped".into()
    }
    fn park_unpushed(&mut self, _: &str, _: &str) -> bool {
        true
    }
    fn finish_land(&mut self, _: &str, _: bool) {}
    fn park_item(&mut self, _: &str, _: &str, _: &str) {}
    fn stopped_parked(&mut self, _: &str, _: &str) {}
    fn settle_live(&mut self) {}
    fn off_subscription(&mut self) -> bool {
        false
    }
    fn groom(&mut self, _: &[String]) {}
    fn turn(&mut self, _: &str) {}
    fn first_item(&mut self) -> Option<Pick> {
        self.items.first().cloned()
    }
    fn queued_items(&mut self) -> Vec<Pick> {
        self.items.clone()
    }
    fn hail_mary(&mut self) -> bool {
        self.hail_mary
    }
    fn first_lifted(&mut self) -> Option<Pick> {
        self.lifted.clone()
    }
    fn unread_line(&mut self) -> String {
        String::new()
    }
    fn new_items(&mut self) -> Vec<String> {
        vec![]
    }
    fn branch_exists(&mut self, _: &str) -> bool {
        false
    }
    fn fresh_tree(&mut self, _: &str) -> bool {
        true
    }
    fn prompt(&mut self) -> String {
        "TOOLS BUILD".into()
    }
    fn plan_prompt(&mut self) -> String {
        "TOOLS PLAN".into()
    }
    fn review_prompt(&mut self) -> String {
        "TOOLS REVIEW".into()
    }
    fn review_on(&mut self, _: &str) -> String {
        "opus high".into()
    }
    fn plan_file(&mut self, slug: &str) -> String {
        format!("/t/{slug}.md")
    }
    fn plan_path(&mut self, slug: &str) -> String {
        format!("/t/{slug}.md")
    }
    fn write(&mut self, _: &str, _: &str) {}
    fn touched(&mut self, _: &str, _: &str, _: &[String]) -> Option<Vec<String>> {
        Some(vec![])
    }
    fn ready(&mut self) -> Ready {
        Ready::Go { waited: false }
    }
    fn hold_while(&mut self) {}
    fn claim(&mut self, _: &str) -> bool {
        true
    }
    fn over(&mut self) -> Option<u32> {
        None
    }
    fn leave(&mut self) {}
    fn subjects(&mut self, _: &str, _: &str) -> Vec<String> {
        self.subjects.clone()
    }
    fn retry_alone(&mut self, title: &str, why: &str) -> bool {
        self.retried.push((title.into(), why.into()));
        true
    }
}

#[test]
fn tools_loop_hail_mary_skips_plan_and_review_and_batches_items() {
    let mut w = HmTools {
        hail_mary: true,
        items: vec![
            make_pick("t1.json", "Tool one.", "L", "Build tool one."),
            make_pick("t2.json", "Tool two.", "M", "Build tool two."),
        ],
        sessions: vec![ready_end("toolsha123", "Tool two.")],
        subjects: vec!["Tool one.".into(), "Tool two.".into()],
        ..HmTools::default()
    };
    let end = ToolsLoop::run(&mut w);
    assert_eq!(end, LoopEnd::Stopped);
    assert_eq!(w.calls, vec![("build".into(), "L".into())]);
    assert!(w.tasks[0].contains("HAIL MARY BATCH (2 items)"));
    assert!(w.tasks[0].contains("Build tool two."));
    assert_eq!(w.landed, vec![("toolsha123".into(), "Tool one.".into())]);
    assert_eq!(w.retried, Vec::<(String, String)>::new());
}

#[test]
fn tools_loop_hail_mary_retries_unbuilt_items_and_ships_first_built() {
    let mut w = HmTools {
        hail_mary: true,
        items: vec![
            make_pick("t1.json", "Tool one.", "M", "Build tool one."),
            make_pick("t2.json", "Tool two.", "M", "Build tool two."),
            make_pick("t3.json", "Tool three.", "S", "Build tool three."),
        ],
        sessions: vec![ready_end("toolsha123", "Tool three.")],
        subjects: vec!["Tool two.".into(), "Tool three.".into()],
        ..HmTools::default()
    };
    let end = ToolsLoop::run(&mut w);
    assert_eq!(end, LoopEnd::Stopped);
    assert_eq!(
        w.retried,
        vec![(
            "Tool one.".into(),
            "its batch build made no commit for it".into()
        )]
    );
    assert_eq!(w.landed, vec![("toolsha123".into(), "Tool two.".into())]);
}

#[test]
fn shipping_a_tools_hail_mary_batch_marks_every_shipped_item_done() {
    let mut w = ship_kit();
    w.commits = vec![
        Commit {
            sha: "aaa1111".into(),
            subject: "Tool two.".into(),
        },
        Commit {
            sha: "bbb2222".into(),
            subject: "Tool three.".into(),
        },
    ];
    w.names = |s| matches!(s, "Tool two." | "Tool three.");
    w.subject = "Tool three.".into();
    w.ancestors = vec![true, true, true, true];
    w.changed = vec!["dev/board-window/src/loops/tools.rs".into()];
    w.pushes = vec![true];

    let lane = ShipLane::of("tools", "", "", "");
    assert_eq!(
        ship_run(&mut w, &lane, "bbb2222", "Tool two."),
        Shipped::Shipped
    );
    assert!(
        w.steps.iter().any(|s| s == "done tools Tool two. bbb2222"),
        "{:?}",
        w.steps
    );
    assert!(
        w.steps
            .iter()
            .any(|s| s == "done tools Tool three. bbb2222"),
        "{:?}",
        w.steps
    );
}

#[test]
fn shipping_a_hail_mary_batch_marks_every_shipped_item_done_on_any_lane() {
    let mut w = ship_kit();
    w.commits = vec![
        Commit {
            sha: "aaa1111".into(),
            subject: "Bug one.".into(),
        },
        Commit {
            sha: "bbb2222".into(),
            subject: "Bug two.".into(),
        },
    ];
    w.names = |s| matches!(s, "Bug one." | "Bug two.");
    w.subject = "Bug two.".into();
    w.ancestors = vec![true, true, true, true];
    w.changed = vec!["crates/core/src/lib.rs".into()];
    w.pushes = vec![true];

    let each = with_kit(&mut w, |roles| Each::of(roles, "bugs", "bbb2222"));
    assert_eq!(
        each.shipped,
        Some(vec!["Bug one.".to_string(), "Bug two.".to_string()])
    );

    let lane = ShipLane::of("bugs", "", "", "");
    assert_eq!(
        ship_run(&mut w, &lane, "bbb2222", "Bug one."),
        Shipped::Shipped
    );
    assert!(
        w.steps.iter().any(|s| s == "done bugs Bug one. bbb2222"),
        "{:?}",
        w.steps
    );
    assert!(
        w.steps.iter().any(|s| s == "done bugs Bug two. bbb2222"),
        "{:?}",
        w.steps
    );
}

#[test]
fn build_loop_hail_mary_batches_lifted_high_and_keeps_urgent_solo() {
    let high = Pick {
        level: Priority::High,
        ..make_pick("one.json", "High bug.", "M", "Fix high bug.")
    };
    let state = RefCell::new(HmBuild {
        lane: "bugs".into(),
        hail_mary: true,
        lifted: Some(high.clone()),
        work: vec![
            high,
            make_pick("two.json", "Bug two.", "S", "Fix bug two."),
            make_pick("three.json", "Bug three.", "S", "Fix bug three."),
        ],
        sessions: vec![ready_end("abc1234", "Bug three.")],
        subjects: vec!["High bug.".into(), "Bug two.".into(), "Bug three.".into()],
        ..HmBuild::default()
    });
    let mut pass = HmPass(&state);
    let roles = HmRoles(&state);
    BuildLoop::new(&mut pass, &roles, &roles, &roles, &roles, &roles).run("");

    let w = state.borrow();
    assert_eq!(w.calls.len(), 1);
    assert!(w.tasks[0].contains("HAIL MARY BATCH (3 items)"));
    assert!(w.tasks[0].contains("Fix bug two."));
    assert!(w.tasks[0].contains("Fix bug three."));
    assert!(w
        .said
        .iter()
        .any(|line| line.contains("hail mary batch of 3 items")));
    assert_eq!(w.shipped, vec![("abc1234".into(), "High bug.".into())]);

    let urgent = Pick {
        level: Priority::Urgent,
        ..make_pick("u1.json", "Urgent bug.", "S", "Fix urgent bug.")
    };
    let urgent_state = RefCell::new(HmBuild {
        lane: "bugs".into(),
        hail_mary: true,
        lifted: Some(urgent.clone()),
        work: vec![
            urgent,
            make_pick("two.json", "Bug two.", "S", "Fix bug two."),
        ],
        sessions: vec![ready_end("urg1234", "Urgent bug.")],
        subjects: vec!["Urgent bug.".into()],
        ..HmBuild::default()
    });
    let mut urgent_pass = HmPass(&urgent_state);
    let urgent_roles = HmRoles(&urgent_state);
    BuildLoop::new(
        &mut urgent_pass,
        &urgent_roles,
        &urgent_roles,
        &urgent_roles,
        &urgent_roles,
        &urgent_roles,
    )
    .run("");

    let uw = urgent_state.borrow();
    assert_eq!(uw.calls.len(), 1);
    assert!(!uw.tasks[0].contains("HAIL MARY BATCH"));
    assert_eq!(uw.shipped, vec![("urg1234".into(), "Urgent bug.".into())]);
}

#[test]
fn tools_loop_hail_mary_batches_lifted_high_and_keeps_urgent_solo() {
    let high = Pick {
        level: Priority::High,
        ..make_pick("t1.json", "High tool.", "M", "Build high tool.")
    };
    let mut w = HmTools {
        hail_mary: true,
        lifted: Some(high.clone()),
        items: vec![
            high,
            make_pick("t2.json", "Tool two.", "S", "Build tool two."),
        ],
        sessions: vec![ready_end("toolsha123", "Tool two.")],
        subjects: vec!["High tool.".into(), "Tool two.".into()],
        ..HmTools::default()
    };
    let end = ToolsLoop::run(&mut w);
    assert_eq!(end, LoopEnd::Stopped);
    assert_eq!(w.calls, vec![("build".into(), "M".into())]);
    assert!(w.tasks[0].contains("HAIL MARY BATCH (2 items)"));
    assert!(w.tasks[0].contains("Build tool two."));
    assert!(w
        .said
        .iter()
        .any(|line| line.contains("hail mary batch of 2 items")));
    assert_eq!(w.landed, vec![("toolsha123".into(), "High tool.".into())]);

    let urgent = Pick {
        level: Priority::Urgent,
        ..make_pick("u1.json", "Urgent tool.", "S", "Build urgent tool.")
    };
    let mut uw = HmTools {
        hail_mary: true,
        lifted: Some(urgent.clone()),
        items: vec![
            urgent,
            make_pick("t2.json", "Tool two.", "S", "Build tool two."),
        ],
        sessions: vec![ready_end("toolsha123", "Urgent tool.")],
        subjects: vec!["Urgent tool.".into()],
        ..HmTools::default()
    };
    let end = ToolsLoop::run(&mut uw);
    assert_eq!(end, LoopEnd::Stopped);
    assert_eq!(uw.calls, vec![("build".into(), "S".into())]);
    assert!(!uw.tasks[0].contains("HAIL MARY BATCH"));
    assert_eq!(
        uw.landed,
        vec![("toolsha123".into(), "Urgent tool.".into())]
    );
}

#[test]
fn single_item_commits_do_not_trigger_batch_done_marking() {
    let mut w = ship_kit();
    w.commits = vec![
        Commit {
            sha: "aaa1111".into(),
            subject: "Feature one, part 1: first.".into(),
        },
        Commit {
            sha: "bbb2222".into(),
            subject: "Feature one, part 2: second.".into(),
        },
    ];
    w.names = |_| false;
    let each = with_kit(&mut w, |roles| Each::of(roles, "", "bbb2222"));
    assert_eq!(each.shipped, None);
    assert_eq!(each.parks, []);
}
