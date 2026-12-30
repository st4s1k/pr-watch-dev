use super::suite::Ran;
use crate::ship::macwait::MacWait;
use crate::ship::process::Process;
use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

const KILL_AFTER: Duration = Duration::from_secs(10);
const LOOK: Duration = Duration::from_millis(200);
const ENDS: [libc::c_int; 3] = [libc::SIGHUP, libc::SIGTERM, libc::SIGINT];

static RUN: AtomicI32 = AtomicI32::new(0);

pub struct Yielding(i32);

impl Yielding {
    pub fn run(
        log: &Path,
        folder: &Path,
        command: &[String],
        waits: &mut dyn FnMut() -> Vec<MacWait>,
        every: Duration,
        append: bool,
    ) -> Ran {
        if let Some(parent) = log.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("tests: could not create {}: {err}", parent.display());
            }
        }
        let opened = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(log);
        let Ok((mut out, err)) = opened.and_then(|file| Ok((file.try_clone()?, file))) else {
            return Ran::Done {
                status: 127,
                lines: vec![format!("{}: not written", log.display())],
            };
        };
        let Some((program, args)) = command.split_first() else {
            return Ran::Done {
                status: 127,
                lines: vec![],
            };
        };
        let mut run = Command::new(program);
        run.args(args)
            .current_dir(folder)
            .stdin(Stdio::null())
            .stderr(err)
            .process_group(0);
        Process::own_env(&mut run);
        let spawned = out
            .try_clone()
            .and_then(|stdout| run.stdout(stdout).spawn());
        let Ok(mut child) = spawned else {
            if let Err(err) = writeln!(out, "{program}: did not start") {
                eprintln!("tests: could not write {}: {err}", log.display());
            }
            return Ran::Done {
                status: 127,
                lines: Self::lines_of(log),
            };
        };
        let group = child.id().cast_signed();
        RUN.store(group, Ordering::SeqCst);
        Self::on_end(Self::dies as extern "C" fn(libc::c_int) as libc::sighandler_t);
        let _going = Yielding(group);
        let (mut yielded, mut asked, mut stopped) = (vec![], Instant::now(), None::<Instant>);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code().unwrap_or(1),
                Ok(None) => {}
                Err(_) => break 1,
            }
            if yielded.is_empty() && asked.elapsed() >= every {
                asked = Instant::now();
                yielded = waits();
                if !yielded.is_empty() {
                    Self::signal(group, libc::SIGTERM);
                    stopped = Some(Instant::now());
                }
            }
            if stopped.is_some_and(|at| at.elapsed() >= KILL_AFTER) {
                Self::signal(group, libc::SIGKILL);
                stopped = None;
            }
            std::thread::sleep(LOOK.min(every));
        };
        RUN.store(0, Ordering::SeqCst);
        if yielded.is_empty() {
            Ran::Done {
                status,
                lines: Self::lines_of(log),
            }
        } else {
            Ran::Yielded(yielded)
        }
    }

    extern "C" fn dies(how: libc::c_int) {
        let group = RUN.load(Ordering::SeqCst);
        crate::cmds::files::kill_pgrp(group, libc::SIGTERM);
        unsafe {
            libc::signal(how, libc::SIG_DFL);
            libc::raise(how);
        }
    }

    fn on_end(handler: libc::sighandler_t) {
        for how in ENDS {
            unsafe { libc::signal(how, handler) };
        }
    }

    fn signal(group: i32, how: libc::c_int) {
        crate::cmds::files::kill_pgrp(group, how);
    }

    fn lines_of(log: &Path) -> Vec<String> {
        String::from_utf8_lossy(&fs::read(log).unwrap_or_default())
            .lines()
            .map(String::from)
            .collect()
    }
}

impl Drop for Yielding {
    fn drop(&mut self) {
        if RUN.swap(0, Ordering::SeqCst) == self.0 {
            Self::signal(self.0, libc::SIGTERM);
        }
        Self::on_end(libc::SIG_DFL);
    }
}
