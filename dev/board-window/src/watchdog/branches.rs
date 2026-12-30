use crate::cmds::devhome::DevHome;
use crate::cmds::files::put_unique;
use crate::cmds::releasebuild::TRIAL_BRANCH;
use crate::program::Program;
use crate::ship::cicheck::{OWN_BRANCHES, SHIP_BRANCH, TRAIN_BRANCH};
use crate::ship::world::Real as Ship;
use crate::standing::{Stage, Standing};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const STALE_SECS: i64 = 24 * 3600;
pub const SWEEP_GAP_SECS: i64 = 6 * 3600;
pub const SWEEP_STAMP: &str = ".watchdog-branches";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub committer_ts: i64,
}

pub trait BranchHygieneWorld {
    fn now(&self) -> i64;
    fn last_sweep(&self) -> i64;
    fn mark_swept(&self, at: i64);
    fn local_branches(&self) -> Vec<BranchInfo>;
    fn checked_out_branches(&self) -> BTreeSet<String>;
    fn active_state_branches(&self) -> BTreeSet<String>;
    fn delete_local(&self, branch: &str) -> bool;
    fn remote_branches(&self) -> Vec<BranchInfo>;
    fn delete_remote(&self, branch: &str) -> bool;
    fn say(&self, line: &str);
}

pub fn is_preserved_local(branch: &str) -> bool {
    matches!(branch, "main" | "queue")
}

pub fn is_fixed_remote_slot(branch: &str) -> bool {
    branch == "main"
        || branch == TRAIN_BRANCH
        || branch == SHIP_BRANCH
        || branch == TRIAL_BRANCH
        || OWN_BRANCHES.contains(&branch)
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn current_local_branch(dir: &Path) -> Option<String> {
    git_out(dir, &["symbolic-ref", "-q", "--short", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn parse_worktree_branches(porcelain: &str) -> BTreeSet<String> {
    porcelain
        .lines()
        .filter_map(|line| line.trim().strip_prefix("branch refs/heads/"))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn checked_out_branches_in(repo: &Path) -> BTreeSet<String> {
    git_out(repo, &["worktree", "list", "--porcelain"])
        .map(|text| parse_worktree_branches(&text))
        .unwrap_or_default()
}

pub fn active_branches_in(state: &Path) -> BTreeSet<String> {
    let mut active = BTreeSet::new();
    let Ok(entries) = fs::read_dir(state) else {
        return active;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let is_json = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if name.starts_with("standing-") && is_json {
            if let Some(s) = Standing::read(&path) {
                if s.stage != Stage::Idle {
                    if let Some(branch) = s
                        .tools
                        .as_ref()
                        .map(|t| t.branch.trim())
                        .filter(|b| !b.is_empty())
                    {
                        active.insert(branch.to_string());
                    }
                }
            }
        } else if name.starts_with("flight-") && is_json {
            if let Ok(text) = fs::read_to_string(&path) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if let Some(branch) = v["branch"]
                        .as_str()
                        .map(str::trim)
                        .filter(|b| !b.is_empty())
                    {
                        active.insert(branch.to_string());
                    }
                }
            }
        }
    }
    if let Ok(train) = fs::read_dir(state.join("train")) {
        for entry in train.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                if let Ok(text) = fs::read_to_string(&path) {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        if let Some(branch) = v["branch"]
                            .as_str()
                            .map(str::trim)
                            .filter(|b| !b.is_empty())
                        {
                            active.insert(branch.to_string());
                        }
                    }
                }
            }
        }
    }
    active
}

pub fn delete_local_if_unused(repo: &Path, state: &Path, branch: &str) -> bool {
    let branch = branch.trim();
    if branch.is_empty() || is_preserved_local(branch) {
        return false;
    }
    if checked_out_branches_in(repo).contains(branch) || active_branches_in(state).contains(branch)
    {
        return false;
    }
    git_out(repo, &["branch", "-q", "-D", branch]).is_some()
}

pub fn parse_for_each_ref(text: &str) -> Vec<BranchInfo> {
    text.lines()
        .filter_map(|line| {
            let (name, ts) = line.split_once('\t')?;
            let name = name.trim();
            let committer_ts = ts.trim().parse::<i64>().ok()?;
            (!name.is_empty()).then(|| BranchInfo {
                name: name.to_string(),
                committer_ts,
            })
        })
        .collect()
}

pub fn parse_ls_remote_heads(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (sha, refname) = line.split_once('\t')?;
            let branch = refname.trim().strip_prefix("refs/heads/")?;
            let sha = sha.trim();
            (!sha.is_empty() && !branch.is_empty()).then(|| (sha.to_string(), branch.to_string()))
        })
        .collect()
}

pub struct BranchHygiene;

impl BranchHygiene {
    pub fn sweep_local(w: &dyn BranchHygieneWorld) -> usize {
        let now = w.now();
        let checked_out = w.checked_out_branches();
        let active = w.active_state_branches();
        let mut deleted = 0usize;
        for b in w.local_branches() {
            if is_preserved_local(&b.name)
                || checked_out.contains(&b.name)
                || active.contains(&b.name)
                || now.saturating_sub(b.committer_ts) <= STALE_SECS
            {
                continue;
            }
            if w.delete_local(&b.name) {
                deleted += 1;
            }
        }
        if deleted > 0 {
            let noun = if deleted == 1 { "branch" } else { "branches" };
            w.say(&format!("watchdog: pruned {deleted} stale local {noun}"));
        }
        deleted
    }

