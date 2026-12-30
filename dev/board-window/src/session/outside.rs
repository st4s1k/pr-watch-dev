use crate::ship::leftovers::Leftovers;
use crate::signals::Signals;
use std::process::Child;
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_millis(200);
const GRACE: Duration = Duration::from_secs(5);

pub struct Outside {
    pub signal: i32,
}

impl Outside {
    pub fn wait(session: &mut Child) -> Result<Option<i32>, Outside> {
        loop {
            match session.try_wait() {
                Ok(Some(status)) => return Ok(status.code()),
                Ok(None) => {}
                Err(_) => return Ok(None),
            }
            let signal = Signals::seen();
            if signal != 0 {
                return Err(Outside { signal });
            }
            std::thread::sleep(LOOK);
        }
    }

    pub fn end(session: &mut Child) {
        let pid = session.id().cast_signed();
        let below = Leftovers::now().below(pid);
        Self::send(&[&[pid][..], &below[..]].concat(), libc::SIGTERM);
        let ends = Instant::now() + GRACE;
        while Instant::now() < ends && matches!(session.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if matches!(session.try_wait(), Ok(None)) {
            Self::send(&[pid], libc::SIGKILL);
        }
        Self::send(&below, libc::SIGKILL);
        if let Err(err) = session.wait() {
            eprintln!("session: could not wait for ended session: {err}");
        }
    }

    pub fn line(&self, label: &str, pid: u32) -> String {
        format!(
            "ended by {} from outside: its {label} session {pid} ended too",
            Signals::name(self.signal)
        )
    }

    pub fn code(&self) -> i32 {
        128 + self.signal
    }

    fn send(pids: &[i32], signal: libc::c_int) {
        for pid in pids {
            unsafe { libc::kill(*pid, signal) };
        }
    }
}
