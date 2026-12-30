pub mod analyze;
pub mod engine;
pub use engine::TestLog;
pub use prw_dev_reader::cmds::optimizer::scorecard;

use super::digadd::DigAdd;
use super::files::{self, put_unique};
use super::queueadd;
use super::refactorfind::read_answer_for;
use super::trace::TraceViews;
use crate::cmds::devhome::DevHome;
use crate::control::holds::Holds;
use crate::control::SessionHost;
use crate::error::IoAt;
use crate::program::Program;
use crate::queue::pairs::Pairs;
use crate::queue::priority::Priorities;
use crate::queue::Queue;
use crate::reader::holds::pause_id;
use crate::reader::items::Priority;
use crate::session::cmd::SessionCmd;
use crate::session::flags::Flags;
use crate::session::{End, Opts};
use crate::ship::prw::Prw;
use crate::ship::release::ShipRelease as _;
use crate::ship::world::Real as Ship;
use crate::topics;
use crate::watchdog::daily::{OPTIMIZER, OPTIMIZER_TRIED};
use crate::Error;
use engine::{AddResult, OptimizerEngine, OptimizerWorld, Places};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use scorecard::{Scorecard, SCORECARD_FILE, TRACKED_LANES};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LANE: &str = "tools";
const PRW_LIMIT: Duration = Duration::from_secs(60);

pub fn read_answer(end: &End) -> Option<String> {
    read_answer_for(end, "READY optimizer")
}

pub fn existing_ids_in(pairs: &Pairs, lane: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for dir in [
        lane.to_string(),
        format!("parked/{lane}"),
        format!("later/{lane}"),
    ] {
        ids.extend(pairs.in_dir(&dir).into_iter().map(|item| item.id));
    }
    ids
}

fn shipped_log_in<T, F>(q: &Queue, lane: &str, format: &str, parse_header: F) -> BTreeMap<String, T>
where
    T: Clone,
    F: Fn(&str) -> Option<T>,
{
    let folder = format!("done/{lane}");
    let prefix = format!("{folder}/");
    let log = q
        .branch
        .git(&[
            "log",
            format,
            "--name-only",
            "--diff-filter=A",
            "--",
            &folder,
        ])
        .stdout;
    let mut out = BTreeMap::new();
    let mut current: Option<T> = None;
    for line in log.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(id) = line
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".json"))
            .filter(|id| !id.contains('/'))
        {
            if let Some(val) = current.as_ref() {
                out.entry(id.to_string()).or_insert_with(|| val.clone());
            }
        } else if let Some(parsed) = parse_header(line) {
            current = Some(parsed);
        }
    }
    out
}

pub fn shipped_ids_in(q: &Queue, lane: &str) -> BTreeMap<String, String> {
    shipped_log_in(q, lane, "--format=%cs", |line| {
        (line.len() == 10 && line.as_bytes()[4] == b'-' && line.as_bytes()[7] == b'-')
            .then(|| line.to_string())
    })
}

pub fn shipped_times_in(q: &Queue, lane: &str) -> BTreeMap<String, i64> {
    shipped_log_in(q, lane, "--format=%ct", |line| line.parse::<i64>().ok())
}

pub fn has_pending_bottlenecks(tools: &Path, pairs: &Pairs) -> bool {
    let state = DevHome::of(tools).join("state");
    let Ok(card) = Scorecard::read(&state.join(SCORECARD_FILE)) else {
        return true;
    };
    if card.tracked.iter().all(|fix| fix.after.is_some()) {
        return false;
    }
    let waiting: Vec<String> = TRACKED_LANES
        .iter()
        .flat_map(|lane| pairs.in_dir(lane).into_iter().map(|item| item.id))
        .collect();
    let mut in_flight = Vec::new();
    if let Ok(entries) = fs::read_dir(&state) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("standing-")
                || !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            if let Some(s) = crate::standing::Standing::read(&path) {
                if s.stage != crate::standing::Stage::Idle && !s.item.is_empty() {
                    let slug = crate::queue::text::slug(&s.item);
                    in_flight.push(s.item);
                    if !slug.is_empty() {
                        in_flight.push(slug);
                    }
                }
            }
        }
    }
    card.has_pending(&waiting, &in_flight)
}

pub fn shipped_sha_in(q: &Queue, lanes: &[&str], item_id: &str) -> Option<String> {
    for lane in lanes {
        let rel = format!("done/{lane}/{item_id}.json");
        let on_disk = q.pairs.root.join(&rel);
        let text = if let Ok(s) = fs::read_to_string(&on_disk) {
            Some(s)
        } else {
            let rev = q
                .branch
                .git(&["log", "-1", "--format=%H", "--diff-filter=A", "--", &rel])
                .stdout;
            let commit = rev.trim();
            if commit.is_empty() {
                None
            } else {
                let show = q.branch.git(&["show", &format!("{commit}:{rel}")]);
                show.ok().then_some(show.stdout)
            }
        };
        if let Some(sha) = text
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["done"]["sha"].as_str().map(String::from))
            .filter(|s| !s.is_empty())
        {
            return Some(sha);
        }
    }
    None
}