    pub fn sweep_remote(w: &dyn BranchHygieneWorld) -> usize {
        let now = w.now();
        let active = w.active_state_branches();
        let mut deleted = 0usize;
        for b in w.remote_branches() {
            if b.name.starts_with("refs/tags/")
                || is_fixed_remote_slot(&b.name)
                || active.contains(&b.name)
                || now.saturating_sub(b.committer_ts) <= STALE_SECS
            {
                continue;
            }
            if w.delete_remote(&b.name) {
                w.say(&format!("watchdog: pruned stale origin branch {}", b.name));
                deleted += 1;
            }
        }
        deleted
    }

    pub fn tick(w: &dyn BranchHygieneWorld) -> (usize, usize) {
        let now = w.now();
        if now.saturating_sub(w.last_sweep()) < SWEEP_GAP_SECS {
            return (0, 0);
        }
        w.mark_swept(now);
        (Self::sweep_local(w), Self::sweep_remote(w))
    }

    pub fn run_all(tools: &Path) {
        let app = Program::repo_of(tools);
        let dev = Program::dev_repo_of(tools);
        let now = jiff::Timestamp::now().as_second();
        let stamp_path = DevHome::of(tools).join("state").join(SWEEP_STAMP);
        let last = fs::read_to_string(&stamp_path)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if now.saturating_sub(last) < SWEEP_GAP_SECS {
            return;
        }
        if let Err(err) = put_unique(&stamp_path, &format!("{now}\n")) {
            Ship::line_out(
                tools,
                "",
                &format!("watchdog: could not write {}: {err}", stamp_path.display()),
                true,
            );
        }
        let app_world = RealBranchHygiene::at(tools, &app);
        Self::sweep_local(&app_world);
        Self::sweep_remote(&app_world);
        if dev != app && dev.join(".git").exists() {
            let dev_world = RealBranchHygiene::at(tools, &dev);
            Self::sweep_local(&dev_world);
            Self::sweep_remote(&dev_world);
        }
    }
}

pub struct RealBranchHygiene {
    tools: PathBuf,
    repo: PathBuf,
    state: PathBuf,
}

impl RealBranchHygiene {
    pub fn at(tools: &Path, repo: &Path) -> Self {
        Self {
            tools: tools.to_path_buf(),
            repo: repo.to_path_buf(),
            state: DevHome::of(tools).join("state"),
        }
    }

    fn stamp_path(&self) -> PathBuf {
        self.state.join(SWEEP_STAMP)
    }

    fn commit_ts(&self, sha: &str) -> Option<i64> {
        git_out(&self.repo, &["log", "-1", "--format=%ct", sha])
            .and_then(|s| s.trim().parse::<i64>().ok())
    }
}

impl BranchHygieneWorld for RealBranchHygiene {
    fn now(&self) -> i64 {
        jiff::Timestamp::now().as_second()
    }

    fn last_sweep(&self) -> i64 {
        fs::read_to_string(self.stamp_path())
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok())
            .unwrap_or(0)
    }

    fn mark_swept(&self, at: i64) {
        let path = self.stamp_path();
        if let Err(err) = put_unique(&path, &format!("{at}\n")) {
            self.say(&format!(
                "watchdog: could not write {}: {err}",
                path.display()
            ));
        }
    }

    fn local_branches(&self) -> Vec<BranchInfo> {
        git_out(
            &self.repo,
            &[
                "for-each-ref",
                "--format=%(refname:short)\t%(committerdate:unix)",
                "refs/heads/",
            ],
        )
        .map(|text| parse_for_each_ref(&text))
        .unwrap_or_default()
    }

    fn checked_out_branches(&self) -> BTreeSet<String> {
        checked_out_branches_in(&self.repo)
    }

    fn active_state_branches(&self) -> BTreeSet<String> {
        active_branches_in(&self.state)
    }

    fn delete_local(&self, branch: &str) -> bool {
        delete_local_if_unused(&self.repo, &self.state, branch)
    }

    fn remote_branches(&self) -> Vec<BranchInfo> {
        if git_out(&self.repo, &["fetch", "-q", "--prune", "origin"]).is_none() {
            eprintln!("branches: could not fetch origin");
        }
        let Some(listed) = git_out(&self.repo, &["ls-remote", "--heads", "origin"]) else {
            return Vec::new();
        };
        let now = self.now();
        parse_ls_remote_heads(&listed)
            .into_iter()
            .map(|(sha, name)| {
                let committer_ts = self.commit_ts(&sha).unwrap_or(now);
                BranchInfo { name, committer_ts }
            })
            .collect()
    }

    fn delete_remote(&self, branch: &str) -> bool {
        if is_fixed_remote_slot(branch) || branch.starts_with("refs/tags/") {
            return false;
        }
        git_out(&self.repo, &["push", "-q", "origin", "--delete", branch]).is_some()
    }

    fn say(&self, line: &str) {
        Ship::line_out(&self.tools, "", line, true);
    }
}
