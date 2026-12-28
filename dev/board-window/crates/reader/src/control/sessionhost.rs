use crate::cmds::devhome::DevHome;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static REFUSED: AtomicBool = AtomicBool::new(false);

pub fn note_refusal(why: &std::io::Error) {
    if why.raw_os_error() == Some(libc::EAGAIN) {
        REFUSED.store(true, Ordering::Relaxed);
    }
}

pub fn take_refused() -> bool {
    REFUSED.swap(false, Ordering::Relaxed)
}

pub struct HostSessions;

impl HostSessions {
    pub fn program() -> Result<PathBuf, crate::Error> {
        let name = prw_core::session::start::host_exe_name();
        let mut dirs = vec![DevHome::mac().join("bin")];
        if let Ok(dir) = prw_core::session::start::bin_dir() {
            dirs.push(dir);
        }
        if let Some(tools) = std::env::var_os("PR_WATCH_TOOLS").filter(|v| !v.is_empty()) {
            if let Some(repo) = crate::program::Program::repo_of_opt(&PathBuf::from(tools)) {
                dirs.push(repo.join("target/release"));
                dirs.push(repo.join("target/debug"));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            for (depth, ancestor) in exe.ancestors().skip(1).take(6).enumerate() {
                dirs.push(ancestor.join("target/release"));
                dirs.push(ancestor.join("target/debug"));
                if depth < 5 && ancestor.join("board-window/Cargo.toml").is_file() {
                    let repo = crate::program::Program::repo_of(ancestor);
                    dirs.push(repo.join("target/release"));
                    dirs.push(repo.join("target/debug"));
                }
            }
        }
        dirs.into_iter()
            .map(|dir| dir.join(&name))
            .find(|path| path.is_file())
            .ok_or_else(|| {
                crate::Error::Failed(format!(
                    "{name} is missing: prw-dev run setup board installs it"
                ))
            })
    }
}
