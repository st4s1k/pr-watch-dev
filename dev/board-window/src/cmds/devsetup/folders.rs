use super::Setup;
use crate::cmds::devhome::DevHome;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const FOLDERS: [&str; 15] = [
    "dev",
    "bugs",
    "testfix",
    "refactor",
    "fix",
    "bugfix",
    "testfix-fix",
    "refactor-fix",
    "tools-fix",
    "park",
    "park-bugs",
    "park-testfix",
    "release",
    "ship",
    "test",
];

const MAX_RULE_BYTES: u64 = 4600;

pub struct Folders;

impl Folders {
    fn noindex(s: &Setup) -> bool {
        let real = PathBuf::from(format!("{}.noindex", s.work.display()));
        if s.work.is_symlink() {
            let target = fs::read_link(&s.work).unwrap_or_default();
            if target != real && target != crate::buildsdisk::BuildsDisk::here().work_root() {
                s.say(format!(
                    "pr-watch-work: a link elsewhere ({}): left as it is",
                    target.display()
                ));
            }
            return true;
        }
        if s.work.is_dir() {
            if real.exists() {
                s.say(format!(
                    "pr-watch-work: {} is there too: left as it is, merge them by hand",
                    real.display()
                ));
                return false;
            }
            if !DevHome::of(&s.t).join("state/STOPPED").exists()
                && DevHome::of(&s.t).join("state/queue.log").exists()
            {
                s.say(
                    "pr-watch-work: moves at the next prw-dev run setup with the runners stopped",
                );
                return false;
            }
            if fs::rename(&s.work, &real).is_err() {
                s.say("pr-watch-work: the move failed");
                return false;
            }
            if let Err(err) = symlink(&real, &s.work) {
                eprintln!("devsetup: could not symlink {}: {err}", s.work.display());
            }
            let mut folders: Vec<PathBuf> = fs::read_dir(&real)
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            folders.sort();
            for wt in folders
                .iter()
                .filter(|p| p.is_dir() && p.join(".git").exists())
            {
                Setup::quiet(
                    Command::new("git")
                        .arg("-C")
                        .arg(&s.repo)
                        .args(["worktree", "repair"])
                        .arg(wt),
                );
            }
            s.say(format!(
                "pr-watch-work: moved to {}, with a link in its place",
                real.display()
            ));
            return true;
        }
        if fs::create_dir_all(&real).is_ok() && symlink(&real, &s.work).is_ok() {
            s.say(format!(
                "pr-watch-work: made in {}, with a link",
                real.display()
            ));
            return true;
        }
        false
    }

    fn filled(dir: &Path) -> bool {
        !dir.is_dir() || fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
    }

    pub fn work(s: &mut Setup) {
        println!("Work folders, in {}", s.work.display());
        if !Self::noindex(s) {
            return;
        }
        if Setup::git_signed(&s.t, &s.repo, &["fetch", "-q", "origin"]).is_none() {
            s.say("no fetch from origin (offline?): the folders start at the origin/main this clone has");
        }
        for name in FOLDERS {
            let dir = s.work.join(name);
            if dir.join(".git").exists() {
                s.say(format!("{name}: there"));
            } else if dir.exists() && Self::filled(&dir) {
                s.say(format!(
                    "{name}: a folder that is no worktree is in the way: left as it is"
                ));
            } else {
                if let Err(err) = fs::create_dir_all(&s.work) {
                    eprintln!("devsetup: could not create {}: {err}", s.work.display());
                }
                if Setup::quiet(
                    Command::new("git")
                        .arg("-C")
                        .arg(&s.repo)
                        .args(["worktree", "add", "-q", "--detach"])
                        .arg(&dir)
                        .arg("origin/main"),
                ) {
                    s.say(format!("{name}: made"));
                } else {
                    s.say(format!("{name}: not made (git worktree add failed); the runner makes it when it first needs it"));
                }
            }
        }
        if crate::queue::Queue::at(&s.t).branch.ensure() {
            s.say("the queue folder: the worktree of branch queue");
        } else {
            s.say("the queue folder: not made (git could not; see state/queue.log); the runner makes it when it first needs it");
        }
    }

    pub fn state(s: &mut Setup) {
        println!("Runner state, in {}/state", DevHome::of(&s.t).display());
        let state = DevHome::of(&s.t).join("state");
        if let Err(err) = fs::create_dir_all(&state) {
            eprintln!("devsetup: could not create {}: {err}", state.display());
        }
        for name in ["gate.json", "sessions.json"] {
            let file = DevHome::of(&s.t).join("state").join(name);
            if file.exists() {
                s.say(format!("{name}: there"));
            } else {
                if let Err(err) = fs::copy(s.t.join("defaults").join(name), &file) {
                    eprintln!("devsetup: could not copy {name}: {err}");
                }
                s.say(format!("{name}: the default"));
            }
        }
        let stopped = DevHome::of(&s.t).join("state/STOPPED");
        if !s.ran_before && !stopped.exists() {
            let now = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S").to_string();
            if let Err(err) = fs::write(&stopped, format!("{now} after\nended {now}\n")) {
                eprintln!("devsetup: could not write {}: {err}", stopped.display());
            }
            s.say(
                "STOPPED: this Mac's runner waits for Start on the dev board (prw-dev run start)",
            );
        }
    }

