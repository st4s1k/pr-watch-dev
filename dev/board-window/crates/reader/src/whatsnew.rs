use crate::cmds::devhome::DevHome;
use crate::reader::parts::part_said;
use crate::reader::procs::Proc;
use crate::stamp::Stamp;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

const FILE: &str = "state/.board-built";
const KEPT: usize = 50;
const RECENT_SHOWN: usize = 8;

pub static PARTS: LazyLock<&'static Regex> =
    LazyLock::new(|| lazy_regex::regex!(r"^Parts? (\d+)(?: (?:and|to) (\d+))? of (\d+)\."));

pub struct News {
    pub key: String,
    pub titles: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub sha: String,
    #[serde(default)]
    pub at: Option<i64>,
    #[serde(default)]
    pub titles: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardUpdate {
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub built_at: Option<i64>,
    #[serde(default)]
    pub ahead: Vec<String>,
    #[serde(default)]
    pub updating: bool,
    #[serde(default)]
    pub binary_newer: bool,
    #[serde(default)]
    pub recent: Vec<Start>,
}

impl BoardUpdate {
    pub fn short_sha(sha: &str) -> String {
        sha.trim().chars().take(7).collect()
    }

    pub fn short(&self) -> String {
        Self::short_sha(&self.sha)
    }

    pub fn needs_attention(&self) -> bool {
        self.updating || self.binary_newer || !self.ahead.is_empty()
    }

    pub fn chip_label(&self) -> String {
        if self.updating {
            "Updating…".to_string()
        } else if self.binary_newer {
            "Restart to update".to_string()
        } else if !self.ahead.is_empty() {
            format!("Update · +{}", self.ahead.len())
        } else {
            self.short()
        }
    }
}

pub fn is_updating(procs: &[Proc]) -> bool {
    procs.iter().any(|p| {
        p.command.contains("prw-dev")
            && (p.command.contains("live-after")
                || (p.command.contains("setup") && p.command.contains("board")))
    })
}

fn binary_mtime(path: &Path) -> Option<i64> {
    let secs = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    i64::try_from(secs).ok()
}

fn existing_refs(dir: &Path) -> Vec<&'static str> {
    ["origin/main", "main"]
        .into_iter()
        .filter(|name| {
            Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["rev-parse", "--verify", "--quiet", name])
                .env("GIT_OPTIONAL_LOCKS", "0")
                .output()
                .is_ok_and(|o| o.status.success())
        })
        .collect()
}

fn ahead_commits(tools: &Path, built: &str) -> Vec<String> {
    let dir = tools.join("board-window");
    if built.is_empty() || !dir.exists() {
        return vec![];
    }
    let refs = existing_refs(&dir);
    if refs.is_empty() {
        return vec![];
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(&dir)
        .args(["log", "--format=%x00%s%n%b", &format!("^{built}")])
        .args(&refs)
        .arg("--")
        .args(Stamp::window_from())
        .env("GIT_OPTIONAL_LOCKS", "0");
    let Some(out) = cmd.output().ok().filter(|o| o.status.success()) else {
        return vec![];
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let commits: Vec<(&str, &str)> = text
        .split('\0')
        .skip(1)
        .map(|c| c.split_once('\n').unwrap_or((c, "")))
        .map(|(subject, body)| (subject.trim(), body))
        .filter(|(subject, _)| !subject.is_empty())
        .collect();
    join(&commits)
}

pub fn status(
    tools: &Path,
    built: Option<&str>,
    procs: &[Proc],
    binary: Option<&Path>,
) -> BoardUpdate {
    let all = starts(tools);
    let raw_sha = built.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");
    let sha = BoardUpdate::short_sha(raw_sha);
    let recorded_at = (!raw_sha.is_empty())
        .then(|| {
            all.iter()
                .rev()
                .find(|s| {
                    s.sha == raw_sha || s.sha.starts_with(raw_sha) || raw_sha.starts_with(&s.sha)
                })
                .and_then(|s| s.at)
        })
        .flatten();
    let bin_at = binary.and_then(binary_mtime);
    let built_at = recorded_at.or(bin_at);
    let binary_newer = recorded_at
        .zip(bin_at)
        .is_some_and(|(rec, bin)| bin > rec + 5);
    let ahead = ahead_commits(tools, raw_sha);
    let updating = is_updating(procs);
    let recent = all.into_iter().rev().take(RECENT_SHOWN).collect();
    BoardUpdate {
        sha,
        built_at,
        ahead,
        updating,
        binary_newer,
        recent,
    }
}

pub fn starts(tools: &Path) -> Vec<Start> {
    let text = std::fs::read_to_string(DevHome::of(tools).join(FILE)).unwrap_or_default();
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            serde_json::from_str(l).unwrap_or_else(|_| Start {
                sha: l.to_string(),
                at: None,
                titles: vec![],
            })
        })
        .collect()
}

