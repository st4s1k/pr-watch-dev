use prw_dev_reader::reader::procs::Proc;
use prw_dev_reader::whatsnew::{self, BoardUpdate, Start};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempRepo(PathBuf);

impl TempRepo {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("whatsnew-reader-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("dev/board-window/src")).unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test"]);
        Self(dir)
    }

    fn tools(&self) -> PathBuf {
        self.0.join("dev")
    }

    fn commit(&self, subject: &str, rel: &str, body: &str) -> String {
        let file = self.0.join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, body).unwrap();
        for args in [&["add", rel][..], &["commit", "-q", "-m", subject][..]] {
            let out = Command::new("git")
                .arg("-C")
                .arg(&self.0)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write_built(&self, lines: &[Start]) {
        let state = self.tools().join("state");
        fs::create_dir_all(&state).unwrap();
        let text: String = lines
            .iter()
            .map(|s| serde_json::to_string(s).unwrap() + "\n")
            .collect();
        fs::write(state.join(".board-built"), text).unwrap();
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn status_reports_up_to_date_and_recent_history() {
    let repo = TempRepo::new("up-to-date");
    let first = repo.commit("Initial board", "dev/board-window/src/a.rs", "1");
    let second = repo.commit("Header polish", "dev/board-window/src/a.rs", "2");
    repo.write_built(&[
        Start {
            sha: first.clone(),
            at: Some(1_700_000_000),
            titles: vec![],
        },
        Start {
            sha: second.clone(),
            at: Some(1_700_001_000),
            titles: vec!["Header polish".into()],
        },
    ]);

    let status = whatsnew::status(&repo.tools(), Some(&second), &[], None);
    assert_eq!(status.sha, BoardUpdate::short_sha(&second));
    assert_eq!(status.built_at, Some(1_700_001_000));
    assert_eq!(status.ahead, Vec::<String>::new());
    assert!(!status.updating);
    assert!(!status.binary_newer);
    assert_eq!(status.chip_label(), BoardUpdate::short_sha(&second));
    assert_eq!(status.recent.len(), 2);
    assert_eq!(status.recent[0].sha, second);
    assert_eq!(status.recent[0].titles, ["Header polish"]);
    assert_eq!(status.recent[1].sha, first);
}

#[test]
fn status_counts_devboard_commits_ahead_and_skips_command_only_commits() {
    let repo = TempRepo::new("ahead");
    let built = repo.commit("Base build", "dev/board-window/src/a.rs", "1");
    repo.commit("First UI change", "dev/board-window/src/a.rs", "2");
    repo.commit("Command only change", "dev/board-window/src/topics.rs", "x");
    repo.commit("Second UI change", "dev/board-window/src/a.rs", "3");

    let status = whatsnew::status(&repo.tools(), Some(&built), &[], None);
    assert_eq!(status.ahead, ["Second UI change", "First UI change"]);
    assert_eq!(status.chip_label(), "Update · +2");
    assert!(status.needs_attention());
}

#[test]
fn status_detects_updating_process_and_restart_label() {
    let repo = TempRepo::new("updating");
    let built = repo.commit("Base build", "dev/board-window/src/a.rs", "1");
    let procs = vec![Proc {
        pid: "123".into(),
        ppid: "1".into(),
        secs: 10,
        command: "/path/prw-dev run setup board".into(),
    }];
    let status = whatsnew::status(&repo.tools(), Some(&built), &procs, None);
    assert!(status.updating);
    assert_eq!(status.chip_label(), "Updating…");

    let mut ready = status;
    ready.updating = false;
    ready.binary_newer = true;
    assert_eq!(ready.chip_label(), "Restart to update");
}
