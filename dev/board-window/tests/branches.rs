use prw_dev::actionsapi::EndedRun;
use prw_dev::cmds::branchrun::{BranchCalls, BranchRun, BranchWorld, Start};
use prw_dev::cmds::releasebuild::TRIAL_BRANCH;
use prw_dev::error::Error;
use prw_dev::ship::cicheck::{
    CiCheck, CiOutcome, CiRunStatus, CiWorld, OWN_BRANCHES, SHIP_BRANCH, TRAIN_BRANCH,
};
use prw_dev::standing::{Stage, Standing, ToolsMeta};
use prw_dev::watchdog::branches::{
    delete_local_if_unused, parse_ls_remote_heads, BranchHygiene, BranchHygieneWorld, BranchInfo,
    STALE_SECS, SWEEP_GAP_SECS,
};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

const NOW: i64 = 1_800_000_000;

struct FakeHygiene {
    now: i64,
    last_sweep: RefCell<i64>,
    local: Vec<BranchInfo>,
    checked_out: BTreeSet<String>,
    active: BTreeSet<String>,
    remote: Vec<BranchInfo>,
    deleted_local: RefCell<Vec<String>>,
    deleted_remote: RefCell<Vec<String>>,
    said: RefCell<Vec<String>>,
}

impl FakeHygiene {
    fn new() -> Self {
        Self {
            now: NOW,
            last_sweep: RefCell::new(0),
            local: vec![],
            checked_out: BTreeSet::new(),
            active: BTreeSet::new(),
            remote: vec![],
            deleted_local: RefCell::new(vec![]),
            deleted_remote: RefCell::new(vec![]),
            said: RefCell::new(vec![]),
        }
    }
}

impl BranchHygieneWorld for FakeHygiene {
    fn now(&self) -> i64 {
        self.now
    }
    fn last_sweep(&self) -> i64 {
        *self.last_sweep.borrow()
    }
    fn mark_swept(&self, at: i64) {
        *self.last_sweep.borrow_mut() = at;
    }
    fn local_branches(&self) -> Vec<BranchInfo> {
        self.local.clone()
    }
    fn checked_out_branches(&self) -> BTreeSet<String> {
        self.checked_out.clone()
    }
    fn active_state_branches(&self) -> BTreeSet<String> {
        self.active.clone()
    }
    fn delete_local(&self, branch: &str) -> bool {
        self.deleted_local.borrow_mut().push(branch.to_string());
        true
    }
    fn remote_branches(&self) -> Vec<BranchInfo> {
        self.remote.clone()
    }
    fn delete_remote(&self, branch: &str) -> bool {
        self.deleted_remote.borrow_mut().push(branch.to_string());
        true
    }
    fn say(&self, line: &str) {
        self.said.borrow_mut().push(line.to_string());
    }
}

#[test]
fn local_sweep_preserves_protected_branches_and_prunes_stale_unchecked_out() {
    let old = NOW - STALE_SECS - 60;
    let fresh = NOW - STALE_SECS + 60;
    let mut w = FakeHygiene::new();
    w.local = vec![
        BranchInfo {
            name: "main".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "queue".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "tools/in-worktree".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "tools/in-flight".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "tools/fresh-build".into(),
            committer_ts: fresh,
        },
        BranchInfo {
            name: "tools/stale-one".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "bugs/stale-two".into(),
            committer_ts: old,
        },
    ];
    w.checked_out.insert("tools/in-worktree".into());
    w.active.insert("tools/in-flight".into());

    let deleted = BranchHygiene::sweep_local(&w);
    assert_eq!(deleted, 2);
    assert_eq!(
        w.deleted_local.borrow().as_slice(),
        ["tools/stale-one", "bugs/stale-two"]
    );
    assert_eq!(
        w.said.borrow().as_slice(),
        ["watchdog: pruned 2 stale local branches"]
    );
}

