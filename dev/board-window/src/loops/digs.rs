use super::pass::Pass;
use crate::away::Away;
use crate::cmds::devhome::DevHome;
use crate::cmds::digadd::DigAdd;
use crate::control::SessionHost;
use crate::program::Program;
use crate::queue::Queue;
use crate::session::cmd::SessionCmd;
use crate::session::flags::Flags;
use crate::session::{End, Opts, Session};
use crate::topics::{self, state_word, DigClass, DigDecision};
use crate::Error;
use jiff::Zoned;
pub use prw_dev_reader::loops::digs::{in_order, rank, read_in_order, Dig, DIG};
use std::fs;
use std::path::{Path, PathBuf};

const MOST_TRIES: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettleOutcome {
    Settled { id: String },
    Fallback(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedSettle {
    Queued {
        id: String,
        lane: String,
        tracks: bool,
        summary: String,
    },
    Failed(String),
}

pub fn parse_settle_result(line: &str) -> ParsedSettle {
    let mut clean = line.trim();
    while let Some(rest) = clean.strip_prefix('`').or_else(|| clean.strip_prefix("**")) {
        clean = rest;
    }
    while let Some(rest) = clean.strip_suffix('`').or_else(|| clean.strip_suffix("**")) {
        clean = rest;
    }
    clean = clean.trim();
    if let Some(rest) = clean.strip_prefix("READY ") {
        let (head, tail) = rest.split_once(" | ").unwrap_or((rest, ""));
        let mut words = head.split_whitespace();
        let Some(id) = words.next().filter(|id| topics::valid_slug(id)) else {
            return ParsedSettle::Failed("auto-settle returned an invalid item id".into());
        };
        let Some(lane) = words.next() else {
            return ParsedSettle::Failed("auto-settle returned no lane".into());
        };
        let tracks = words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("tracks"));
        let summary = if tail.trim().is_empty() {
            id.to_string()
        } else {
            tail.trim().to_string()
        };
        return ParsedSettle::Queued {
            id: id.to_string(),
            lane: lane.to_string(),
            tracks,
            summary,
        };
    }
    for prefix in ["FAILED ", "PARKED ", "WAITING "] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            let why = rest.trim();
            return ParsedSettle::Failed(if why.is_empty() {
                "auto-settle reported a blocker".into()
            } else {
                why.to_string()
            });
        }
    }
    ParsedSettle::Failed("auto-settle queued no item".into())
}

pub fn append_fallback_note(path: &Path, reason: &str) {
    let Ok(mut text) = fs::read_to_string(path) else {
        return;
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("\n## Auto-settle fallback\n- ");
    text.push_str(reason.trim());
    text.push('\n');
    if let Err(err) = fs::write(path, text) {
        eprintln!("digs: could not write {}: {err}", path.display());
    }
}

fn append_away_note(tools: &Path, topic: &str, id: &str, summary: &str) {
    let path = DevHome::of(tools).join("topics/away.md");
    if let Some(parent) = path.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            eprintln!("digs: could not create {}: {err}", parent.display());
        }
    }
    let mut text = fs::read_to_string(&path).unwrap_or_else(|_| "# away\n\n".to_string());
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let stamp = Zoned::now().strftime("%Y-%m-%d %H:%M");
    let pick = if summary.trim().is_empty() {
        id
    } else {
        summary.trim()
    };
    let entry = format!("- {stamp} Went with {pick} (topic {topic} -> {id})\n");
    text.push_str(&entry);
    if let Err(err) = fs::write(&path, text) {
        eprintln!("digs: could not write {}: {err}", path.display());
    }
}

pub fn apply_settled_topic(
    tools: &Path,
    topic: &str,
    id: &str,
    tracks: bool,
    away: bool,
    summary: &str,
) {
    let path = DevHome::of(tools).join(format!("topics/{topic}.md"));
    if tracks {
        if let Err(err) = topics::add_track(&path, id) {
            eprintln!("digs: could not add track to {}: {err}", path.display());
        }
    } else if let Err(err) = fs::remove_file(&path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!("digs: could not remove {}: {err}", path.display());
        }
    }
    if away {
        append_away_note(tools, topic, id, summary);
    }
}

