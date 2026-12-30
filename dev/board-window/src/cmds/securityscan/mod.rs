pub mod audit;
pub mod mechanical;
pub mod state;

use super::files::put_unique;
use super::limited;
use super::optimizer::existing_ids_in;
use super::queueadd;
use crate::cmds::devhome::DevHome;
use crate::control::holds::Holds;
use crate::control::SessionHost;
use crate::program::Program;
use crate::queue::priority::Priorities;
use crate::queue::ran::Ran;
use crate::reader::holds::pause_id;
use crate::reader::items::Priority;
use crate::session::cmd::SessionCmd;
use crate::session::flags::Flags;
use crate::session::{End, Opts};
use crate::ship::release::ShipRelease as _;
use crate::ship::shipenv::ShipEnv;
use crate::ship::world::Real as Ship;
use crate::topics;
use crate::watchdog::alerts::FILE as ALERTS_FILE;
use crate::watchdog::daily::{SECURITY, SECURITY_TRIED};
use crate::Error;
use audit::{MechanicalInput, ScanRepo, SecurityEngine, SecurityWorld};
use jiff::{Timestamp, Zoned};
use mechanical::{MechanicalReport, MechanicalTool, ScanPlan, ToolRun};
use state::{write_state, SecurityState, SECURITY_FILE};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const TOOL_LIMIT: Duration = Duration::from_secs(120);

pub struct RealTool;

pub fn augmented_path(
    existing: Option<&OsStr>,
    cargo_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> OsString {
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    let cargo_bin = cargo_home
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cargo"))
        })
        .map(|base| base.join("bin"));
    if let Some(bin) = cargo_bin {
        if !dirs.iter().any(|d| d == &bin) {
            dirs.push(bin);
        }
    }
    if let Some(raw) = existing {
        for dir in std::env::split_paths(raw) {
            if !dir.as_os_str().is_empty() && !dirs.iter().any(|d| d == &dir) {
                dirs.push(dir);
            }
        }
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| existing.unwrap_or_default().to_os_string())
}