fn is_hex_commit(value: &str) -> bool {
    (7..=40).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn version_holds_sha(repo: &Path, sha: &str, version: &str) -> Option<bool> {
    let rev = if version.starts_with('v') || is_hex_commit(version) {
        version.to_string()
    } else {
        format!("v{version}")
    };
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["merge-base", "--is-ancestor", sha, &rev])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

fn test_fn_name(what: &str) -> Option<&str> {
    let trimmed = what.trim();
    let after_space = trimmed.rsplit([' ', '\t']).next().unwrap_or(trimmed);
    let name = after_space
        .rsplit("::")
        .next()
        .unwrap_or(after_space)
        .trim();
    (!name.is_empty()).then_some(name)
}

fn git_grep_word_in(repo: &Path, word: &str) -> Option<bool> {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["grep", "-q", "-w", "-F", "-e", word, "--", "*.rs"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

pub fn test_exists_in(repo: &Path, dev_repo: &Path, what: &str) -> bool {
    let Some(name) = test_fn_name(what) else {
        return true;
    };
    match git_grep_word_in(repo, name) {
        Some(true) | None => return true,
        Some(false) => {}
    }
    if dev_repo != repo {
        return git_grep_word_in(dev_repo, name).unwrap_or(true);
    }
    false
}

pub fn open_trace_keys_in(tools: &Path) -> Vec<String> {
    let dir = DevHome::of(tools).join("topics");
    let mut keys = Vec::new();
    for topic in topics::open(tools) {
        let Ok(text) = fs::read_to_string(dir.join(format!("{}.md", topic.stem))) else {
            continue;
        };
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("Trace:") {
                let key = rest.trim();
                if !key.is_empty() {
                    keys.push(key.to_string());
                }
            }
        }
    }
    keys
}

pub fn add_item(q: &Queue, text: &str, high_priority: bool) -> AddResult {
    let added = queueadd::add_job_with_id(q, text, LANE, true);
    if added.ok && high_priority {
        let priorities = Priorities::of(q);
        if let Err(err) = priorities.locked(|| {
            let title = priorities.put(Priority::High, LANE, &added.id, "optimizer")?;
            priorities.say(Priority::High, LANE, &title, "optimizer");
            q.branch.save(&format!("priority high: {title}"));
            Ok::<(), Error>(())
        }) {
            eprintln!("optimizer: could not set high priority: {err}");
        }
    }
    AddResult {
        ok: added.ok,
        id: added.id,
        said: added.said,
    }
}

pub fn open_topic(tools: &Path, topic: &str, text: &str) -> Result<(), Error> {
    let dir = DevHome::of(tools).join("topics");
    fs::create_dir_all(&dir).at("topic folder")?;
    let file = dir.join(format!("{topic}.md"));
    if !file.exists() {
        put_unique(&file, text)?;
    }
    Ok(())
}

pub fn open_waiting_topic(tools: &Path, topic: &str, text: &str, brief: &str) -> AddResult {
    let file = DevHome::of(tools).join(format!("topics/{topic}.md"));
    let existed = file.exists();
    let queued = open_topic(tools, topic, text).and_then(|()| DigAdd::add(tools, topic, brief));
    let mut said = match &queued {
        Ok(()) => format!("opened topic {topic} and queued dig"),
        Err(why) => why.to_string(),
    };
    if queued.is_err() && !existed && file.exists() {
        if let Err(err) = fs::remove_file(&file) {
            said = format!("{said}; rollback failed for {}: {err}", file.display());
        }
    }
    AddResult {
        ok: queued.is_ok(),
        id: topic.to_string(),
        said,
    }
}

pub struct Real(Ship);

impl Real {
    pub fn at(tools: &Path) -> Real {
        Real(Ship::at(tools, ""))
    }

    fn scorecard_path(&self) -> PathBuf {
        DevHome::of(&self.0.q.tools)
            .join("state")
            .join(SCORECARD_FILE)
    }
}

impl OptimizerWorld for Real {
    fn today(&mut self) -> String {
        today()
    }

    fn paused(&mut self) -> bool {
        Holds::bars(
            &DevHome::of(&self.0.q.tools).join("state"),
            pause_id("optimizer"),
        )
        .is_some()
    }

    fn read_scorecard(&mut self) -> Result<Scorecard, Error> {
        Scorecard::read(&self.scorecard_path())
    }

    fn save_scorecard(&mut self, card: &Scorecard) {
        card.write(&self.scorecard_path());
    }

    fn existing_ids(&mut self) -> Vec<String> {
        TRACKED_LANES
            .iter()
            .flat_map(|lane| existing_ids_in(&self.0.q.pairs, lane))
            .collect()
    }

    fn shipped_ids(&mut self) -> BTreeMap<String, String> {
        let mut all = BTreeMap::new();
        for lane in TRACKED_LANES {
            for (id, day) in shipped_ids_in(&self.0.q, lane) {
                all.entry(id).or_insert(day);
            }
        }
        all
    }

    fn shipped_at(&mut self) -> BTreeMap<String, i64> {
        let mut all = BTreeMap::new();
        for lane in TRACKED_LANES {
            for (id, ts) in shipped_times_in(&self.0.q, lane) {
                all.entry(id).or_insert(ts);
            }
        }
        all
    }

    fn version_holds_fix(&mut self, item_id: &str, version: &str) -> Option<bool> {
        let sha = shipped_sha_in(&self.0.q, &TRACKED_LANES, item_id)?;
        version_holds_sha(&self.0.q.branch.repo, &sha, version)
    }

    fn commit_holds_fix(&mut self, item_id: &str, commit: &str) -> Option<bool> {
        let sha = shipped_sha_in(&self.0.q, &TRACKED_LANES, item_id)?;
        version_holds_sha(&self.0.q.branch.repo, &sha, commit).or_else(|| {
            let dev_repo = Program::dev_repo_of(&self.0.q.tools);
            (dev_repo != self.0.q.branch.repo)
                .then(|| version_holds_sha(&dev_repo, &sha, commit))
                .flatten()
        })
    }

    fn test_exists(&mut self, what: &str) -> bool {
        let dev_repo = Program::dev_repo_of(&self.0.q.tools);
        test_exists_in(&self.0.q.branch.repo, &dev_repo, what)
    }

    fn open_trace_keys(&mut self) -> Vec<String> {
        open_trace_keys_in(&self.0.q.tools)
    }

    fn decisions(&mut self) -> String {
        let dev_repo = Program::dev_repo_of(&self.0.q.tools);
        match crate::decisionlist::DecisionList::read(&dev_repo, &self.0.q.branch.repo) {
            Ok(text) => text,
            Err((path, err)) => {
                self.say(&format!(
                    "optimizer: could not read {}: {err}",
                    path.display()
                ));
                String::new()
            }
        }
    }

    fn places(&mut self) -> Places {
        Places {
            tools: self.0.q.tools.display().to_string(),
            repo: self.0.q.branch.repo.display().to_string(),
        }
    }

    fn dig_bottleneck(&mut self, prompt: &str) -> Option<String> {
        let flags = Flags {
            pauses: Some(String::new()),
            ..Flags::default()
        };
        read_answer(&SessionCmd::start_as(
            &self.0.q.tools,
            &self.0.q.branch.repo,
            prompt,
            "optimizer",
            Opts::default(),
            flags,
        ))
    }

    fn add_tools_item(&mut self, text: &str, high_priority: bool) -> AddResult {
        add_item(&self.0.q, text, high_priority)
    }

    fn open_waiting_topic(&mut self, topic: &str, text: &str, brief: &str) -> AddResult {
        open_waiting_topic(&self.0.q.tools, topic, text, brief)
    }

    fn close_topic(&mut self, topic: &str, _note: &str) {
        let file = DevHome::of(&self.0.q.tools).join(format!("topics/{topic}.md"));
        if let Err(err) = fs::remove_file(&file) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("optimizer: could not remove {}: {err}", file.display());
            }
        }
    }

    fn say(&mut self, line: &str) {
        self.0.say(line);
    }
}