pub trait DigWorld {
    fn digs(&mut self) -> Vec<Dig>;
    fn topic_state(&mut self, topic: &str) -> Option<String>;
    fn dig_text(&mut self, topic: &str) -> Option<String>;
    fn is_away(&mut self) -> bool;
    fn run(&mut self, d: &Dig) -> End;
    fn settle(&mut self, d: &Dig, dig_text: &str, away: bool) -> SettleOutcome;
    fn put(&mut self, d: &Dig);
    fn drop_dig(&mut self, topic: &str, why: &str);
    fn unmark(&mut self, topic: &str);
    fn append_note(&mut self, topic: &str, reason: &str);
    fn promote(&mut self, topic: &str);
    fn say(&mut self, line: &str);
}

fn wrote_dig(before: Option<&str>, after: Option<&str>) -> bool {
    after.is_some() && after != before
}

pub fn pick(digs: &[Dig], states: &dyn Fn(&str) -> String) -> Option<usize> {
    digs.iter()
        .enumerate()
        .filter(|(_, d)| d.state != Dig::PARKED)
        .min_by_key(|(_, d)| rank(d, state_word(&states(&d.topic)) == "open"))
        .map(|(at, _)| at)
}

fn end_dig(w: &mut dyn DigWorld, topic: &str, why: &str) {
    w.say(why);
    w.unmark(topic);
    w.drop_dig(topic, why);
}

fn live(w: &mut dyn DigWorld) -> Vec<(Dig, String)> {
    let mut left = Vec::new();
    for d in w.digs() {
        match w.topic_state(&d.topic) {
            None => end_dig(w, &d.topic, &format!("dig dropped: topic {} gone", d.topic)),
            Some(state) => left.push((d, state)),
        }
    }
    left
}

pub fn step(w: &mut dyn DigWorld) -> bool {
    let (digs, states): (Vec<Dig>, Vec<String>) = live(w).into_iter().unzip();
    let state_of = |topic: &str| {
        let at = digs.iter().position(|d| d.topic == topic);
        at.map(|at| states[at].clone()).unwrap_or_default()
    };
    let Some(at) = pick(&digs, &state_of) else {
        return false;
    };
    let mut d = digs[at].clone();
    d.state = Dig::RUNNING.into();
    w.put(&d);
    w.say(&format!("dig start: {}", d.topic));
    let before = w.dig_text(&d.topic);
    let end = w.run(&d);
    let after = w.dig_text(&d.topic);
    if wrote_dig(before.as_deref(), after.as_deref()) {
        let dig_body = after.as_deref().unwrap_or("");
        let away = w.is_away();
        match DigClass::parse(dig_body).decide(away) {
            DigDecision::AutoSettle => match w.settle(&d, dig_body, away) {
                SettleOutcome::Settled { id } => {
                    end_dig(w, &d.topic, &format!("dig settled: {} -> {id}", d.topic));
                }
                SettleOutcome::Fallback(reason) => {
                    w.append_note(&d.topic, &reason);
                    w.promote(&d.topic);
                    end_dig(w, &d.topic, &format!("dig done: {}", d.topic));
                }
            },
            DigDecision::AskMaintainer => {
                w.promote(&d.topic);
                end_dig(w, &d.topic, &format!("dig done: {}", d.topic));
            }
        }
        return true;
    }
    let cut_off = end.cut_off() || end.result == End::WAITS;
    if cut_off || end.stopped {
        d.state = Dig::QUEUED.into();
        w.put(&d);
        w.say(&format!("dig cut off: {}, again later", d.topic));
        return end.stopped;
    }
    d.tries += 1;
    let parked = d.tries >= MOST_TRIES;
    d.state = if parked { Dig::PARKED } else { Dig::QUEUED }.into();
    w.put(&d);
    if parked {
        w.promote(&d.topic);
        w.say(&format!(
            "dig parked: {} (no \"## Dig\" after {MOST_TRIES} tries)",
            d.topic
        ));
    }
    true
}

pub struct Real {
    tools: PathBuf,
    q: Queue,
}

impl Real {
    pub fn at(tools: &Path) -> Real {
        Real {
            tools: tools.to_path_buf(),
            q: Queue::at(tools),
        }
    }