#[test]
fn remote_sweep_preserves_main_all_ci_slots_active_recent_and_tags_and_prunes_stale() {
    let old = NOW - STALE_SECS - 60;
    let fresh = NOW - STALE_SECS + 60;
    let mut w = FakeHygiene::new();
    w.remote.push(BranchInfo {
        name: "main".into(),
        committer_ts: old,
    });
    for slot in OWN_BRANCHES {
        w.remote.push(BranchInfo {
            name: slot.into(),
            committer_ts: old,
        });
    }
    for fixed in [TRAIN_BRANCH, SHIP_BRANCH, TRIAL_BRANCH] {
        w.remote.push(BranchInfo {
            name: fixed.into(),
            committer_ts: old,
        });
    }
    w.remote.extend([
        BranchInfo {
            name: "refs/tags/v1.9.0".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "cloud/app/active-item-1".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "windows-test/recent".into(),
            committer_ts: fresh,
        },
        BranchInfo {
            name: "claude/stale-scratch".into(),
            committer_ts: old,
        },
        BranchInfo {
            name: "measure/old-run".into(),
            committer_ts: old,
        },
    ]);
    w.active.insert("cloud/app/active-item-1".into());

    let deleted = BranchHygiene::sweep_remote(&w);
    assert_eq!(deleted, 2);
    assert_eq!(
        w.deleted_remote.borrow().as_slice(),
        ["claude/stale-scratch", "measure/old-run"]
    );
    assert_eq!(
        w.said.borrow().as_slice(),
        [
            "watchdog: pruned stale origin branch claude/stale-scratch",
            "watchdog: pruned stale origin branch measure/old-run",
        ]
    );

    let parsed = parse_ls_remote_heads(
        "aaa\trefs/heads/main\nbbb\trefs/heads/claude/old\nccc\trefs/tags/v1.2.3\n",
    );
    assert_eq!(
        parsed,
        vec![
            ("aaa".to_string(), "main".to_string()),
            ("bbb".to_string(), "claude/old".to_string()),
        ]
    );

    let mut gated = FakeHygiene::new();
    *gated.last_sweep.borrow_mut() = NOW - SWEEP_GAP_SECS + 10;
    gated.remote.push(BranchInfo {
        name: "claude/stale".into(),
        committer_ts: old,
    });
    assert_eq!(BranchHygiene::tick(&gated), (0, 0));
    *gated.last_sweep.borrow_mut() = NOW - SWEEP_GAP_SECS;
    assert_eq!(BranchHygiene::tick(&gated), (0, 1));
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{} {args:?}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn runner_cleanup_deletes_unused_local_branch_and_preserves_checked_out_or_active() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("branches-runner-cleanup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repo = root.join("repo");
    let wt = root.join("wt");
    let state = root.join("state");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&state).unwrap();

    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("a.txt"), "hi\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    git(&repo, &["branch", "queue"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "tools/old-item",
            &wt.display().to_string(),
            "main",
        ],
    );

    assert!(
        !delete_local_if_unused(&repo, &state, "tools/old-item"),
        "checked out in worktree must be preserved"
    );
    assert!(
        !delete_local_if_unused(&repo, &state, "main"),
        "main must always be preserved"
    );
    assert!(
        !delete_local_if_unused(&repo, &state, "queue"),
        "queue must always be preserved"
    );

    git(&wt, &["checkout", "-q", "--detach", "main"]);

    let mut standing = Standing::new("tools", "tools", Stage::Check, NOW);
    standing.item = "Old item".into();
    standing.tools = Some(ToolsMeta {
        branch: "tools/old-item".into(),
        ..ToolsMeta::default()
    });
    standing.write(&state.join("standing-tools.json")).unwrap();
    assert!(
        !delete_local_if_unused(&repo, &state, "tools/old-item"),
        "active standing branch must be preserved"
    );

    fs::remove_file(state.join("standing-tools.json")).unwrap();
    fs::write(
        state.join("flight-app.json"),
        json!({"branch": "tools/old-item"}).to_string(),
    )
    .unwrap();
    assert!(
        !delete_local_if_unused(&repo, &state, "tools/old-item"),
        "active flight branch must be preserved"
    );

    fs::remove_file(state.join("flight-app.json")).unwrap();
    assert!(
        delete_local_if_unused(&repo, &state, "tools/old-item"),
        "unchecked-out and unreferenced branch must be deleted"
    );
    let branches = git(&repo, &["branch", "--format=%(refname:short)"]);
    assert!(
        !branches.lines().any(|b| b == "tools/old-item"),
        "{branches}"
    );
    assert!(branches.lines().any(|b| b == "main"), "{branches}");
    assert!(branches.lines().any(|b| b == "queue"), "{branches}");

    let _ = fs::remove_dir_all(&root);
}

struct FakeBranchCalls {
    pushed: Vec<String>,
    dropped: Vec<String>,
    runs_calls: usize,
}

impl BranchCalls for FakeBranchCalls {
    fn head(&mut self) -> Result<String, Error> {
        Ok("abc1234".into())
    }
    fn push(&mut self, _sha: &str, branch: &str) -> Result<(), Error> {
        self.pushed.push(branch.into());
        Ok(())
    }
    fn drop_branch(&mut self, branch: &str) -> Result<(), Error> {
        self.dropped.push(branch.into());
        Ok(())
    }
    fn dispatch(&mut self, _workflow: &str, _branch: &str, _inputs: &Value) -> Result<(), Error> {
        Ok(())
    }
    fn runs(&mut self, _workflow: &str, _sha: &str, _branch: &str) -> Result<Vec<String>, Error> {
        self.runs_calls += 1;
        if self.runs_calls == 1 {
            Ok(vec![])
        } else {
            Ok(vec!["run-1".into()])
        }
    }
    fn ended(&mut self, _run: &str) -> Result<Option<EndedRun>, Error> {
        Ok(None)
    }
    fn cancel(&mut self, _run: &str) {}
    fn stopped(&mut self) -> bool {
        false
    }
    fn pause(&mut self, _seconds: u64) {}
    fn now(&mut self) -> u64 {
        0
    }
}