fn read_app_spans(tools: &Path) -> Option<Value> {
    Prw::ask(&Prw::path(tools), &["logs", "spans", "--json"], PRW_LIMIT).ok()
}

fn suite_sha_of(name: &str) -> Option<String> {
    let rest = name.strip_prefix("suite-")?;
    let stem = (rest.len() > 4 && rest[rest.len() - 4..].eq_ignore_ascii_case(".log"))
        .then(|| &rest[..rest.len() - 4])?;
    is_hex_commit(stem).then(|| stem.to_string())
}

pub fn read_test_log_meta_for_day_in(sessions: &Path, day: &str, tz: &TimeZone) -> TestLog {
    let Ok(dir) = fs::read_dir(sessions) else {
        return TestLog::default();
    };
    let mut logs: Vec<(bool, std::time::SystemTime, String, PathBuf)> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_suite = name.starts_with("suite-");
            if (!is_suite && !name.starts_with("cargo-"))
                || !Path::new(&name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
            {
                return None;
            }
            let modified = e.metadata().ok()?.modified().ok()?;
            let ts = Timestamp::try_from(modified).ok()?;
            let log_day = ts.to_zoned(tz.clone()).strftime("%Y-%m-%d").to_string();
            (log_day == day).then_some((is_suite, modified, name, e.path()))
        })
        .collect();
    logs.sort_by(|a, b| {
        Reverse(a.0)
            .cmp(&Reverse(b.0))
            .then_with(|| Reverse(a.1).cmp(&Reverse(b.1)))
    });
    logs.iter()
        .find_map(|(is_suite, _, name, path)| {
            let text = fs::read_to_string(path).ok()?;
            text.contains("PASS [").then(|| TestLog {
                text,
                is_suite: *is_suite,
                sha: suite_sha_of(name),
            })
        })
        .unwrap_or_default()
}

