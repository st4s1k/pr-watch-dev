use prw_dev::cmds::devsetup::board::BoardTools;
use prw_dev::cmds::devsetup::Setup;
use std::fs;
use std::path::Path;

fn clone_with_agents(tag: &str, names: &[&str]) -> Setup {
    let repo = std::env::temp_dir().join(format!("prw-agent-links-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&repo);
    fs::create_dir_all(repo.join("dev/agents")).unwrap();
    for name in names {
        fs::write(repo.join("dev/agents").join(name), "agent").unwrap();
    }
    Setup {
        t: repo.join("dev"),
        work: repo.join("work"),
        repo,
        ran_before: false,
        missing: Vec::new(),
    }
}

#[test]
fn an_agent_file_gets_a_link_in_claude_agents() {
    let s = clone_with_agents("make", &["a.md"]);
    BoardTools::link_agents(&s);
    let link = s.repo.join(".claude/agents/a.md");
    assert_eq!(fs::read_link(&link).unwrap(), s.t.join("agents/a.md"));
    assert_eq!(fs::read_to_string(&link).unwrap(), "agent");
    let _ = fs::remove_dir_all(&s.repo);
}

#[test]
fn a_second_run_changes_nothing() {
    let s = clone_with_agents("twice", &["a.md"]);
    BoardTools::link_agents(&s);
    let link = s.repo.join(".claude/agents/a.md");
    let first = fs::symlink_metadata(&link).unwrap().modified().unwrap();
    BoardTools::link_agents(&s);
    assert_eq!(fs::read_link(&link).unwrap(), s.t.join("agents/a.md"));
    assert_eq!(
        fs::symlink_metadata(&link).unwrap().modified().unwrap(),
        first
    );
    let _ = fs::remove_dir_all(&s.repo);
}

#[test]
fn a_plain_file_in_claude_agents_is_left_alone() {
    let s = clone_with_agents("plain", &["a.md", "b.md"]);
    fs::create_dir_all(s.repo.join(".claude/agents")).unwrap();
    fs::write(s.repo.join(".claude/agents/a.md"), "mine").unwrap();
    BoardTools::link_agents(&s);
    let plain = s.repo.join(".claude/agents/a.md");
    assert!(!plain.is_symlink());
    assert_eq!(fs::read_to_string(&plain).unwrap(), "mine");
    assert!(
        s.repo.join(".claude/agents/b.md").is_symlink(),
        "the other agent is still linked"
    );
    let _ = fs::remove_dir_all(&s.repo);
}

#[test]
fn the_agent_links_go_into_the_clones_git_exclude_once() {
    let s = clone_with_agents("exclude", &["a.md"]);
    BoardTools::link_agents(&s);
    BoardTools::link_agents(&s);
    let text = fs::read_to_string(s.repo.join(".git/info/exclude")).unwrap();
    assert_eq!(
        text.lines().filter(|l| *l == "/.claude/agents/").count(),
        1,
        "{text}"
    );
    let _ = fs::remove_dir_all(&s.repo);
}

#[test]
fn board_program_resolves_symlinked_prw_dev_to_canonical_sibling() {
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("prw-board-symlink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let release = dir.join("release");
    let bin = dir.join("bin");
    fs::create_dir_all(&release).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let real_cli = release.join("prw-dev");
    let real_board = release.join("prw-dev-board");
    fs::write(&real_cli, "#!/bin/sh\nexit 0\n").unwrap();
    fs::write(&real_board, "#!/bin/sh\nexit 0\n").unwrap();
    let linked_cli = bin.join("prw-dev");
    symlink(&real_cli, &linked_cli).unwrap();

    assert_eq!(
        BoardTools::board_program(Some(&linked_cli)),
        fs::canonicalize(&real_board).unwrap()
    );

    let sibling_board = bin.join("prw-dev-board");
    fs::write(&sibling_board, "#!/bin/sh\nexit 0\n").unwrap();
    assert_eq!(BoardTools::board_program(Some(&linked_cli)), sibling_board);

    let _ = fs::remove_file(&sibling_board);
    let _ = fs::remove_file(&real_board);
    assert_eq!(
        BoardTools::board_program(Some(&linked_cli)),
        PathBuf::from("prw-dev-board")
    );
    assert_eq!(
        BoardTools::board_program(None),
        PathBuf::from("prw-dev-board")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn symlinked_prw_dev_board_subcommand_launches_canonical_sibling_binary() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::process::Command;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("prw-board-launch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let release = dir.join("release");
    let bin = dir.join("bin");
    fs::create_dir_all(&release).unwrap();
    fs::create_dir_all(&bin).unwrap();

    let copied_cli = release.join("prw-dev");
    fs::copy(env!("CARGO_BIN_EXE_prw-dev"), &copied_cli).unwrap();
    fs::set_permissions(&copied_cli, fs::Permissions::from_mode(0o755)).unwrap();
    let fake_board = release.join("prw-dev-board");
    fs::write(&fake_board, "#!/bin/sh\necho launched-board \"$@\"\n").unwrap();
    fs::set_permissions(&fake_board, fs::Permissions::from_mode(0o755)).unwrap();

    let linked_cli = bin.join("prw-dev");
    symlink(&copied_cli, &linked_cli).unwrap();

    let out = Command::new(&linked_cli)
        .args(["board", "--check-flag"])
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "launched-board --check-flag"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn link_bins_links_prw_dev_and_prw_dev_board_into_local_bin() {
    use std::os::unix::fs::PermissionsExt;

    let s = clone_with_agents("bins", &[]);
    let release = s.t.join("board-window/target/release");
    fs::create_dir_all(&release).unwrap();
    for name in ["prw-dev", "prw-dev-board"] {
        let path = release.join(name);
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let home = s.repo.join("home");
    BoardTools::link_bins(&s, &home);
    assert_eq!(
        fs::read_link(home.join(".local/bin/prw-dev")).unwrap(),
        release.join("prw-dev")
    );
    assert_eq!(
        fs::read_link(home.join(".local/bin/prw-dev-board")).unwrap(),
        release.join("prw-dev-board")
    );

    BoardTools::link_bins(&s, &home);
    assert_eq!(
        fs::read_link(home.join(".local/bin/prw-dev-board")).unwrap(),
        release.join("prw-dev-board")
    );
    let _ = fs::remove_dir_all(&s.repo);
}