struct FakeBranchWorld {
    cloud: FakeBranchCalls,
    said: Vec<String>,
}

impl BranchWorld for FakeBranchWorld {
    fn cloud(&mut self) -> &mut dyn BranchCalls {
        &mut self.cloud
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.into());
    }
}

#[test]
fn branch_run_deletes_temp_branch_on_pass_and_fail() {
    let run = BranchRun {
        workflow: "linux.yml",
        branch: "windows-test/temp-1",
        start: Start::ByPush,
        speaker: "test: ",
    };

    let mut pass_w = FakeBranchWorld {
        cloud: FakeBranchCalls {
            pushed: vec![],
            dropped: vec![],
            runs_calls: 0,
        },
        said: vec![],
    };
    let ok = run.with_run(&mut pass_w, "abc1234", |_, _| Ok(()));
    assert!(ok.is_ok());
    assert_eq!(pass_w.cloud.dropped, ["windows-test/temp-1"]);

    let mut fail_w = FakeBranchWorld {
        cloud: FakeBranchCalls {
            pushed: vec![],
            dropped: vec![],
            runs_calls: 0,
        },
        said: vec![],
    };
    let err: Result<(), Error> = run.with_run(&mut fail_w, "abc1234", |_, _| {
        Err(Error::Failed("red".into()))
    });
    assert!(err.is_err());
    assert_eq!(fail_w.cloud.dropped, ["windows-test/temp-1"]);
}

struct FakeCi {
    status: CiRunStatus,
    pushes: RefCell<Vec<(String, String)>>,
    runs_calls: RefCell<usize>,
}

impl CiWorld for FakeCi {
    fn tree_of(&self, _sha: &str) -> Option<String> {
        Some("tree1".into())
    }
    fn push_ref(&self, sha: &str, branch: &str) -> Result<(), Error> {
        self.pushes
            .borrow_mut()
            .push((sha.to_string(), branch.to_string()));
        Ok(())
    }
    fn list_runs(&self, _sha: &str, _branch: &str) -> Option<Vec<String>> {
        let mut n = self.runs_calls.borrow_mut();
        *n += 1;
        if *n == 1 {
            Some(vec![])
        } else {
            Some(vec!["run-9".into()])
        }
    }
    fn run_status(&self, _run_id: &str) -> CiRunStatus {
        self.status.clone()
    }
    fn cancel(&self, _run_id: &str) {}
    fn rerun(&self, _run_id: &str) -> bool {
        false
    }
    fn record_checked(&self, _sha: &str, _tree: &str) -> bool {
        true
    }
    fn sleep(&self, _seconds: u64) {}
    fn now(&self) -> u64 {
        100
    }
    fn stopped(&self) -> bool {
        false
    }
    fn say(&self, _line: &str) {}
}

#[test]
fn ci_check_deletes_dynamic_branch_on_pass_and_fail_and_keeps_fixed_slots() {
    for status in [
        CiRunStatus::Green,
        CiRunStatus::Red {
            bad: vec!["x".into()],
            log: String::new(),
        },
    ] {
        let ci = FakeCi {
            status,
            pushes: RefCell::new(vec![]),
            runs_calls: RefCell::new(0),
        };
        let mut run = CiCheck::own_start(&ci, "abc1234", "ci/check/dynamic-temp").unwrap();
        let outcome = CiCheck::own_look(&ci, &mut run);
        assert!(outcome.is_some());
        assert_eq!(
            ci.pushes.borrow().as_slice(),
            [
                ("abc1234".to_string(), "ci/check/dynamic-temp".to_string()),
                (String::new(), "ci/check/dynamic-temp".to_string()),
            ]
        );
    }

    for slot in OWN_BRANCHES {
        let ci = FakeCi {
            status: CiRunStatus::Green,
            pushes: RefCell::new(vec![]),
            runs_calls: RefCell::new(0),
        };
        let mut run = CiCheck::own_start(&ci, "abc1234", slot).unwrap();
        let outcome = CiCheck::own_look(&ci, &mut run);
        assert!(matches!(outcome, Some(CiOutcome::Green { .. })));
        assert_eq!(
            ci.pushes.borrow().as_slice(),
            [("abc1234".to_string(), slot.to_string())],
            "fixed slot {slot} must not be deleted"
        );
    }
}