pub fn read_test_log_for_day_in(sessions: &Path, day: &str, tz: &TimeZone) -> String {
    read_test_log_meta_for_day_in(sessions, day, tz).text
}

fn read_test_log_for_day(tools: &Path, day: &str) -> TestLog {
    read_test_log_meta_for_day_in(
        &DevHome::of(tools).join("sessions"),
        day,
        Zoned::now().time_zone(),
    )
}

fn stamp_tried(tools: &Path) {
    let stamp = DevHome::of(tools).join("state").join(OPTIMIZER_TRIED);
    if let Err(err) = put_unique(&stamp, &format!("{}\n", Timestamp::now().as_second())) {
        eprintln!("optimizer: could not write {}: {err}", stamp.display());
    }
}

fn today() -> String {
    Zoned::now().strftime("%Y-%m-%d").to_string()
}

pub fn run_rotation(tools: &Path, day: &str, host: &dyn SessionHost) {
    let said = start(tools, Some(day), host).unwrap_or_else(|why| why.to_string());
    files::say(tools, &format!("optimizer: {day}: {said}"));
}

fn latest_trace(tools: &Path) -> (String, String) {
    let state = DevHome::of(tools).join("state");
    let live = fs::read_to_string(state.join("trace.log")).unwrap_or_default();
    if !live.trim().is_empty() {
        return (today(), live);
    }
    let archive = state.join("archive");
    let mut days: Vec<String> = fs::read_dir(&archive)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let rest = name.strip_prefix("trace-")?;
            rest.strip_suffix(".log.gz")
                .or_else(|| rest.strip_suffix(".log"))
                .map(String::from)
        })
        .collect();
    days.sort();
    days.dedup();
    if let Some(day) = days.pop() {
        if let Ok(text) = TraceViews::archived(&archive, &day) {
            return (day, text);
        }
    }
    (today(), String::new())
}

pub fn start(tools: &Path, day: Option<&str>, host: &dyn SessionHost) -> Result<String, Error> {
    if host.has(OPTIMIZER) {
        return Ok("an optimizer pass already runs".into());
    }
    let day = day.map_or_else(String::new, |d| format!(" --day {d}"));
    host.start(
        OPTIMIZER,
        &format!("LANE=tools {} optimizer{day}", Program::utility_line(tools)),
    );
    if !host.has(OPTIMIZER) {
        return Err(Error::Failed(
            "session host did not start the optimizer".into(),
        ));
    }
    Ok(format!(
        "optimizer started: {}",
        crate::control::attach_hint(OPTIMIZER)
    ))
}

fn pass(tools: &Path, day: &str, trace: &str) {
    let app_spans = read_app_spans(tools);
    let test_log = read_test_log_for_day(tools, day);
    let prior = TraceViews::archived_prior(&DevHome::of(tools).join("state/archive"), day);
    OptimizerEngine::pass_with_test_log(
        &mut Real(Ship::at(tools, "")),
        trace,
        &prior,
        day,
        app_spans.as_ref(),
        &test_log,
    );
    stamp_tried(tools);
}

pub fn main(tools: &Path, args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        [] => {
            let (day, trace) = latest_trace(tools);
            pass(tools, &day, &trace);
            0
        }
        ["--day", day] => {
            let archive = DevHome::of(tools).join("state/archive");
            match TraceViews::archived(&archive, day) {
                Ok(trace) => {
                    pass(tools, day, &trace);
                    0
                }
                Err(why) => {
                    eprintln!("optimizer: {why}");
                    1
                }
            }
        }
        ["start"] => match crate::control::mux(tools).and_then(|host| start(tools, None, &host)) {
            Ok(said) => {
                println!("{said}");
                0
            }
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        _ => {
            eprintln!("optimizer: unknown arguments {}", words.join(" "));
            2
        }
    }
}