pub fn join(commits: &[(&str, &str)]) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let mut done: Vec<String> = vec![];
    let head = |t: &str| part_said(t).map_or_else(|| t.to_string(), |(head, _, _)| head);
    for (subject, _) in commits {
        let title = head(subject);
        if done.contains(&title) {
            continue;
        }
        done.push(title.clone());
        let same: Vec<(&str, &str)> = commits
            .iter()
            .filter(|(t, _)| head(t) == title)
            .copied()
            .collect();
        let parts: Vec<_> = same
            .iter()
            .filter_map(|(_, b)| PARTS.captures(b.trim_start()))
            .collect();
        let num =
            |c: &regex::Captures, i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
        lines.push(match same.len() {
            1 => subject.to_string(),
            n if parts.len() == n => {
                let lo = parts.iter().filter_map(|c| num(c, 1)).min().unwrap_or(0);
                let hi = parts
                    .iter()
                    .filter_map(|c| num(c, 2).or(num(c, 1)))
                    .max()
                    .unwrap_or(lo);
                let of = num(&parts[0], 3).unwrap_or(0);
                if lo == hi {
                    format!("{title} (part {lo} of {of})")
                } else {
                    format!("{title} (parts {lo} to {hi} of {of})")
                }
            }
            n => format!("{title} ×{n}"),
        });
    }
    lines
}

fn titles(tools: &Path, before: &str, built: &str) -> Vec<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(tools.join("board-window"))
        .args([
            "log",
            "--format=%x00%s%n%b",
            &format!("{before}..{built}"),
            "--",
        ])
        .args(Stamp::window_from())
        .output()
        .ok()
        .filter(|o| o.status.success());
    let Some(out) = out else { return vec![] };
    let text = String::from_utf8_lossy(&out.stdout);
    let commits: Vec<(&str, &str)> = text
        .split('\0')
        .skip(1)
        .map(|c| c.split_once('\n').unwrap_or((c, "")))
        .map(|(subject, body)| (subject.trim(), body))
        .filter(|(subject, _)| !subject.is_empty())
        .collect();
    join(&commits)
}

pub fn read(tools: &Path, built: Option<&str>) -> Option<News> {
    let built = built?;
    let mut all = starts(tools);
    let before = all.last().map(|s| s.sha.clone());
    if before.as_deref() == Some(built) {
        return None;
    }
    let titles = before
        .as_deref()
        .map(|b| titles(tools, b, built))
        .unwrap_or_default();
    all.push(Start {
        sha: built.to_string(),
        at: Some(jiff::Timestamp::now().as_second()),
        titles: titles.clone(),
    });
    let from = all.len().saturating_sub(KEPT);
    let text: String = all[from..]
        .iter()
        .filter_map(|s| serde_json::to_string(s).ok())
        .map(|l| l + "\n")
        .collect();
    let state_dir = DevHome::of(tools).join("state");
    if let Err(err) = std::fs::create_dir_all(&state_dir) {
        eprintln!("whatsnew: could not create {}: {err}", state_dir.display());
    }
    let path = DevHome::of(tools).join(FILE);
    if let Err(err) = std::fs::write(&path, text) {
        eprintln!("whatsnew: could not write {}: {err}", path.display());
    }
    before?;
    (!titles.is_empty()).then(|| News {
        key: format!("built:{built}"),
        titles,
    })
}

pub fn head(n: usize) -> String {
    format!(
        "Devboard updated: {n} {}",
        if n == 1 { "change" } else { "changes" }
    )
}
