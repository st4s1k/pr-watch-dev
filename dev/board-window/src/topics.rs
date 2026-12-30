use crate::cmds::devhome::DevHome;
use crate::error::IoAt;
pub use prw_dev_reader::topics::{
    all, grouped, has_active_owner, invalid_states, item_is_active, mode_line, mode_note, open,
    parse, queue_root, read, scan, state_word, valid_slug, Topic, TopicBucket, TopicScan,
};
use serde_json::Value;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

fn split_eol(line: &str) -> (&str, &str) {
    if let Some(body) = line.strip_suffix("\r\n") {
        (body, "\r\n")
    } else if let Some(body) = line.strip_suffix('\n') {
        (body, "\n")
    } else {
        (line, "")
    }
}

fn append_note(rest: &str, note: &str) -> String {
    let (before_opened, opened_tail) = match rest.find(". Opened") {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let trimmed = before_opened.trim_end();
    let (core, dot) = if opened_tail.is_empty() {
        match trimmed.strip_suffix('.') {
            Some(c) => (c, "."),
            None => (trimmed, ""),
        }
    } else {
        (trimmed, "")
    };
    let noted = if let Some(inner) = core.strip_suffix(')') {
        format!("{inner}; {note})")
    } else {
        format!("{core} ({note})")
    };
    format!("{noted}{dot}{opened_tail}")
}

pub fn promote_open_text(text: &str, note: Option<&str>) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 32);
    let mut changed = false;
    let mut seen_state = false;
    for raw in text.split_inclusive('\n') {
        if !seen_state {
            let (line, eol) = split_eol(raw);
            if let Some(at) = line.find("State:") {
                seen_state = true;
                let prefix = &line[..at];
                let after_colon = &line[at + 6..];
                let body = after_colon.trim_start();
                let ws = &after_colon[..after_colon.len() - body.len()];
                if state_word(body) == "open" {
                    let rest = &body["open".len()..];
                    let tail = match note {
                        Some(n) if !n.is_empty() => append_note(rest, n),
                        _ => rest.to_string(),
                    };
                    out.push_str(prefix);
                    out.push_str("State:");
                    out.push_str(ws);
                    out.push_str("asking");
                    out.push_str(&tail);
                    out.push_str(eol);
                    changed = true;
                    continue;
                }
            }
        }
        out.push_str(raw);
    }
    changed.then_some(out)
}

pub fn promote_open(path: &Path, note: Option<&str>) -> io::Result<bool> {
    let text = fs::read_to_string(path)?;
    let Some(next) = promote_open_text(&text, note) else {
        return Ok(false);
    };
    fs::write(path, next)?;
    Ok(true)
}

pub fn add_track_text(text: &str, item_id: &str) -> Option<String> {
    let id = item_id.trim().trim_end_matches(".json");
    if id.is_empty() {
        return None;
    }
    let already = text.lines().any(|raw| {
        raw.trim().strip_prefix("Tracks:").is_some_and(|rest| {
            rest.split(|c: char| c == ',' || c.is_whitespace())
                .any(|entry| entry.trim_end_matches(".json") == id)
        })
    });
    if already {
        return None;
    }
    let mut out = String::with_capacity(text.len() + id.len() + 16);
    let mut added = false;
    for raw in text.split_inclusive('\n') {
        let (line, eol) = split_eol(raw);
        if !added && line.trim_start().starts_with("Tracks:") {
            let trimmed = line.trim_end();
            out.push_str(trimmed);
            if !trimmed.ends_with(':') {
                out.push(',');
            }
            out.push(' ');
            out.push_str(id);
            out.push_str(eol);
            added = true;
            continue;
        }
        out.push_str(raw);
    }
    if added {
        return Some(out);
    }
    out.clear();
    for raw in text.split_inclusive('\n') {
        out.push_str(raw);
        if !added && raw.contains("State:") {
            if !raw.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("Tracks: ");
            out.push_str(id);
            out.push('\n');
            added = true;
        }
    }
    if !added {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("Tracks: ");
        out.push_str(id);
        out.push('\n');
    }
    Some(out)
}

pub fn add_track(path: &Path, item_id: &str) -> io::Result<bool> {
    let text = fs::read_to_string(path)?;
    let Some(next) = add_track_text(&text, item_id) else {
        return Ok(false);
    };
    fs::write(path, next)?;
    Ok(true)
}

