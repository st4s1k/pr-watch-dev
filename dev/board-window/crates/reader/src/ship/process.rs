use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub struct Process;

impl Process {
    pub fn output_within(
        command: &mut Command,
        limit: Duration,
    ) -> std::io::Result<Option<std::process::Output>> {
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let pid = child.id();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || drop(tx.send(child.wait_with_output())));
        if let Ok(out) = rx.recv_timeout(limit) {
            out.map(Some)
        } else {
            unsafe { libc::kill(pid.cast_signed(), libc::SIGKILL) };
            Ok(None)
        }
    }
}