    pub fn in_order(&mut self) -> Vec<Dig> {
        let digs = self.digs();
        let states: Vec<(String, String)> = digs
            .iter()
            .map(|d| {
                (
                    d.topic.clone(),
                    self.topic_state(&d.topic).unwrap_or_default(),
                )
            })
            .collect();
        let state_of = |topic: &str| {
            states
                .iter()
                .find(|(t, _)| t == topic)
                .map(|(_, s)| s.clone())
                .unwrap_or_default()
        };
        in_order(&digs, &state_of)
    }

    fn topic_file(&self, topic: &str) -> PathBuf {
        DevHome::of(&self.tools).join(format!("topics/{topic}.md"))
    }

    pub fn file_dig_text(path: &Path) -> Option<String> {
        let text = fs::read_to_string(path).ok()?;
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if line.trim_end() == "## Dig" {
                return Some(text[offset..].to_string());
            }
            offset += line.len();
        }
        None
    }

    fn strip_frontmatter(text: &str) -> &str {
        text.strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .map_or(text, |(_, body)| body)
    }

    fn prompt(&self, d: &Dig) -> String {
        let agent = fs::read_to_string(self.tools.join("agents/dig.md")).unwrap_or_default();
        let body = Self::strip_frontmatter(&agent);
        format!(
            "{}\n\nTopic file: {}. What to find: {}",
            body.trim(),
            self.topic_file(&d.topic).display(),
            d.brief
        )
    }

    fn settle_prompt(&self, d: &Dig, dig_text: &str, away: bool) -> String {
        let agent = fs::read_to_string(self.tools.join("agents/item.md")).unwrap_or_default();
        let body = Self::strip_frontmatter(&agent).trim();
        let today = Zoned::now().strftime("%Y-%m-%d").to_string();
        let mode = if away { "away" } else { "normal" };
        let confirmed = if away {
            format!(
                "dev chat pick, maintainer away ({today}, topic {})",
                d.topic
            )
        } else {
            format!(
                "dev chat pick, a bug with one fix ({today}, topic {}) — or dev chat pick, operational ({today}, topic {})",
                d.topic, d.topic
            )
        };
        let run = Program::run_line(&self.tools);
        format!(
            "{body}\n\nAuto-settle a finished dig.\n\
             Mode: {mode}. Topic: {} (file: {}).\n\
             Confirmed line rule: `Confirmed: \"{confirmed}\"`.\n\
             1. Read the topic file and verify auto-settle is safe. If there is a genuine blocker, deletion, outward GitHub/Jira write, irreversible/breaking schema change, or (in normal mode) a UI change, trade-off, or open question for the maintainer, queue nothing and end with `FAILED <short reason>`.\n\
             2. Otherwise queue the winning pick via `QUEUE_NO_FOLD=1 {run} queue-add <item-file> --lane <lane>` following the item rules above (include `Topic: ~/.pr-watch-dev/topics/{}.md`). Do not delete the topic file or edit away.md yourself; the runner handles that after verifying the queued item.\n\
             3. End with exactly one last line:\n\
             - Single-item topic (most cases): `READY <queue-id> <lane> settled | <short summary of the pick>`\n\
             - Multi-part topic that must stay open tracking follow-up work: `READY <queue-id> <lane> tracks | <short summary of the pick>`\n\
             - Blocker or failure: `FAILED <short reason>`\n\n\
             Finished dig:\n{dig_text}",
            d.topic,
            self.topic_file(&d.topic).display(),
            d.topic,
        )
    }
}