    pub fn memory(s: &mut Setup) {
        let Some(folder) = prw_core::cli::Cli::Claude.provider().memory_folder(&s.repo) else {
            return;
        };
        println!("Memory notes, {}", folder.display());
        let mine = s.t.join("memory");
        if folder.is_symlink() && fs::read_link(&folder).is_ok_and(|l| l == mine) {
            s.say(format!("-> {}", mine.display()));
        } else if folder.exists() && !folder.is_symlink() {
            s.say("a folder of its own with notes: left as it is (the cutover moves this Mac's)");
        } else {
            let parent = folder.parent().unwrap_or(&folder);
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("devsetup: could not create {}: {err}", parent.display());
            }
            if let Err(err) = fs::remove_file(&folder) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("devsetup: could not remove {}: {err}", folder.display());
                }
            }
            if symlink(&mine, &folder).is_ok() {
                s.say(format!("-> {}", mine.display()));
            }
        }
    }

    pub fn user_rules(s: &mut Setup) {
        let home = Setup::home();
        let queue = DevHome::mac_for(&home).join("queue");
        println!("User rules, {}", home.join(".claude").display());
        for line in Self::user_rules_at(&s.t, &home, &queue) {
            s.say(line);
        }
    }

    pub fn user_rules_at(tools: &Path, home: &Path, queue: &Path) -> Vec<String> {
        let mut lines = Vec::new();
        let claude = home.join(".claude");
        let rules_target = queue.join("user-rules");
        Self::link_entry(
            "rules",
            &claude.join("rules"),
            &rules_target,
            false,
            &mut lines,
        );
        Self::link_entry(
            "CLAUDE.md",
            &claude.join("CLAUDE.md"),
            &queue.join("user-claude.md"),
            true,
            &mut lines,
        );
        Self::check_user_rules(tools, &rules_target, &mut lines);
        lines
    }

    fn link_entry(
        label: &str,
        link: &Path,
        target: &Path,
        replace_if_same: bool,
        lines: &mut Vec<String>,
    ) {
        if link.is_symlink() && fs::read_link(link).is_ok_and(|to| to == target) {
            lines.push(format!("{label}: -> {}", target.display()));
            return;
        }
        if link.symlink_metadata().is_ok() && !link.is_symlink() {
            let same = replace_if_same
                && matches!(
                    (fs::read(link), fs::read(target)),
                    (Ok(local), Ok(shared)) if local == shared
                );
            if !same {
                let why = if replace_if_same {
                    format!("differs from {}", target.display())
                } else {
                    "is a folder of its own".to_string()
                };
                lines.push(format!("{label}: {} {why}: left as it is", link.display()));
                return;
            }
            if fs::remove_file(link).is_err() {
                lines.push(format!(
                    "{label}: {} could not be replaced: left as it is",
                    link.display()
                ));
                return;
            }
        } else {
            let parent = link.parent().unwrap_or(link);
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("devsetup: could not create {}: {err}", parent.display());
            }
            if let Err(err) = fs::remove_file(link) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("devsetup: could not remove {}: {err}", link.display());
                }
            }
        }
        match symlink(target, link) {
            Ok(()) => lines.push(format!("{label}: -> {}", target.display())),
            Err(why) => lines.push(format!("{label}: not linked: {why}")),
        }
    }

    fn check_user_rules(tools: &Path, rules_dir: &Path, lines: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(rules_dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"))
            .collect();
        files.sort();
        let memory = tools.join("memory");
        for path in files {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Ok(meta) = fs::metadata(&path) {
                if meta.len() > MAX_RULE_BYTES {
                    lines.push(format!(
                        "rule {name}: {} bytes (over {MAX_RULE_BYTES})",
                        meta.len()
                    ));
                }
            }
            if let Ok(text) = fs::read_to_string(&path) {
                for note in Self::rule_sources(&text) {
                    if !memory.join(format!("{note}.md")).is_file() {
                        lines.push(format!("rule {name}: missing note dev/memory/{note}.md"));
                    }
                }
            }
        }
    }

    fn rule_sources(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("Sources:") else {
                continue;
            };
            let rest = rest.trim();
            let rest = rest.strip_prefix("dev/memory:").unwrap_or(rest);
            let mut flat = String::with_capacity(rest.len());
            let mut depth: u32 = 0;
            for ch in rest.chars() {
                match ch {
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    _ if depth == 0 => flat.push(ch),
                    _ => {}
                }
            }
            for part in flat.split(',') {
                let name = part.trim().trim_end_matches(".md");
                if !name.is_empty() {
                    out.push(name.to_string());
                }
            }
        }
        out
    }
}
