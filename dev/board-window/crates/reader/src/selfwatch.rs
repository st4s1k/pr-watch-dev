use crate::program::Program;
use crate::reader::procs;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const CHECK_EVERY: Duration = Duration::from_secs(3);
const SETTLE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    mtime: SystemTime,
    size: u64,
    ino: u64,
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta.modified().ok()?;
        let size = meta.len();
        #[cfg(unix)]
        let ino = {
            use std::os::unix::fs::MetadataExt;
            meta.ino()
        };
        #[cfg(not(unix))]
        let ino = 0;
        Some(Self { mtime, size, ino })
    }
}

pub struct SelfWatch {
    path: PathBuf,
    started: Stamp,
    checked: Instant,
    settle: Duration,
}

impl SelfWatch {
    pub fn current() -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        Self::of(exe)
    }

    pub fn of(path: PathBuf) -> Option<Self> {
        let started = Stamp::of(&path)?;
        Some(Self {
            path,
            started,
            checked: Instant::now(),
            settle: SETTLE,
        })
    }

    #[must_use]
    pub fn with_settle(mut self, settle: Duration) -> Self {
        self.settle = settle;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn poll(&mut self) -> Option<PathBuf> {
        if self.checked.elapsed() < CHECK_EVERY {
            return None;
        }
        self.checked = Instant::now();
        self.check_now()
    }

    pub fn check_now(&self) -> Option<PathBuf> {
        let now = Stamp::of(&self.path)?;
        if now == self.started {
            return None;
        }
        let settled = now.mtime.elapsed().is_ok_and(|d| d >= self.settle);
        settled.then(|| self.path.clone())
    }

    pub fn spawn_detached(exe: &Path, args: &[&str]) -> bool {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        cmd.spawn().is_ok()
    }

    pub fn open_board(tools: &Path) -> bool {
        if let Ok(table) = procs::ps() {
            if let Some(pid) = table
                .iter()
                .find(|p| {
                    p.command.contains("prw-dev-board")
                        || (p.command.contains("prw-dev")
                            && p.command.split_whitespace().nth(1) == Some("board"))
                })
                .map(|p| p.pid.as_str())
            {
                let script = format!(
                    "tell application \"System Events\" to set frontmost of first process whose unix id is {pid} to true"
                );
                let focused = Command::new("/usr/bin/osascript")
                    .args(["-e", &script])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if focused {
                    return true;
                }
            }
        }
        let exe = Program::of(tools);
        let board = exe.with_file_name("prw-dev-board");
        let tools_arg = tools.display().to_string();
        if board.is_file() {
            Self::spawn_detached(&board, &[&tools_arg])
        } else {
            Self::spawn_detached(&exe, &["board", &tools_arg])
        }
    }
}
