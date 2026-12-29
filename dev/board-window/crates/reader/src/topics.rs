use crate::cmds::devhome::DevHome;
use crate::cmds::digadd::DigAdd;
use crate::loops::digs::Dig;
use crate::reader::items::Priority;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TopicBucket {
    NeedsYou,
    Open,
}

impl TopicBucket {
    pub const ALL: [TopicBucket; 2] = [TopicBucket::NeedsYou, TopicBucket::Open];

    pub fn of(state: &str) -> Option<Self> {
        match state_word(state) {
            "asking" => Some(Self::NeedsYou),
            "open" => Some(Self::Open),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Open => "Open",
        }
    }

    pub fn key_word(self) -> &'static str {
        match self {
            Self::NeedsYou => "asking",
            Self::Open => "open",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    pub stem: String,
    pub name: String,
    pub line: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<String>,
}

impl Topic {
    pub fn bucket(&self) -> Option<TopicBucket> {
        TopicBucket::of(&self.state)
    }

    pub fn level(&self) -> Option<Priority> {
        let rest = self.state[state_word(&self.state).len()..].strip_prefix(", ")?;
        let word: String = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
        if word == "VIP" {
            return Some(Priority::High);
        }
        Priority::of_word(&word)
    }

    pub fn rank(&self) -> Priority {
        self.level()
            .filter(|_| self.bucket().is_some())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TopicScan {
    pub topics: Vec<Topic>,
    pub bad: Vec<String>,
}

pub fn grouped(topics: Vec<Topic>) -> Vec<(TopicBucket, Vec<Topic>)> {
    let mut needs_you = Vec::new();
    let mut open_bucket = Vec::new();
    for topic in topics {
        match topic.bucket() {
            Some(TopicBucket::NeedsYou) => needs_you.push(topic),
            Some(TopicBucket::Open) => open_bucket.push(topic),
            None => {}
        }
    }
    let mut groups = Vec::new();
    for (bucket, mut items) in [
        (TopicBucket::NeedsYou, needs_you),
        (TopicBucket::Open, open_bucket),
    ] {
        if items.is_empty() {
            continue;
        }
        items.sort_by(|a, b| {
            Reverse(a.rank())
                .cmp(&Reverse(b.rank()))
                .then_with(|| a.name.cmp(&b.name))
        });
        groups.push((bucket, items));
    }
    groups
}

const NOT_TOPICS: [&str; 2] = ["away", "handover-agy"];

fn is_atx_heading(l: &str) -> bool {
    let hashes = l.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes) && l[hashes..].chars().next().is_none_or(char::is_whitespace)
}

pub fn parse(stem: &str, text: &str) -> Topic {
    let (mut name, mut line, mut state) = (stem.to_string(), String::new(), String::new());
    let mut tracks = Vec::new();
    let mut named = false;
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(n) = l.strip_prefix("# ").filter(|_| !named) {
            name = n.trim().to_string();
            named = true;
        } else if let Some(at) = l.find("State:").filter(|_| state.is_empty()) {
            let s = &l[at + 6..];
            state = s.split(". Opened").next().unwrap_or(s).trim().to_string();
            if line.is_empty() && at > 0 {
                line = l[..at].trim().to_string();
            }
        } else if let Some(rest) = l.strip_prefix("Tracks:") {
            tracks.extend(
                rest.split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            );
        } else if line.is_empty() && l != DigAdd::MARK && !is_atx_heading(l) {
            line = l.to_string();
        }
    }
    let bare = |s: String| s.replace("**", "");
    Topic {
        stem: stem.to_string(),
        name: bare(name),
        line: bare(line),
        state,
        picture: crate::queue::pictures::first_written(text),
        tracks,
    }
}

pub fn queue_root(tools: &Path) -> PathBuf {
    DevHome::of(tools).join(crate::queue::BRANCH)
}

fn has_active_dig(queue: &Path, stem: &str) -> bool {
    let Ok(text) = fs::read_to_string(Dig::file(queue, stem)) else {
        return false;
    };
    serde_json::from_str::<Dig>(&text).is_ok_and(|d| d.state != Dig::PARKED)
}

pub fn item_is_active(queue: &Path, id: &str) -> bool {
    let id = id.trim_end_matches(".json");
    if id.is_empty() {
        return false;
    }
    crate::reader::items::lanes().any(|(lane, _)| {
        queue.join(lane).join(format!("{id}.json")).is_file()
            || queue
                .join("parked")
                .join(lane)
                .join(format!("{id}.json"))
                .is_file()
    })
}

pub fn has_active_owner(queue: &Path, topic: &Topic) -> bool {
    has_active_dig(queue, &topic.stem) || topic.tracks.iter().any(|id| item_is_active(queue, id))
}

pub fn all(tools: &Path) -> Vec<Topic> {
    let mut files: Vec<PathBuf> = fs::read_dir(DevHome::of(tools).join("topics"))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"));
    files.retain(|p| {
        !p.file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| NOT_TOPICS.contains(&s))
    });
    files.sort();
    let mut topics: Vec<Topic> = files
        .iter()
        .filter_map(|p| {
            Some(parse(
                p.file_stem()?.to_str()?,
                &fs::read_to_string(p).ok()?,
            ))
        })
        .collect();
    topics.sort_by_key(|t| Reverse(t.rank()));
    topics
}

