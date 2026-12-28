use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const PROGRAM: &str = "board-window/target/release/prw-dev";
pub const UTILITY: &str = "/usr/sbin/taskpolicy -c utility caffeinate -i";

pub struct Program;

impl Program {
    pub fn of(tools: &Path) -> PathBuf {
        tools.join(PROGRAM)
    }

    pub fn run_line(tools: &Path) -> String {
        format!("{} run", Self::of(tools).display())
    }

    pub fn utility_line(tools: &Path) -> String {
        format!("{UTILITY} {}", Self::run_line(tools))
    }

    pub fn utility_argv(tools: &Path, args: &[&str]) -> Vec<String> {
        let mut argv: Vec<String> = UTILITY.split_whitespace().map(String::from).collect();
        argv.push(Self::of(tools).display().to_string());
        argv.push("run".to_string());
        argv.extend(args.iter().map(|a| (*a).to_string()));
        argv
    }

    pub fn part(tools: &Path) -> Command {
        let mut part = Command::new(Self::of(tools));
        part.arg("run").env("PR_WATCH_TOOLS", tools);
        part
    }

    pub fn cargo() -> PathBuf {
        std::env::var_os("CARGO_HOME")
            .filter(|dir| !dir.is_empty())
            .map_or_else(
                || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cargo"),
                PathBuf::from,
            )
            .join("bin/cargo")
    }

    pub fn cargo_of_env() -> PathBuf {
        std::env::var_os("CARGO")
            .filter(|path| !path.is_empty())
            .map_or_else(Self::cargo, PathBuf::from)
    }

    pub fn cargo_run(tools: &Path) -> Command {
        let mut part = Command::new(Self::cargo());
        part.args(["run", "-q", "--release", "--manifest-path"])
            .arg(tools.join("board-window/Cargo.toml"))
            .args(["--bin", "prw-dev", "--", "run"]);
        part
    }

    pub fn check_line(dev: &str, parts: &str) -> String {
        format!(
            "$HOME/.cargo/bin/cargo run -q --release --manifest-path {dev}board-window/Cargo.toml \
             --bin prw-dev -- run check --no-update {parts}"
        )
    }

    pub fn tools_of(exe: &Path) -> Option<PathBuf> {
        let real = fs::canonicalize(exe).ok()?;
        let tools = real.ancestors().nth(4)?;
        tools
            .join("board-window/Cargo.toml")
            .is_file()
            .then(|| tools.to_path_buf())
    }

    pub fn main_checkout(at: &Path) -> Option<PathBuf> {
        let out = Command::new("git")
            .arg("-C")
            .arg(at)
            .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let common = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if common.is_empty() {
            return None;
        }
        Path::new(&common).parent().map(Path::to_path_buf)
    }

    pub fn repo_of(tools: &Path) -> PathBuf {
        Self::repo_of_opt(tools).unwrap_or_else(|| tools.to_path_buf())
    }

    pub fn dev_repo_of(tools: &Path) -> PathBuf {
        if let Some(parent) = tools.parent() {
            if parent.join(".git").exists() {
                return parent.to_path_buf();
            }
        }
        Self::repo_of(tools)
    }

    pub fn repo_for_lane(tools: &Path, lane: &str) -> PathBuf {
        if crate::ship::lane::Lane::state_of(lane) == "tools" {
            Self::dev_repo_of(tools)
        } else {
            Self::repo_of(tools)
        }
    }

    pub fn repo_of_opt(tools: &Path) -> Option<PathBuf> {
        if let Some(env) = std::env::var_os("PR_WATCH_REPO").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(env));
        }
        let parent = tools.parent()?;
        if Self::is_app_repo(parent) {
            return Some(parent.to_path_buf());
        }
        if let Some(sibling) = parent.parent().map(|up| up.join("pr-watch")) {
            if Self::is_app_repo(&sibling) {
                return Some(sibling);
            }
        }
        Some(parent.to_path_buf())
    }

    pub fn shared_app_repo(tools: &Path) -> Option<PathBuf> {
        Self::repo_of_opt(tools).filter(|repo| Self::is_app_repo(repo))
    }

    pub fn is_app_repo(dir: &Path) -> bool {
        dir.join("Cargo.toml").is_file() && dir.join("crates").is_dir()
    }
}