pub fn retarget_tracks_text(text: &str, from: &[&str], to: &str) -> Option<String> {
    let target = to.trim().trim_end_matches(".json");
    if target.is_empty() || from.is_empty() {
        return None;
    }
    let old: Vec<&str> = from
        .iter()
        .map(|s| s.trim().trim_end_matches(".json"))
        .filter(|s| !s.is_empty())
        .collect();
    if old.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + target.len());
    let mut changed = false;
    for raw in text.split_inclusive('\n') {
        let (line, eol) = split_eol(raw);
        let trimmed = line.trim_start();
        if let Some(after) = trimmed.strip_prefix("Tracks:") {
            let indent = &line[..line.len() - trimmed.len()];
            let mut next: Vec<String> = Vec::new();
            let mut line_changed = false;
            for entry in after
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
            {
                let norm = entry.trim_end_matches(".json");
                let mapped = if old.contains(&norm) {
                    line_changed = true;
                    target
                } else {
                    entry
                };
                let mapped_norm = mapped.trim_end_matches(".json");
                if !next
                    .iter()
                    .any(|seen| seen.trim_end_matches(".json") == mapped_norm)
                {
                    next.push(mapped.to_string());
                }
            }
            if line_changed {
                out.push_str(indent);
                out.push_str("Tracks: ");
                out.push_str(&next.join(", "));
                out.push_str(eol);
                changed = true;
                continue;
            }
        }
        out.push_str(raw);
    }
    changed.then_some(out)
}