pub fn scan(tools: &Path) -> TopicScan {
    let mut scan = TopicScan::default();
    let queue = queue_root(tools);
    for topic in all(tools) {
        match topic.bucket() {
            Some(TopicBucket::NeedsYou) => scan.topics.push(topic),
            Some(TopicBucket::Open) => {
                if !has_active_owner(&queue, &topic) {
                    scan.bad.push(format!(
                        "Topic {}.md: open topic has no active dig or tracked item",
                        topic.stem
                    ));
                }
                scan.topics.push(topic);
            }
            None if topic.state.is_empty() => {
                scan.bad.push(format!(
                    "Topic {}.md: missing State line (expected \"State: asking\" or \"State: open\")",
                    topic.stem
                ));
            }
            None => {
                scan.bad.push(format!(
                    "Topic {}.md: unrecognized state \"{}\" (expected \"asking\" or \"open\")",
                    topic.stem,
                    state_word(&topic.state)
                ));
            }
        }
    }
    scan
}

pub fn open(tools: &Path) -> Vec<Topic> {
    scan(tools).topics
}

pub fn invalid_states(tools: &Path) -> Vec<String> {
    scan(tools).bad
}

pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug != "."
        && slug != ".."
        && !slug.contains("..")
        && !slug.contains('/')
        && !slug.contains('\\')
        && !slug.contains('\0')
}

pub fn read(tools: &Path, name: &str) -> Option<Topic> {
    if !valid_slug(name) {
        return None;
    }
    let path = DevHome::of(tools).join("topics").join(format!("{name}.md"));
    Some(parse(name, &fs::read_to_string(path).ok()?))
}

pub fn state_word(state: &str) -> &str {
    state
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .next()
        .unwrap_or(state)
}

pub fn mode_line(mode: &str, topics: &Path) -> String {
    if mode == "auto" {
        return "Dev mode: auto. Decide every reversible choice alone (state pick, reason, downside, then act); ask no quiz and no open question. Stop only on destructive actions or settled DECISIONS reversals. Do not write away.md.".to_string();
    }
    let topics = topics.display();
    format!("Dev mode: {mode}. Decide every reversible choice alone (state pick, reason, downside, then act); ask no quiz and no open prose question. notes → {topics}/away.md. blocker → new topic in {topics}/, raised when mode back to normal; no push.")
}

const RECAP_LINE: &str =
    "Dev mode: back to normal → recap away notes in `~/.pr-watch-dev/topics/away.md`.";

pub fn mode_note(now: Option<&str>, told: Option<&str>, topics: &Path) -> Option<String> {
    match (now, told) {
        (Some(mode), _) => Some(mode_line(mode, topics)),
        (None, Some(was)) if was != "auto" => Some(RECAP_LINE.to_string()),
        (None, _) => None,
    }
}
