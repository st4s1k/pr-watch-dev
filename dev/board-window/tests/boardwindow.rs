use crate::common;
use eframe::egui::{self, accesskit::Role};
use egui_kittest::kittest::{By, Queryable};
use egui_kittest::Harness;
use prw_dev::boardwindow::{BoardWindow, TABS};
use prw_dev::panes::DevCard;
use prw_dev::program::Program;
use prw_dev::queue::branch::Branch;
use prw_dev::Board;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[test]
fn board_window_renders_every_tab_and_switches_cleanly() {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1240.0, 860.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, win: &mut BoardWindow| win.show(ui),
            BoardWindow::new(Board::new(common::saved())),
        );
    h.run_ok();
    assert_eq!(h.state().active(), DevCard::Lanes);
    for card in TABS {
        h.get(By::new().label(card.title()).role(Role::Tab)).click();
        h.run_ok();
        assert_eq!(h.state().active(), card);
    }
}

#[test]
fn board_window_icon_renders_dev_svg() {
    let icon = BoardWindow::icon().expect("icon-dev.svg renders");
    assert_eq!(icon.width, 128);
    assert_eq!(icon.height, 128);
    assert_eq!(icon.rgba.len(), 128 * 128 * 4);
    assert!(icon.rgba.iter().any(|&b| b != 0));
}

#[test]
fn repo_of_finds_sibling_pr_watch_when_tools_live_in_pr_watch_dev() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("repo-of-sibling-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let dev_tools = base.join("pr-watch-dev/dev");
    let app_repo = base.join("pr-watch");
    fs::create_dir_all(&dev_tools).unwrap();
    fs::create_dir_all(app_repo.join("crates")).unwrap();
    fs::write(app_repo.join("Cargo.toml"), "[workspace]\n").unwrap();

    let prev = std::env::var_os("PR_WATCH_REPO");
    std::env::remove_var("PR_WATCH_REPO");
    let resolved = Program::repo_of(&dev_tools);
    if let Some(v) = prev {
        std::env::set_var("PR_WATCH_REPO", v);
    }
    assert_eq!(resolved, app_repo);
}

#[test]
fn standalone_queue_clone_uses_its_own_remote_when_app_repo_has_none() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("standalone-queue-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let app = base.join("pr-watch");
    let queue_bare = base.join("pr-watch-queue.git");
    let queue_clone = base.join("queue");
    fs::create_dir_all(&app).unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&app, &["init", "-q", "-b", "main"]);
    git(
        &base,
        &["init", "-q", "--bare", "-b", "queue", "pr-watch-queue.git"],
    );
    git(
        &base,
        &[
            "clone",
            "-q",
            queue_bare.to_str().unwrap(),
            queue_clone.to_str().unwrap(),
        ],
    );

    let branch = Branch {
        tools: base.join("pr-watch-dev/dev"),
        repo: app.clone(),
        root: queue_clone.clone(),
        bin: Path::new("/usr/bin/git").to_path_buf(),
        timeout: Duration::from_secs(10),
    };
    assert_eq!(branch.queue_remote(), "origin");
    assert_eq!(branch.queue_git_dir(), queue_clone.as_path());

    git(
        &queue_clone,
        &["remote", "add", "queue", queue_bare.to_str().unwrap()],
    );
    assert_eq!(branch.queue_remote(), "queue");
    assert_eq!(branch.pushed_ref(), "queue/queue");
}