fn tool_path() -> OsString {
    augmented_path(
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("CARGO_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

pub fn resolve_program_in(program: &str, path: &OsStr) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

pub fn program_exists_in(program: &str, path: &OsStr) -> bool {
    resolve_program_in(program, path).is_some()
}

pub fn parse_sha40(ran: &Ran) -> String {
    if !ran.ok() {
        return String::new();
    }
    let sha = ran.stdout.trim();
    if mechanical::is_sha40(sha) {
        sha.to_string()
    } else {
        String::new()
    }
}

impl MechanicalTool for RealTool {
    fn run_tool(&mut self, program: &str, args: &[&str], cwd: &Path) -> ToolRun {
        let path = tool_path();
        let Some(bin) = resolve_program_in(program, &path) else {
            return ToolRun {
                missing: true,
                status: 127,
                stdout: String::new(),
                stderr: format!("{program}: not found"),
            };
        };
        let mut cmd = Command::new(&bin);
        cmd.args(args)
            .current_dir(cwd)
            .env("PATH", &path)
            .stdin(Stdio::null());
        let ended = limited::bounded(&mut cmd, TOOL_LIMIT);
        ToolRun {
            missing: false,
            status: ended.status,
            stdout: ended.log.clone(),
            stderr: if ended.status == 0 {
                String::new()
            } else {
                ended.log
            },
        }
    }

    fn file_exists(&self, root: &Path, rel: &str) -> bool {
        root.join(rel).is_file()
    }

    fn read_file(&self, root: &Path, rel: &str) -> Option<String> {
        fs::read_to_string(root.join(rel)).ok()
    }

    fn list_files(&self, root: &Path, prefix: &str, ext: &str) -> Vec<String> {
        let mut out = Vec::new();
        walk_ext(&root.join(prefix), root, ext, &mut out);
        out.sort();
        out
    }
}

fn walk_ext(dir: &Path, root: &Path, ext: &str, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if name != "target" && name != ".git" {
                walk_ext(&path, root, ext, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn app_repo_of(tools: &Path, env: &ShipEnv) -> PathBuf {
    if let Some(repo) = &env.repo {
        return repo.clone();
    }
    let parent = tools.parent().unwrap_or(tools);
    if Program::is_app_repo(parent) {
        return parent.to_path_buf();
    }
    if let Some(sibling) = parent.parent().map(|up| up.join("pr-watch")) {
        if Program::is_app_repo(&sibling) {
            return sibling;
        }
    }
    parent.to_path_buf()
}

pub struct Real {
    ship: Ship,
    app_repo: PathBuf,
    dev_repo: PathBuf,
}

impl Real {
    pub fn at(tools: &Path) -> Real {
        Real::at_with(tools, &ShipEnv::from_process())
    }

    pub fn at_with(tools: &Path, env: &ShipEnv) -> Real {
        let ship = Ship::at_with(tools, "", env);
        let app_repo = app_repo_of(&ship.q.tools, env);
        let dev_repo = Program::dev_repo_of(&ship.q.tools);
        Real {
            ship,
            app_repo,
            dev_repo,
        }
    }

    fn state_path(&self) -> PathBuf {
        DevHome::of(&self.ship.q.tools)
            .join("state")
            .join(SECURITY_FILE)
    }

    fn repo_path(&self, repo: ScanRepo) -> Option<PathBuf> {
        match repo {
            ScanRepo::App => Some(self.app_repo.clone()),
            ScanRepo::Dev => (self.dev_repo != self.app_repo).then(|| self.dev_repo.clone()),
        }
    }
}

fn read_security_answer(end: &End) -> Option<String> {
    if end.cut_off()
        || end.stopped
        || end.answer.is_empty()
        || !end.result.starts_with("READY security")
    {
        return None;
    }
    fs::read_to_string(&end.answer).ok()
}

impl SecurityWorld for Real {
    fn now_seconds(&mut self) -> i64 {
        Timestamp::now().as_second()
    }

    fn today(&mut self) -> String {
        Zoned::now().strftime("%Y-%m-%d").to_string()
    }

    fn paused(&mut self) -> bool {
        Holds::bars(
            &DevHome::of(&self.ship.q.tools).join("state"),
            pause_id("security"),
        )
        .is_some()
    }

    fn read_state(&mut self) -> SecurityState {
        SecurityState::read(&self.state_path()).unwrap_or_default()
    }

    fn save_state(&mut self, state: &SecurityState) {
        if let Err(err) = write_state(&self.state_path(), state) {
            self.say(&format!("security: could not save state: {err}"));
        }
    }

    fn origin_main_sha(&mut self, repo: ScanRepo) -> String {
        let Some(path) = self.repo_path(repo) else {
            return String::new();
        };
        if !self
            .ship
            .q
            .branch
            .run(&path, &["fetch", "-q", "origin", "main"], "")
            .ok()
        {
            eprintln!(
                "security: git fetch origin main failed in {}",
                path.display()
            );
        }
        let ran = self
            .ship
            .q
            .branch
            .run(&path, &["rev-parse", "origin/main"], "");
        parse_sha40(&ran)
    }

    fn commit_reachable(&mut self, repo: ScanRepo, sha: &str) -> bool {
        if !mechanical::is_sha40(sha) {
            return false;
        }
        let Some(path) = self.repo_path(repo) else {
            return false;
        };
        let commit = format!("{sha}^{{commit}}");
        self.ship
            .q
            .branch
            .run(
                &path,
                &["merge-base", "--is-ancestor", &commit, "origin/main"],
                "",
            )
            .ok()
    }

    fn changed_files_since(&mut self, repo: ScanRepo, from_sha: &str) -> Option<Vec<String>> {
        if !mechanical::is_sha40(from_sha) {
            return None;
        }
        let path = self.repo_path(repo)?;
        let range = format!("{from_sha}..origin/main");
        let ran = self
            .ship
            .q
            .branch
            .run(&path, &["diff", "--name-only", &range], "");
        if !ran.ok() {
            return None;
        }
        Some(
            ran.stdout
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect(),
        )
    }

    fn diff_since(&mut self, repo: ScanRepo, from_sha: &str) -> Option<String> {
        if !mechanical::is_sha40(from_sha) {
            return None;
        }
        let path = self.repo_path(repo)?;
        let range = format!("{from_sha}..origin/main");
        let ran = self.ship.q.branch.run(&path, &["diff", "-U3", &range], "");
        if !ran.ok() {
            return None;
        }
        Some(ran.stdout)
    }

    fn mechanical(&mut self, input: &MechanicalInput<'_>) -> MechanicalReport {
        let gh_alerts_json = fs::read_to_string(
            DevHome::of(&self.ship.q.tools)
                .join("state")
                .join(ALERTS_FILE),
        )
        .unwrap_or_default();
        let mut tool = RealTool;
        mechanical::run_mechanical(
            &mut tool,
            &ScanPlan {
                repo: &self.app_repo,
                dev_repo: &self.dev_repo,
                full: input.full,
                app: input.app,
                dev: input.dev,
                gh_alerts_json: &gh_alerts_json,
            },
        )
    }

    fn existing_ids(&mut self) -> Vec<String> {
        ["bugs", "tools", "app", "refactor"]
            .iter()
            .flat_map(|lane| existing_ids_in(&self.ship.q.pairs, lane))
            .collect()
    }

    fn open_topics(&mut self) -> Vec<String> {
        topics::open(&self.ship.q.tools)
            .into_iter()
            .map(|t| t.stem)
            .collect()
    }

    fn run_audit(&mut self, prompt: &str) -> Option<String> {
        let flags = Flags {
            pauses: Some(String::new()),
            ..Flags::default()
        };
        read_security_answer(&SessionCmd::start_as(
            &self.ship.q.tools,
            &self.app_repo,
            prompt,
            "security",
            Opts::default(),
            flags,
        ))
    }

    fn queue_high(&mut self, lane: &str, text: &str) -> (bool, String, String) {
        let added = queueadd::add_job_with_id(&self.ship.q, text, lane, false);
        if added.ok {
            let priorities = Priorities::of(&self.ship.q);
            if let Err(err) = priorities.locked(|| {
                let title = priorities.put(Priority::High, lane, &added.id, "security")?;
                priorities.say(Priority::High, lane, &title, "security");
                self.ship.q.branch.save(&format!("priority high: {title}"));
                Ok::<(), Error>(())
            }) {
                eprintln!("security: could not set high priority: {err}");
            }
        }
        (added.ok, added.id, added.said)
    }

    fn open_asking_topic(&mut self, slug: &str, text: &str) -> bool {
        let dir = DevHome::of(&self.ship.q.tools).join("topics");
        if fs::create_dir_all(&dir).is_err() {
            return false;
        }
        let file = dir.join(format!("{slug}.md"));
        if file.exists() {
            return false;
        }
        put_unique(&file, text).is_ok()
    }

    fn places(&mut self) -> (String, String) {
        (
            self.ship.q.tools.display().to_string(),
            self.app_repo.display().to_string(),
        )
    }

    fn say(&mut self, line: &str) {
        self.ship.say(line);
    }
}

fn stamp_tried(tools: &Path) {
    let stamp = DevHome::of(tools).join("state").join(SECURITY_TRIED);
    if let Err(err) = put_unique(&stamp, &format!("{}\n", Timestamp::now().as_second())) {
        eprintln!("security: could not write {}: {err}", stamp.display());
    }
}

pub fn start(tools: &Path, full: bool, host: &dyn SessionHost) -> Result<String, Error> {
    if host.has(SECURITY) {
        return Ok("a security scan already runs".into());
    }
    let extra = if full { " --full" } else { "" };
    host.start(
        SECURITY,
        &format!(
            "LANE=tools {} security-scan{extra}",
            Program::utility_line(tools)
        ),
    );
    if !host.has(SECURITY) {
        return Err(Error::Failed(
            "session host did not start the security scanner".into(),
        ));
    }
    Ok(format!(
        "security scanner started: {}",
        crate::control::attach_hint(SECURITY)
    ))
}

pub fn main(tools: &Path, args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        [] => {
            SecurityEngine::pass(&mut Real::at(tools), false);
            stamp_tried(tools);
            0
        }
        ["--full"] => {
            SecurityEngine::pass(&mut Real::at(tools), true);
            stamp_tried(tools);
            0
        }
        ["start"] => match crate::control::mux(tools).and_then(|host| start(tools, false, &host)) {
            Ok(said) => {
                println!("{said}");
                0
            }
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        ["start", "--full"] => {
            match crate::control::mux(tools).and_then(|host| start(tools, true, &host)) {
                Ok(said) => {
                    println!("{said}");
                    0
                }
                Err(why) => {
                    eprintln!("{why}");
                    1
                }
            }
        }
        _ => {
            eprintln!("security-scan: unknown arguments {}", words.join(" "));
            2
        }
    }
}