pub fn retarget_tracks(tools: &Path, from: &[&str], to: &str) -> Result<Vec<String>, crate::Error> {
    let target = to.trim().trim_end_matches(".json");
    if target.is_empty() || from.is_empty() {
        return Ok(Vec::new());
    }
    let old: Vec<&str> = from
        .iter()
        .map(|s| s.trim().trim_end_matches(".json"))
        .filter(|s| !s.is_empty())
        .collect();
    if old.is_empty() {
        return Ok(Vec::new());
    }
    let topics_dir = DevHome::of(tools).join("topics");
    let mut updated = Vec::new();
    for topic in all(tools) {
        if !topic
            .tracks
            .iter()
            .any(|t| old.contains(&t.trim_end_matches(".json")))
        {
            continue;
        }
        let path = topics_dir.join(format!("{}.md", topic.stem));
        let text = fs::read_to_string(&path).at(path.display().to_string())?;
        if let Some(next) = retarget_tracks_text(&text, &old, target) {
            fs::write(&path, next).at(path.display().to_string())?;
            updated.push(topic.stem);
        }
    }
    Ok(updated)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigDecision {
    AutoSettle,
    AskMaintainer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigQuestions {
    Missing,
    None,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigScope {
    Internal,
    Choice,
    Irreversible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DigClass {
    pub questions: DigQuestions,
    pub scope: DigScope,
}

const NEGATIONS: [&str; 6] = ["no", "not", "non", "without", "never", "zero"];

const IRREVERSIBLE_SIGNALS: [&str; 19] = [
    "irreversible",
    "destructive",
    "outward",
    "delete",
    "deletes",
    "deleted",
    "deleting",
    "deletion",
    "github write",
    "jira write",
    "post on github",
    "post to github",
    "post on jira",
    "post to jira",
    "comment on github",
    "comment on jira",
    "breaking schema",
    "schema migration",
    "breaking change",
];

const CHOICE_SIGNALS: [&str; 11] = [
    "ui",
    "visual",
    "mockup",
    "layout",
    "screen change",
    "trade-off",
    "tradeoff",
    "choice",
    "ux",
    "user-visible",
    "visible change",
];

const PICK_CHOICE_SIGNALS: [&str; 10] = [
    "ui change",
    "ui choice",
    "ui layout",
    "mockup",
    "screen change",
    "visual change",
    "trade-off",
    "tradeoff",
    "user-visible",
    "visible change",
];

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn clause_negated(before: &str) -> bool {
    let clause = before
        .rsplit([',', ';', '.', ':', '(', ')', '\n', '—'])
        .next()
        .unwrap_or(before);
    let after_contrast = clause
        .rsplit(" but ")
        .next()
        .unwrap_or(clause)
        .rsplit(" except ")
        .next()
        .unwrap_or(clause);
    after_contrast
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| NEGATIONS.contains(&word))
}

fn contains_unnegated(lower: &str, needle: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(rel) = lower[from..].find(needle) {
        let start = from + rel;
        let end = start + needle.len();
        let left_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let right_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if left_ok && right_ok && !clause_negated(&lower[..start]) {
            return true;
        }
        from = start + 1;
    }
    false
}

fn has_irreversible_signal(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    IRREVERSIBLE_SIGNALS
        .iter()
        .any(|needle| contains_unnegated(&lower, needle))
        || contains_unnegated(&lower, "blocker")
}

fn has_choice_signal(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    CHOICE_SIGNALS
        .iter()
        .any(|needle| contains_unnegated(&lower, needle))
}

fn has_pick_choice_signal(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    PICK_CHOICE_SIGNALS
        .iter()
        .any(|needle| contains_unnegated(&lower, needle))
}

fn heading_title(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(2..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some(rest.trim())
}

fn scope_value(line: &str) -> Option<&str> {
    let trimmed = line
        .trim()
        .trim_start_matches(['-', '*', '•'])
        .trim()
        .trim_start_matches("**");
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower.strip_prefix("scope:")?;
    let offset = trimmed.len() - rest.len();
    Some(trimmed[offset..].trim().trim_matches('*').trim())
}

fn is_none_line(line: &str) -> bool {
    if line.contains('?') {
        return false;
    }
    let clean = line
        .trim()
        .trim_start_matches(['-', '*', '•'])
        .trim()
        .trim_matches('*')
        .trim();
    let lower = clean.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("none") else {
        return false;
    };
    rest.chars()
        .next()
        .is_none_or(|c| !c.is_ascii_alphanumeric())
}

fn questions_has_open(body: &str) -> bool {
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && scope_value(l).is_none())
        .any(|l| !is_none_line(l))
}

impl DigClass {
    pub fn parse(dig_text: &str) -> Self {
        let mut section = "";
        let mut has_questions_section = false;
        let mut questions = String::new();
        let mut pick = String::new();
        let mut scopes = String::new();

        for line in dig_text.lines() {
            if let Some(title) = heading_title(line) {
                let lower = title.to_ascii_lowercase();
                if lower == "dig" {
                    section = "";
                } else if lower == "questions for the maintainer" || lower == "questions" {
                    section = "questions";
                    has_questions_section = true;
                } else if lower == "pick" {
                    section = "pick";
                } else {
                    section = "other";
                }
                continue;
            }
            if let Some(val) = scope_value(line) {
                scopes.push_str(val);
                scopes.push('\n');
            }
            match section {
                "questions" => {
                    questions.push_str(line);
                    questions.push('\n');
                }
                "pick" => {
                    pick.push_str(line);
                    pick.push('\n');
                }
                _ => {}
            }
        }

        let questions_kind = if !has_questions_section {
            DigQuestions::Missing
        } else if questions_has_open(&questions) {
            DigQuestions::Open
        } else {
            DigQuestions::None
        };
        let (irreversible_blocker, needs_maintainer_choice) = if scopes.is_empty() {
            (
                has_irreversible_signal(&questions) || has_irreversible_signal(&pick),
                has_choice_signal(&questions) || has_pick_choice_signal(&pick),
            )
        } else {
            (
                has_irreversible_signal(&scopes) || has_irreversible_signal(&questions),
                has_choice_signal(&scopes) || has_choice_signal(&questions),
            )
        };
        let scope = if irreversible_blocker {
            DigScope::Irreversible
        } else if needs_maintainer_choice {
            DigScope::Choice
        } else {
            DigScope::Internal
        };

        Self {
            questions: questions_kind,
            scope,
        }
    }

    pub fn decide(self, away: bool) -> DigDecision {
        if self.scope == DigScope::Irreversible {
            return DigDecision::AskMaintainer;
        }
        if away {
            return DigDecision::AutoSettle;
        }
        if self.questions == DigQuestions::None && self.scope == DigScope::Internal {
            DigDecision::AutoSettle
        } else {
            DigDecision::AskMaintainer
        }
    }
}

pub fn on_item_inactive(
    tools: &Path,
    item_id: &str,
    note: &str,
) -> Result<Vec<String>, crate::Error> {
    let id = item_id.trim_end_matches(".json");
    if id.is_empty() {
        return Ok(Vec::new());
    }
    let home = DevHome::of(tools);
    let topics_dir = home.join("topics");
    let queue = home.join(crate::queue::BRANCH);
    let mut promoted = Vec::new();
    for topic in all(tools) {
        if topic.bucket() != Some(TopicBucket::Open) {
            continue;
        }
        if !topic
            .tracks
            .iter()
            .any(|t| t.trim_end_matches(".json") == id)
        {
            continue;
        }
        if has_active_owner(&queue, &topic) {
            continue;
        }
        let path = topics_dir.join(format!("{}.md", topic.stem));
        if promote_open(&path, Some(note)).at(path.display().to_string())? {
            promoted.push(topic.stem);
        }
    }
    Ok(promoted)
}

pub fn on_item_done(tools: &Path, item_id: &str) -> Result<Vec<String>, crate::Error> {
    on_item_inactive(tools, item_id, "tracked items shipped")
}

pub fn list(topics: &[Topic]) -> String {
    if topics.is_empty() {
        return "No open topics.".to_string();
    }
    let lines: Vec<String> = topics
        .iter()
        .map(|t| {
            let (line, state) = (cut(&t.line, STATE_LIMIT), cut(&t.state, STATE_LIMIT));
            format!("- {}: {line} ({state})", t.name)
        })
        .collect();
    lines.join("\n")
}

const CUT: usize = 90;
pub const STATE_LIMIT: usize = 200;

fn cut(line: &str, limit: usize) -> String {
    if line.chars().count() <= limit {
        return line.to_string();
    }
    let head: String = line.chars().take(limit).collect();
    format!("{}\u{2026}", head.trim_end())
}

pub fn overview(topics: Vec<Topic>, _only_open: bool) -> String {
    let groups = grouped(topics);
    if groups.is_empty() {
        return "No open topics.".to_string();
    }
    let mut blocks = Vec::new();
    for (bucket, items) in groups {
        blocks.push(format!("{} ({})", bucket.label(), items.len()));
        blocks.extend(items.iter().map(|t| {
            format!(
                "{} \u{b7} {}\n{}",
                t.name,
                bucket.label(),
                cut(&t.line, CUT)
            )
        }));
    }
    blocks.join("\n\n")
}

const RESUME_WORDS: &str = "/clear ran (maintainer or /settle); settle mod sends \"resume\" soon. this chat's crons outlive /clear (CronList): \
what they watch needs no recheck now. reply: few short lines, then go on.";

pub fn context(
    source: &str,
    mode: Option<&str>,
    handover: &str,
    topics: &[Topic],
    folder: &Path,
) -> String {
    let mut parts = Vec::new();
    if source == "clear" {
        parts.push(RESUME_WORDS.to_string());
        parts.extend(mode.map(|m| mode_line(m, folder)));
    }
    if !handover.trim().is_empty() {
        parts.push(format!(
            "/settle hand-over (answer maintainer's msg in it first):\n\n{handover}"
        ));
    }
    parts.push(format!("Open topics:\n{}", list(topics)));
    parts.push(format!(
        "Name one: read only {}/<name>.md.",
        folder.display()
    ));
    parts.join("\n\n")
}

fn start(tools: &Path) -> Option<()> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).ok()?;
    let hook: Value = serde_json::from_str(&input).ok()?;
    let source = hook["source"].as_str().unwrap_or("");
    let dev_chat = crate::devchat::DevChat::is(&hook);
    if !dev_chat && std::env::var_os("PRW_RUNNER").is_some_and(|v| v == "1") {
        return Some(());
    }
    let agy = crate::devchat::DevChat::is_agy(&hook);
    if source == "clear" && !dev_chat {
        return Some(());
    }
    if source == "clear" {
        let session = crate::devchat::DevChat::session_id(&hook);
        crate::settle::grant(
            tools,
            session
                .as_ref()
                .map_or("", prw_types::ConversationId::as_str),
        );
    }
    let handover_file = DevHome::of(tools).join(crate::settle::HANDOVER);
    let handover = if dev_chat {
        fs::read_to_string(&handover_file).unwrap_or_default()
    } else {
        String::new()
    };
    let mode = crate::away::Away::here().mode();
    let text = context(
        source,
        mode.as_deref(),
        &handover,
        &open(tools),
        &DevHome::of(tools).join("topics"),
    );
    let out = crate::devchat::DevChat::context_output(agy, "SessionStart", &text);
    println!("{out}");
    if dev_chat {
        if let Err(err) = fs::remove_file(&handover_file) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "topics: could not remove {}: {err}",
                    handover_file.display()
                );
            }
        }
        if source == "clear" {
            crate::settle::clear_started(tools);
        }
    }
    Some(())
}

pub fn main(args: &[String]) -> i32 {
    if let (Some("start"), Some(tools)) = (args.first().map(String::as_str), args.get(1)) {
        start(Path::new(tools));
    } else if let (Some("list"), Some(tools)) = (args.first().map(String::as_str), args.get(1)) {
        println!(
            "{}",
            overview(
                open(Path::new(tools)),
                args.get(2).is_some_and(|a| a == "open")
            )
        );
    } else {
        eprintln!("usage: prw-dev topics start <tools> | list <tools> [open]");
        return 2;
    }
    0
}