impl DigWorld for Real {
    fn digs(&mut self) -> Vec<Dig> {
        let mut files: Vec<PathBuf> = fs::read_dir(self.q.pairs.root.join("digs"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.retain(|p| p.extension().is_some_and(|e| e == "json"));
        files.sort();
        files
            .iter()
            .filter_map(|p| serde_json::from_str(&fs::read_to_string(p).ok()?).ok())
            .collect()
    }

    fn topic_state(&mut self, topic: &str) -> Option<String> {
        if !self.topic_file(topic).is_file() {
            return None;
        }
        topics::read(&self.tools, topic).map(|t| t.state)
    }

    fn dig_text(&mut self, topic: &str) -> Option<String> {
        Self::file_dig_text(&self.topic_file(topic))
    }

    fn is_away(&mut self) -> bool {
        Away::here().decides_alone()
    }

    fn run(&mut self, d: &Dig) -> End {
        let topic_file = self.topic_file(&d.topic);
        let before = Self::file_dig_text(&topic_file);
        let mut done = || {
            let after = Self::file_dig_text(&topic_file);
            wrote_dig(before.as_deref(), after.as_deref())
        };
        SessionCmd::start_as(
            &self.tools,
            &self.q.branch.repo,
            &self.prompt(d),
            "dig",
            Opts {
                done: Some(&mut done),
                ..Opts::default()
            },
            flags(),
        )
    }

    fn settle(&mut self, d: &Dig, dig_text: &str, away: bool) -> SettleOutcome {
        let mut over = Opts::second_look();
        let end = SessionCmd::start_as(
            &self.tools,
            &self.q.branch.repo,
            &self.settle_prompt(d, dig_text, away),
            "dig",
            Opts {
                no_source_wait: true,
                over: Some(&mut over),
                ..Opts::default()
            },
            flags(),
        );
        if end.cut_off() || end.cannot_start() {
            return SettleOutcome::Fallback("auto-settle session did not finish".into());
        }
        let result = if !end.result.is_empty() {
            end.result
        } else if !end.answer.is_empty() {
            let answer = fs::read_to_string(&end.answer).unwrap_or_default();
            Session::result_of(&answer)
        } else {
            String::new()
        };
        match parse_settle_result(&result) {
            ParsedSettle::Failed(reason) => SettleOutcome::Fallback(reason),
            ParsedSettle::Queued {
                id,
                lane,
                tracks,
                summary,
            } => {
                let exists = self
                    .q
                    .pairs
                    .root
                    .join(&lane)
                    .join(format!("{id}.json"))
                    .is_file()
                    || topics::item_is_active(&self.q.pairs.root, &id);
                if !exists {
                    return SettleOutcome::Fallback(format!(
                        "auto-settle reported {id} but no queued item was found"
                    ));
                }
                apply_settled_topic(
                    &self.tools,
                    &d.topic,
                    &id,
                    tracks,
                    away && Away::here().is_away(),
                    &summary,
                );
                SettleOutcome::Settled { id }
            }
        }
    }

    fn put(&mut self, d: &Dig) {
        if d.write(&self.q.pairs.root).is_ok() {
            self.q.save_locked(&format!("dig {}: {}", d.state, d.topic));
        }
    }

    fn drop_dig(&mut self, topic: &str, why: &str) {
        if fs::remove_file(Dig::file(&self.q.pairs.root, topic)).is_ok() {
            self.q.save_locked(why);
        }
    }

    fn unmark(&mut self, topic: &str) {
        DigAdd::mark(&self.topic_file(topic), false);
    }

    fn append_note(&mut self, topic: &str, reason: &str) {
        append_fallback_note(&self.topic_file(topic), reason);
    }

    fn promote(&mut self, topic: &str) {
        let path = self.topic_file(topic);
        if let Err(why) = topics::promote_open(&path, None) {
            self.say(&format!("dig promote failed for {topic}: {why}"));
        }
    }

    fn say(&mut self, line: &str) {
        Pass::at(&self.tools).say(line);
    }
}

pub fn flags() -> Flags {
    Flags {
        pauses: Some(String::new()),
        ..Flags::default()
    }
}

pub fn start_with(
    tools: &Path,
    has: impl Fn(&str) -> bool,
    queued: bool,
    spawn: impl FnOnce(&str, &str) -> Result<(), Error>,
) -> Result<String, Error> {
    if has(DIG) {
        return Ok("a dig already runs".into());
    }
    if !queued {
        return Ok("no dig waits".into());
    }
    spawn(DIG, &format!("{} dig", Program::run_line(tools)))?;
    Ok(format!("dig started: {}", crate::control::attach_hint(DIG)))
}

fn start(tools: &Path) -> Result<String, Error> {
    let m = crate::control::mux(tools)?;
    let queued = Real::at(tools)
        .digs()
        .iter()
        .any(|d| d.state != Dig::PARKED);
    start_with(
        tools,
        |name| m.has(name),
        queued,
        |name, command| {
            m.start(name, command);
            m.has(name)
                .then_some(())
                .ok_or_else(|| Error::Failed("session host did not start the dig".to_string()))
        },
    )
}

pub fn main(tools: &Path, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None => {
            step(&mut Real::at(tools));
            0
        }
        Some("start") => match start(tools) {
            Ok(said) => {
                println!("{said}");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        Some(other) => {
            eprintln!("dig: unknown argument {other}");
            2
        }
    }
}
