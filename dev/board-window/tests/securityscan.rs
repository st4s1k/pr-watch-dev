use prw_dev::cmds::securityscan::audit::{
    AuditFinding, MechanicalInput, ScanRepo, SecurityEngine, SecurityWorld,
};
use prw_dev::cmds::securityscan::mechanical::{
    parse_cargo_audit, parse_cargo_deny, parse_gitleaks, read_github_alerts, run_mechanical,
    scan_rust_diff, scan_rust_file, scan_workflow, MechanicalReport, MechanicalTool, RepoDelta,
    ScanPlan, ToolRun,
};
use prw_dev::cmds::securityscan::state::{write_state, SecurityState, SECURITY_FILE};
use prw_dev::cmds::securityscan::{
    augmented_path, parse_sha40, program_exists_in, resolve_program_in, Real, RealTool,
};
use prw_dev::queue::ran::Ran;
use prw_dev::reader::jobclock::DAY;
use prw_dev::ship::shipenv::ShipEnv;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_SHA_1: &str = "1111111111111111111111111111111111111111";
const APP_SHA_2: &str = "2222222222222222222222222222222222222222";
const DEV_SHA_1: &str = "3333333333333333333333333333333333333333";
const DEV_SHA_2: &str = "4444444444444444444444444444444444444444";
const UNREACHABLE_SHA: &str = "9999999999999999999999999999999999999999";

struct RecordedRun {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
}

struct FakeTool {
    runs: Vec<RecordedRun>,
    files: BTreeMap<(PathBuf, String), String>,
    responses: BTreeMap<String, ToolRun>,
    cwd_responses: BTreeMap<(PathBuf, String), ToolRun>,
}

impl FakeTool {
    fn new() -> Self {
        Self {
            runs: vec![],
            files: BTreeMap::new(),
            responses: BTreeMap::new(),
            cwd_responses: BTreeMap::new(),
        }
    }

    fn add_file(&mut self, root: &str, rel: &str, content: &str) {
        self.files
            .insert((PathBuf::from(root), rel.to_string()), content.to_string());
    }
}

impl MechanicalTool for FakeTool {
    fn run_tool(&mut self, program: &str, args: &[&str], cwd: &Path) -> ToolRun {
        self.runs.push(RecordedRun {
            program: program.to_string(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            cwd: cwd.to_path_buf(),
        });
        let key = format!("{program} {}", args.first().copied().unwrap_or(""));
        self.cwd_responses
            .get(&(cwd.to_path_buf(), key.clone()))
            .or_else(|| self.responses.get(&key))
            .cloned()
            .unwrap_or(ToolRun {
                missing: false,
                status: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
    }

    fn file_exists(&self, root: &Path, rel: &str) -> bool {
        self.files
            .contains_key(&(root.to_path_buf(), rel.to_string()))
    }

    fn read_file(&self, root: &Path, rel: &str) -> Option<String> {
        self.files
            .get(&(root.to_path_buf(), rel.to_string()))
            .cloned()
    }

    fn list_files(&self, root: &Path, prefix: &str, ext: &str) -> Vec<String> {
        let dot_ext = format!(".{ext}");
        self.files
            .keys()
            .filter(|(r, k)| r == root && k.starts_with(prefix) && k.ends_with(&dot_ext))
            .map(|(_, k)| k.clone())
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RecordedMechanical {
    full: bool,
    app_from: String,
    app_to: String,
    app_changed: Vec<String>,
    dev_from: String,
    dev_to: String,
    dev_changed: Vec<String>,
}

struct FakeWorld {
    now: i64,
    paused: bool,
    state: SecurityState,
    saved: Option<SecurityState>,
    head: String,
    dev_head: String,
    reachable_app: BTreeSet<String>,
    reachable_dev: BTreeSet<String>,
    changed: Option<Vec<String>>,
    diff: Option<String>,
    dev_changed: Option<Vec<String>>,
    dev_diff: Option<String>,
    changed_calls: Vec<(ScanRepo, String)>,
    diff_calls: Vec<(ScanRepo, String)>,
    mechanical_calls: Vec<RecordedMechanical>,
    mech: MechanicalReport,
    existing: Vec<String>,
    open_topics: Vec<String>,
    ai_reply: Option<String>,
    prompts: Vec<String>,
    queued: Vec<(String, String)>,
    opened_topics: Vec<(String, String)>,
    said: Vec<String>,
}

impl FakeWorld {
    fn new() -> Self {
        Self {
            now: 2_000_000,
            paused: false,
            state: SecurityState::default(),
            saved: None,
            head: APP_SHA_1.into(),
            dev_head: String::new(),
            reachable_app: BTreeSet::new(),
            reachable_dev: BTreeSet::new(),
            changed: Some(vec![]),
            diff: Some(String::new()),
            dev_changed: Some(vec![]),
            dev_diff: Some(String::new()),
            changed_calls: vec![],
            diff_calls: vec![],
            mechanical_calls: vec![],
            mech: MechanicalReport::default(),
            existing: vec![],
            open_topics: vec![],
            ai_reply: None,
            prompts: vec![],
            queued: vec![],
            opened_topics: vec![],
            said: vec![],
        }
    }
}

impl SecurityWorld for FakeWorld {
    fn now_seconds(&mut self) -> i64 {
        self.now
    }
    fn today(&mut self) -> String {
        "2026-12-30".into()
    }
    fn paused(&mut self) -> bool {
        self.paused
    }
    fn read_state(&mut self) -> SecurityState {
        self.state.clone()
    }
    fn save_state(&mut self, state: &SecurityState) {
        self.saved = Some(state.clone());
        self.state = state.clone();
    }
    fn origin_main_sha(&mut self, repo: ScanRepo) -> String {
        match repo {
            ScanRepo::App => self.head.clone(),
            ScanRepo::Dev => self.dev_head.clone(),
        }
    }
    fn commit_reachable(&mut self, repo: ScanRepo, sha: &str) -> bool {
        match repo {
            ScanRepo::App => self.reachable_app.contains(sha),
            ScanRepo::Dev => self.reachable_dev.contains(sha),
        }
    }
    fn changed_files_since(&mut self, repo: ScanRepo, from_sha: &str) -> Option<Vec<String>> {
        self.changed_calls.push((repo, from_sha.to_string()));
        match repo {
            ScanRepo::App => self.changed.clone(),
            ScanRepo::Dev => self.dev_changed.clone(),
        }
    }
    fn diff_since(&mut self, repo: ScanRepo, from_sha: &str) -> Option<String> {
        self.diff_calls.push((repo, from_sha.to_string()));
        match repo {
            ScanRepo::App => self.diff.clone(),
            ScanRepo::Dev => self.dev_diff.clone(),
        }
    }
    fn mechanical(&mut self, input: &MechanicalInput<'_>) -> MechanicalReport {
        self.mechanical_calls.push(RecordedMechanical {
            full: input.full,
            app_from: input.app.from_sha.to_string(),
            app_to: input.app.to_sha.to_string(),
            app_changed: input.app.changed_files.to_vec(),
            dev_from: input.dev.from_sha.to_string(),
            dev_to: input.dev.to_sha.to_string(),
            dev_changed: input.dev.changed_files.to_vec(),
        });
        self.mech.clone()
    }
    fn existing_ids(&mut self) -> Vec<String> {
        self.existing.clone()
    }
    fn open_topics(&mut self) -> Vec<String> {
        self.open_topics.clone()
    }
    fn run_audit(&mut self, prompt: &str) -> Option<String> {
        self.prompts.push(prompt.to_string());
        self.ai_reply.clone()
    }
    fn queue_high(&mut self, lane: &str, text: &str) -> (bool, String, String) {
        self.queued.push((lane.to_string(), text.to_string()));
        (
            true,
            format!("queued-{}", self.queued.len()),
            "queued".into(),
        )
    }
    fn open_asking_topic(&mut self, slug: &str, text: &str) -> bool {
        self.opened_topics
            .push((slug.to_string(), text.to_string()));
        true
    }
    fn places(&mut self) -> (String, String) {
        ("/tools".into(), "/repo".into())
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
}

#[test]
fn cargo_audit_and_deny_parsers_extract_cves_and_route_by_lockfile() {
    let audit_json = r#"{
        "vulnerabilities": {
            "list": [
                {
                    "advisory": {
                        "id": "RUSTSEC-2026-0001",
                        "package": "openssl",
                        "title": "Buffer overflow in parser",
                        "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"
                    },
                    "versions": { "patched": [">=0.10.66"] }
                }
            ]
        }
    }"#;
    let app = parse_cargo_audit(audit_json, "Cargo.lock");
    assert_eq!(app.len(), 1);
    assert_eq!(app[0].id, "RUSTSEC-2026-0001");
    assert_eq!(app[0].package, "openssl");
    assert_eq!(app[0].severity, "high");
    assert_eq!(app[0].patched, ">=0.10.66");
    assert_eq!(app[0].lane, "bugs");

    let dev = parse_cargo_audit(audit_json, "dev/board-window/Cargo.lock");
    assert_eq!(dev[0].lane, "tools");

    let deny_out = r#"{"type":"diagnostic","fields":{"severity":"error","code":"A001","message":"Detected security vulnerability","advisory":{"id":"RUSTSEC-2026-0002","package":"zip"}}}
{"type":"diagnostic","fields":{"severity":"warning","code":"A002","message":"ignored warning"}}"#;
    let denied = parse_cargo_deny(deny_out, "dev/cargo-slot/Cargo.lock");
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].id, "RUSTSEC-2026-0002");
    assert_eq!(denied[0].package, "zip");
    assert_eq!(denied[0].lane, "tools");
}

#[test]
fn gitleaks_parser_and_missing_binary_notices_work_gracefully() {
    let gl_json = r#"[{"RuleID":"github-pat","File":"crates/core/src/auth.rs","StartLine":42,"Description":"GitHub Personal Access Token","Commit":"deadbeef"}]"#;
    let secrets = parse_gitleaks(gl_json);
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].rule, "github-pat");
    assert_eq!(secrets[0].file, "crates/core/src/auth.rs");
    assert_eq!(secrets[0].line, 42);

    let mut tool = FakeTool::new();
    tool.add_file("/repo", "Cargo.lock", "");
    tool.responses.insert(
        "cargo audit".into(),
        ToolRun {
            missing: false,
            status: 101,
            stdout: String::new(),
            stderr: "error: no such command: `audit`".into(),
        },
    );
    tool.responses.insert(
        "gitleaks git".into(),
        ToolRun {
            missing: true,
            status: 127,
            stdout: String::new(),
            stderr: "not found".into(),
        },
    );
    let report = run_mechanical(
        &mut tool,
        &ScanPlan {
            repo: Path::new("/repo"),
            dev_repo: Path::new("/repo"),
            full: true,
            app: RepoDelta::default(),
            dev: RepoDelta::default(),
            gh_alerts_json: "",
        },
    );
    assert_eq!(report.missing_tools, vec!["cargo-audit", "gitleaks"]);
    assert_eq!(report.notices.len(), 2);
    assert!(report.notices[0].key.starts_with("security-missing-tool:"));
}

#[test]
fn static_and_workflow_scanners_flag_risks_and_ignore_clean_code() {
    let dirty_wf = "\
steps:
  - uses: actions/checkout@v4
  - uses: actions/cache@0c45773b623bea8c8e75f6c82b208c3cf94ea4f9
  - uses: ./local/action
";
    let wf_hits = scan_workflow(".github/workflows/ci.yml", dirty_wf);
    assert_eq!(wf_hits.len(), 1);
    assert_eq!(wf_hits[0].kind, "unpinned-action");
    assert_eq!(wf_hits[0].line, 2);
    assert_eq!(wf_hits[0].lane, "tools");

    let dirty_rs = "\
fn bad(input: &str) {
    unsafe { do_stuff(); }
    let _c = Client::builder().danger_accept_invalid_certs(true);
    let _s = Command::new(\"sh\").args([\"-c\", &format!(\"echo {input}\")]);
    let token_mode = 0o644;
}
";
    let rs_hits = scan_rust_file("crates/core/src/net.rs", dirty_rs);
    let kinds: Vec<&str> = rs_hits.iter().map(|h| h.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec![
            "unsafe-code",
            "invalid-certs",
            "shell-exec",
            "permissive-mode"
        ]
    );

    let clean_rs = "\
fn clean() {
    let token_mode = 0o600;
    let _s = Command::new(\"git\").args([\"status\"]);
}
";
    assert_eq!(scan_rust_file("crates/core/src/clean.rs", clean_rs), []);

    let diff = "\
+++ b/crates/core/src/net.rs
@@ -10,0 +11,2 @@
+    let _c = Client::builder().danger_accept_invalid_certs(true);
+    let ok = 1;
";
    let diff_hits = scan_rust_diff(diff);
    assert_eq!(diff_hits.len(), 1);
    assert_eq!(diff_hits[0].line, 11);
}

#[test]
fn repo_workflows_have_no_unpinned_actions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    for rel in [
        ".github/workflows/linux-check.yml",
        ".github/workflows/rust.yml",
    ] {
        let content = std::fs::read_to_string(root.join(rel)).unwrap();
        let unpinned: Vec<_> = scan_workflow(rel, &content)
            .into_iter()
            .filter(|h| h.kind == "unpinned-action")
            .collect();
        assert_eq!(unpinned, [], "{rel} has unpinned actions");
    }
}

#[test]
fn github_alerts_merge_and_ai_routing_dedupes_and_splits_bugs_tools_and_topics() {
    let alerts_json = r#"{"notices":[{"key":"gh:1","words":"Secret alert #1","url":"https://example/1","urgent":true}]}"#;
    let alerts = read_github_alerts(alerts_json);
    assert_eq!(alerts.len(), 1);

    let mut w = FakeWorld::new();
    w.existing = vec!["already-queued-vuln".into()];
    w.open_topics = vec!["already-open-topic".into()];
    w.mech.gh_alerts = alerts;
    w.ai_reply = Some(
        "\
ITEM bugs already-queued-vuln
**Dup vuln** *(S · bug)* In crates/core/src/a.rs:10.
END ITEM
ITEM bugs prompt-injection
**Escape untrusted PR title in prompt** *(M · bug)* Exploit at crates/features/reviews/src/prompt.rs:42 allows injecting instructions.
END ITEM
ITEM tools workflow-token
**Restrict workflow token scope** *(S · bug)* Excess write permission in .github/workflows/ci.yml:15.
END ITEM
ITEM bugs rejected-follows
**Bad follows** *(S · bug)* At crates/core/src/x.rs:5.
Follows: DECISIONS \"Something\"
END ITEM
TOPIC already-open-topic
# Dup topic
END TOPIC
TOPIC key-prompt-tradeoff
# Ask before trusting local hook
Option A: prompt every run. Option B: trust once per repo.
END TOPIC
READY security
"
        .into(),
    );

    let pass = SecurityEngine::pass(&mut w, true);
    assert!(pass.ran_full);
    assert_eq!(pass.queued, 2);
    assert_eq!(pass.topics, 1);
    assert_eq!(w.queued[0].0, "bugs");
    assert_eq!(w.queued[1].0, "tools");
    assert_eq!(w.opened_topics.len(), 1);
    assert_eq!(w.opened_topics[0].0, "key-prompt-tradeoff");
    assert!(w.opened_topics[0].1.contains("State: asking, high"));
    let saved = w.saved.expect("saved state");
    assert_eq!(saved.last_commit_sha, APP_SHA_1);
    assert_eq!(saved.last_full_at, w.now);
    assert_eq!(saved.summary.gh_alerts, 1);
    assert_eq!(saved.summary.ai_queued, 2);
    assert_eq!(saved.summary.ai_topics, 1);

    let parsed = SecurityEngine::parse_findings(w.ai_reply.as_deref().unwrap());
    assert!(matches!(parsed[0], AuditFinding::Item { .. }));
    assert!(w.prompts[0].contains("crates/features/guard/"));
    assert!(w.prompts[0].contains("crates/features/updates/"));

    let dir = std::env::temp_dir().join(format!("sec-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(SECURITY_FILE);
    write_state(&path, &saved).unwrap();
    let round = SecurityState::read(&path).unwrap();
    assert_eq!(round, saved);
    let _ = std::fs::remove_dir_all(&dir);

    let mut w2 = FakeWorld::new();
    w2.state.last_full_at = w2.now - DAY + 60;
    w2.state.last_commit_sha = APP_SHA_1.into();
    w2.head = APP_SHA_1.into();
    let skipped = SecurityEngine::pass(&mut w2, false);
    assert!(!skipped.ran_full && !skipped.ran_commit);
    assert_eq!(w2.prompts, Vec::<String>::new());
}

#[test]
fn formatted_mechanical_items_produce_distinct_slugs_and_queue_ids() {
    use prw_dev::cmds::securityscan::mechanical::{CveFinding, SecretFinding, StaticFinding};
    use prw_dev::queue::checks::Checks;
    use prw_dev::queue::text::slug_of;

    let hit_a = StaticFinding {
        kind: "unpinned-action".into(),
        file: ".github/workflows/linux-check.yml".into(),
        line: 116,
        detail: "GitHub Action `actions/checkout@v4` is not pinned".into(),
        lane: "tools",
    };
    let hit_b = StaticFinding {
        kind: "unpinned-action".into(),
        file: ".github/workflows/rust.yml".into(),
        line: 39,
        detail: "GitHub Action `actions/checkout@v4` is not pinned".into(),
        lane: "tools",
    };
    let (slug_a, text_a) = SecurityEngine::format_static_item(&hit_a, "2026-12-30");
    let (slug_b, text_b) = SecurityEngine::format_static_item(&hit_b, "2026-12-30");
    let id_a = slug_of(&Checks::title(&text_a));
    let id_b = slug_of(&Checks::title(&text_b));
    assert!(slug_a.len() <= 40 && slug_b.len() <= 40);
    assert!(id_a.len() <= 40 && id_b.len() <= 40);
    assert_ne!(slug_a, slug_b);
    assert_ne!(id_a, id_b);
    assert_eq!(slug_a, id_a);
    assert_eq!(slug_b, id_b);

    let cve_a = CveFinding {
        id: "RUSTSEC-2026-0001".into(),
        package: "openssl".into(),
        title: "Overflow".into(),
        severity: "high".into(),
        patched: ">=0.10.66".into(),
        lockfile: "Cargo.lock".into(),
        lane: "bugs",
    };
    let cve_b = CveFinding {
        id: "RUSTSEC-2026-0002".into(),
        package: "openssl".into(),
        title: "Use after free".into(),
        severity: "high".into(),
        patched: ">=0.10.67".into(),
        lockfile: "Cargo.lock".into(),
        lane: "bugs",
    };
    let cve_c = CveFinding {
        id: "RUSTSEC-2026-0001".into(),
        package: "openssl".into(),
        title: "Overflow".into(),
        severity: "high".into(),
        patched: ">=0.10.66".into(),
        lockfile: "dev/board-window/Cargo.lock".into(),
        lane: "tools",
    };
    let (cs_a, ct_a) = SecurityEngine::format_cve_item(&cve_a, "2026-12-30");
    let (cs_b, ct_b) = SecurityEngine::format_cve_item(&cve_b, "2026-12-30");
    let (cs_c, ct_c) = SecurityEngine::format_cve_item(&cve_c, "2026-12-30");
    let cid_a = slug_of(&Checks::title(&ct_a));
    let cid_b = slug_of(&Checks::title(&ct_b));
    let cid_c = slug_of(&Checks::title(&ct_c));
    assert_ne!(cs_a, cs_b);
    assert_ne!(cs_a, cs_c);
    assert_ne!(cid_a, cid_b);
    assert_ne!(cid_a, cid_c);
    assert_eq!(cs_a, cid_a);
    assert_eq!(cs_b, cid_b);
    assert_eq!(cs_c, cid_c);

    let sec_a = SecretFinding {
        rule: "github-pat".into(),
        file: "crates/core/src/auth.rs".into(),
        line: 42,
        description: "GitHub PAT".into(),
        commit: "abc".into(),
        lane: "bugs",
    };
    let sec_b = SecretFinding {
        rule: "github-pat".into(),
        file: "crates/core/src/sync.rs".into(),
        line: 18,
        description: "GitHub PAT".into(),
        commit: "def".into(),
        lane: "bugs",
    };
    let (ss_a, st_a) = SecurityEngine::format_secret_item(&sec_a, "2026-12-30");
    let (ss_b, st_b) = SecurityEngine::format_secret_item(&sec_b, "2026-12-30");
    let sid_a = slug_of(&Checks::title(&st_a));
    let sid_b = slug_of(&Checks::title(&st_b));
    assert_ne!(ss_a, ss_b);
    assert_ne!(sid_a, sid_b);
    assert_eq!(ss_a, sid_a);
    assert_eq!(ss_b, sid_b);

    let mut w = FakeWorld::new();
    w.mech.static_hits = vec![hit_a, hit_b];
    let pass = SecurityEngine::pass(&mut w, true);
    assert_eq!(pass.queued, 2);
    assert_eq!(w.queued.len(), 2);
}

#[test]
fn gitleaks_full_scan_uses_git_and_lockfiles_route_to_their_repo() {
    let mut tool = FakeTool::new();
    tool.add_file("/app-repo", "Cargo.lock", "");
    tool.add_file("/app-repo", "deny.toml", "");
    tool.add_file("/dev-repo", "dev/board-window/Cargo.lock", "");
    tool.add_file("/dev-repo", "dev/board-window/deny.toml", "");

    let _ = run_mechanical(
        &mut tool,
        &ScanPlan {
            repo: Path::new("/app-repo"),
            dev_repo: Path::new("/dev-repo"),
            full: true,
            app: RepoDelta::default(),
            dev: RepoDelta::default(),
            gh_alerts_json: "",
        },
    );

    let gitleaks_runs: Vec<&RecordedRun> = tool
        .runs
        .iter()
        .filter(|r| r.program == "gitleaks")
        .collect();
    assert_eq!(gitleaks_runs.len(), 2);
    assert_eq!(
        gitleaks_runs[0].args.first().map(String::as_str),
        Some("git")
    );
    assert!(!gitleaks_runs[0].args.iter().any(|a| a == "--no-git"));
    assert_eq!(gitleaks_runs[0].cwd, Path::new("/app-repo"));
    assert_eq!(
        gitleaks_runs[1].args.first().map(String::as_str),
        Some("git")
    );
    assert!(!gitleaks_runs[1].args.iter().any(|a| a == "--no-git"));
    assert_eq!(gitleaks_runs[1].cwd, Path::new("/dev-repo"));

    let app_audit = tool
        .runs
        .iter()
        .find(|r| r.program == "cargo" && r.args.iter().any(|a| a == "Cargo.lock"))
        .expect("app cargo audit");
    assert_eq!(app_audit.cwd, Path::new("/app-repo"));

    let dev_audit = tool
        .runs
        .iter()
        .find(|r| r.program == "cargo" && r.args.iter().any(|a| a == "dev/board-window/Cargo.lock"))
        .expect("dev cargo audit");
    assert_eq!(dev_audit.cwd, Path::new("/dev-repo"));

    let deny_cwds: Vec<&Path> = tool
        .runs
        .iter()
        .filter(|r| r.program == "cargo" && r.args.first().map(String::as_str) == Some("deny"))
        .map(|r| r.cwd.as_path())
        .collect();
    assert_eq!(
        deny_cwds,
        vec![
            Path::new("/app-repo"),
            Path::new("/dev-repo/dev/board-window")
        ]
    );
}

fn init_git_repo(dir: &Path, seed: &str) -> String {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    std::fs::create_dir_all(dir).unwrap();
    run(&["init", "-q", "-b", "main"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "commit.gpgsign", "false"]);
    std::fs::write(dir.join("README.md"), format!("{seed}\n")).unwrap();
    run(&["add", "."]);
    run(&["commit", "-q", "--no-verify", "-m", seed]);
    run(&["rev-parse", "HEAD"])
}

#[test]
fn failed_rev_parse_returns_empty_and_never_saves_origin_main_literal() {
    let failed = Ran {
        status: 128,
        stdout: "origin/main\n".into(),
        stderr: "fatal: ambiguous argument 'origin/main'".into(),
    };
    assert_eq!(parse_sha40(&failed), "");

    let non_hex = Ran {
        status: 0,
        stdout: "origin/main\n".into(),
        stderr: String::new(),
    };
    assert_eq!(parse_sha40(&non_hex), "");

    let good_sha = "0123456789abcdef0123456789abcdef01234567";
    let valid = Ran {
        status: 0,
        stdout: format!("{good_sha}\n"),
        stderr: String::new(),
    };
    assert_eq!(parse_sha40(&valid), good_sha);

    let root = std::env::temp_dir().join(format!("sec-bad-rev-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev_repo = root.join("pr-watch-dev");
    let tools = dev_repo.join("dev");
    init_git_repo(&app, "app-bad-rev");
    init_git_repo(&dev_repo, "dev-bad-rev");
    std::fs::create_dir_all(app.join("crates")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir_all(&tools).unwrap();

    let env = ShipEnv {
        lane: "tools".into(),
        ..ShipEnv::default()
    };
    let mut real = Real::at_with(&tools, &env);
    assert_eq!(real.origin_main_sha(ScanRepo::App), "");
    assert_eq!(real.origin_main_sha(ScanRepo::Dev), "");
    let _ = std::fs::remove_dir_all(&root);

    let mut fake = FakeWorld::new();
    fake.head = String::new();
    let pass = SecurityEngine::pass(&mut fake, true);
    assert!(pass.ran_full);
    assert_eq!(fake.saved.expect("saved").last_commit_sha, "");
}

#[test]
fn real_under_tools_lane_uses_app_repo_for_git_places_and_mechanical_scans() {
    let root = std::env::temp_dir().join(format!("sec-tools-lane-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev_repo = root.join("pr-watch-dev");
    let tools = dev_repo.join("dev");

    let app_sha = init_git_repo(&app, "app-seed");
    let dev_sha = init_git_repo(&dev_repo, "dev-seed");
    assert_ne!(app_sha, dev_sha);

    let status = Command::new("git")
        .arg("-C")
        .arg(&app)
        .args(["update-ref", "refs/remotes/origin/main", &app_sha])
        .status()
        .expect("update-ref");
    assert!(status.success());

    std::fs::create_dir_all(app.join("crates/core/src")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::write(app.join("Cargo.lock"), "app-lock\n").unwrap();
    std::fs::write(
        app.join("crates/core/src/bad.rs"),
        "fn x() { let _ = Client::builder().danger_accept_invalid_certs(true); }\n",
    )
    .unwrap();
    std::fs::create_dir_all(app.join(".github/workflows")).unwrap();
    std::fs::write(
        app.join(".github/workflows/ci.yml"),
        "steps:\n  - uses: actions/checkout@v4\n",
    )
    .unwrap();

    std::fs::create_dir_all(tools.join("board-window")).unwrap();
    std::fs::write(tools.join("board-window/Cargo.lock"), "dev-lock\n").unwrap();

    let env = ShipEnv {
        lane: "tools".into(),
        ..ShipEnv::default()
    };
    let mut real = Real::at_with(&tools, &env);
    let (got_tools, got_repo) = real.places();
    assert_eq!(Path::new(&got_tools), tools.as_path());
    assert_eq!(Path::new(&got_repo), app.as_path());
    assert_eq!(real.origin_main_sha(ScanRepo::App), app_sha);

    let rt = RealTool;
    assert!(rt.file_exists(&app, "Cargo.lock"));
    assert_eq!(
        rt.read_file(&app, "Cargo.lock").as_deref(),
        Some("app-lock\n")
    );
    assert!(rt.file_exists(&dev_repo, "dev/board-window/Cargo.lock"));
    assert_eq!(
        rt.read_file(&dev_repo, "dev/board-window/Cargo.lock")
            .as_deref(),
        Some("dev-lock\n")
    );
    assert_eq!(
        rt.list_files(&app, ".github/workflows", "yml"),
        vec![".github/workflows/ci.yml"]
    );
    assert_eq!(
        rt.list_files(&app, "crates", "rs"),
        vec!["crates/core/src/bad.rs"]
    );

    std::fs::remove_file(app.join("Cargo.lock")).unwrap();
    std::fs::remove_file(tools.join("board-window/Cargo.lock")).unwrap();
    let report = real.mechanical(&MechanicalInput {
        full: true,
        app: RepoDelta::default(),
        dev: RepoDelta::default(),
    });
    assert!(report
        .static_hits
        .iter()
        .any(|h| h.kind == "unpinned-action" && h.file == ".github/workflows/ci.yml"));
    assert!(report
        .static_hits
        .iter()
        .any(|h| h.kind == "invalid-certs" && h.file == "crates/core/src/bad.rs"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn augmented_path_prepends_homebrew_local_and_cargo_bin_and_finds_tools() {
    let root = std::env::temp_dir().join(format!("sec-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cargo_home = root.join("custom-cargo");
    let cargo_bin = cargo_home.join("bin");
    let home = root.join("home");
    let home_cargo_bin = home.join(".cargo/bin");
    std::fs::create_dir_all(&cargo_bin).unwrap();
    std::fs::create_dir_all(&home_cargo_bin).unwrap();
    let audit_bin = cargo_bin.join("fake-cargo-audit");
    let home_bin = home_cargo_bin.join("fake-home-audit");
    std::fs::write(&audit_bin, "#!/bin/sh\n").unwrap();
    std::fs::write(&home_bin, "#!/bin/sh\n").unwrap();

    let with_cargo_home = augmented_path(
        Some(OsStr::new("/usr/bin:/bin:/opt/homebrew/bin")),
        Some(cargo_home.as_os_str()),
        Some(home.as_os_str()),
    );
    let dirs: Vec<PathBuf> = std::env::split_paths(&with_cargo_home).collect();
    assert_eq!(
        dirs,
        vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            cargo_bin.clone(),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ]
    );
    assert!(program_exists_in("fake-cargo-audit", &with_cargo_home));
    assert_eq!(
        resolve_program_in("fake-cargo-audit", &with_cargo_home),
        Some(audit_bin)
    );
    assert!(!program_exists_in(
        "fake-cargo-audit",
        OsStr::new("/usr/bin:/bin")
    ));

    let with_home = augmented_path(
        Some(OsStr::new("/usr/bin:/bin")),
        None,
        Some(home.as_os_str()),
    );
    let home_dirs: Vec<PathBuf> = std::env::split_paths(&with_home).collect();
    assert_eq!(home_dirs[2], home_cargo_bin);
    assert!(program_exists_in("fake-home-audit", &with_home));

    let _ = std::fs::remove_dir_all(&root);
}

fn commit_file(dir: &Path, rel: &str, content: &str, msg: &str) -> String {
    let target = dir.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&target, content).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run(&["add", rel]);
    run(&["commit", "-q", "--no-verify", "-m", msg]);
    let sha = run(&["rev-parse", "HEAD"]);
    run(&["update-ref", "refs/remotes/origin/main", &sha]);
    sha
}

#[test]
fn invalid_or_unreachable_watermark_triggers_full_scan_instead_of_skipping() {
    let mut w = FakeWorld::new();
    w.state.last_full_at = w.now - 3600;
    w.state.last_commit_sha = "origin/main".into();
    w.head = APP_SHA_2.into();
    let pass = SecurityEngine::pass(&mut w, false);
    assert!(pass.ran_full);
    assert!(pass.ran_commit);
    assert_eq!(w.changed_calls, []);
    assert_eq!(w.diff_calls, []);
    assert_eq!(w.mechanical_calls.len(), 1);
    assert!(w.mechanical_calls[0].full);
    assert_eq!(w.mechanical_calls[0].app_from, "");
    assert_eq!(w.saved.expect("saved").last_commit_sha, APP_SHA_2);

    let mut unreach = FakeWorld::new();
    unreach.state.last_full_at = unreach.now - 3600;
    unreach.state.last_commit_sha = UNREACHABLE_SHA.into();
    unreach.head = APP_SHA_2.into();
    let pass_unreach = SecurityEngine::pass(&mut unreach, false);
    assert!(pass_unreach.ran_full);
    assert_eq!(unreach.changed_calls, []);
    assert_eq!(unreach.diff_calls, []);
    assert!(unreach.mechanical_calls[0].full);
    assert_eq!(unreach.saved.expect("saved").last_commit_sha, APP_SHA_2);

    let mut diff_fail = FakeWorld::new();
    diff_fail.state.last_full_at = diff_fail.now - 3600;
    diff_fail.state.last_commit_sha = APP_SHA_1.into();
    diff_fail.head = APP_SHA_2.into();
    diff_fail.reachable_app.insert(APP_SHA_1.into());
    diff_fail.changed = None;
    let pass_fail = SecurityEngine::pass(&mut diff_fail, false);
    assert!(pass_fail.ran_full);
    assert!(diff_fail.mechanical_calls[0].full);
    assert_eq!(diff_fail.mechanical_calls[0].app_from, "");

    let mut tool = FakeTool::new();
    tool.add_file("/app-repo", "Cargo.lock", "");
    tool.add_file(
        "/app-repo",
        ".github/workflows/ci.yml",
        "steps:\n  - uses: actions/checkout@v4\n",
    );
    tool.add_file(
        "/app-repo",
        "crates/core/src/net.rs",
        "fn x() { let _ = Client::builder().danger_accept_invalid_certs(true); }\n",
    );
    let report = run_mechanical(
        &mut tool,
        &ScanPlan {
            repo: Path::new("/app-repo"),
            dev_repo: Path::new("/app-repo"),
            full: false,
            app: RepoDelta {
                from_sha: "origin/main",
                to_sha: APP_SHA_2,
                changed_files: &[],
                diff: "",
            },
            dev: RepoDelta::default(),
            gh_alerts_json: "",
        },
    );
    assert!(report
        .static_hits
        .iter()
        .any(|h| h.kind == "unpinned-action" && h.file == ".github/workflows/ci.yml"));
    assert!(report
        .static_hits
        .iter()
        .any(|h| h.kind == "invalid-certs" && h.file == "crates/core/src/net.rs"));
    let gl = tool
        .runs
        .iter()
        .find(|r| r.program == "gitleaks")
        .expect("gitleaks ran");
    assert!(!gl.args.iter().any(|a| a == "--log-opts"));

    let root = std::env::temp_dir().join(format!("sec-watermark-git-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev_repo = root.join("pr-watch-dev");
    let tools = dev_repo.join("dev");
    let app_sha1 = init_git_repo(&app, "app-1");
    let _dev_sha1 = init_git_repo(&dev_repo, "dev-1");
    std::fs::create_dir_all(app.join("crates")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir_all(&tools).unwrap();
    let app_sha2 = commit_file(&app, "crates/lib.rs", "pub fn a() {}\n", "add lib");
    assert_ne!(app_sha1, app_sha2);

    let env = ShipEnv {
        lane: "tools".into(),
        ..ShipEnv::default()
    };
    let mut real = Real::at_with(&tools, &env);
    assert!(!real.commit_reachable(ScanRepo::App, "origin/main"));
    assert!(!real.commit_reachable(ScanRepo::App, UNREACHABLE_SHA));
    assert!(real.commit_reachable(ScanRepo::App, &app_sha1));
    assert!(real
        .changed_files_since(ScanRepo::App, "origin/main")
        .is_none());
    assert!(real.diff_since(ScanRepo::App, "origin/main").is_none());
    assert!(real
        .changed_files_since(ScanRepo::App, UNREACHABLE_SHA)
        .is_none());
    assert!(real.diff_since(ScanRepo::App, UNREACHABLE_SHA).is_none());
    assert_eq!(
        real.changed_files_since(ScanRepo::App, &app_sha1),
        Some(vec!["crates/lib.rs".to_string()])
    );
    assert!(real
        .diff_since(ScanRepo::App, &app_sha1)
        .expect("diff")
        .contains("pub fn a()"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dev_repo_commits_secrets_workflows_and_lockfiles_are_scanned() {
    let mut tool = FakeTool::new();
    tool.add_file("/dev-repo", "dev/board-window/Cargo.lock", "");
    tool.add_file(
        "/dev-repo",
        ".github/workflows/dev-ci.yml",
        "steps:\n  - uses: actions/checkout@v4\n",
    );
    let dev_audit_json = r#"{"vulnerabilities":{"list":[{"advisory":{"id":"RUSTSEC-2026-0099","package":"hyper","title":"Dev lock vuln","severity":"high"},"versions":{"patched":[">=1.0.1"]}}]}}"#;
    tool.cwd_responses.insert(
        (PathBuf::from("/dev-repo"), "cargo audit".into()),
        ToolRun {
            missing: false,
            status: 1,
            stdout: dev_audit_json.into(),
            stderr: String::new(),
        },
    );
    let dev_gl_json = r#"[{"RuleID":"github-pat","File":"scripts/leak.sh","StartLine":7,"Description":"Leaked PAT","Commit":"abcdef12"}]"#;
    tool.cwd_responses.insert(
        (PathBuf::from("/dev-repo"), "gitleaks git".into()),
        ToolRun {
            missing: false,
            status: 1,
            stdout: dev_gl_json.into(),
            stderr: String::new(),
        },
    );

    let dev_changed = vec![
        "dev/board-window/Cargo.lock".to_string(),
        ".github/workflows/dev-ci.yml".to_string(),
    ];
    let inc = run_mechanical(
        &mut tool,
        &ScanPlan {
            repo: Path::new("/app-repo"),
            dev_repo: Path::new("/dev-repo"),
            full: false,
            app: RepoDelta {
                from_sha: APP_SHA_1,
                to_sha: APP_SHA_1,
                changed_files: &[],
                diff: "",
            },
            dev: RepoDelta {
                from_sha: DEV_SHA_1,
                to_sha: DEV_SHA_2,
                changed_files: &dev_changed,
                diff: "",
            },
            gh_alerts_json: "",
        },
    );
    assert_eq!(inc.cves.len(), 1);
    assert_eq!(inc.cves[0].id, "RUSTSEC-2026-0099");
    assert_eq!(inc.cves[0].lane, "tools");
    assert_eq!(inc.secrets.len(), 1);
    assert_eq!(inc.secrets[0].file, "pr-watch-dev/scripts/leak.sh");
    assert_eq!(inc.secrets[0].lane, "tools");
    assert_eq!(inc.static_hits.len(), 1);
    assert_eq!(inc.static_hits[0].kind, "unpinned-action");
    assert_eq!(
        inc.static_hits[0].file,
        "pr-watch-dev/.github/workflows/dev-ci.yml"
    );
    assert_eq!(inc.static_hits[0].lane, "tools");
    let dev_gl_run = tool
        .runs
        .iter()
        .find(|r| r.program == "gitleaks" && r.cwd == Path::new("/dev-repo"))
        .expect("dev gitleaks ran");
    assert!(dev_gl_run
        .args
        .iter()
        .any(|a| a == &format!("{DEV_SHA_1}..{DEV_SHA_2}")));
    assert!(!tool
        .runs
        .iter()
        .any(|r| r.program == "gitleaks" && r.cwd == Path::new("/app-repo")));

    let mut full_tool = FakeTool::new();
    full_tool.add_file(
        "/app-repo",
        ".github/workflows/linux-check.yml",
        "steps:\n  - uses: actions/checkout@v4\n",
    );
    full_tool.add_file(
        "/dev-repo",
        ".github/workflows/linux-check.yml",
        "steps:\n  - uses: actions/checkout@v4\n",
    );
    let both = run_mechanical(
        &mut full_tool,
        &ScanPlan {
            repo: Path::new("/app-repo"),
            dev_repo: Path::new("/dev-repo"),
            full: true,
            app: RepoDelta::default(),
            dev: RepoDelta::default(),
            gh_alerts_json: "",
        },
    );
    assert_eq!(both.static_hits.len(), 2);
    let (slug_app, _) = SecurityEngine::format_static_item(&both.static_hits[0], "2026-12-30");
    let (slug_dev, _) = SecurityEngine::format_static_item(&both.static_hits[1], "2026-12-30");
    assert_ne!(slug_app, slug_dev);

    let mut w = FakeWorld::new();
    w.state.last_full_at = w.now - 3600;
    w.state.last_commit_sha = APP_SHA_1.into();
    w.state.last_dev_commit_sha = DEV_SHA_1.into();
    w.head = APP_SHA_1.into();
    w.dev_head = DEV_SHA_2.into();
    w.reachable_dev.insert(DEV_SHA_1.into());
    w.dev_changed = Some(vec![".github/workflows/dev-ci.yml".into()]);
    w.dev_diff = Some("+  - uses: actions/checkout@v4\n".into());
    w.mech = inc;
    let pass = SecurityEngine::pass(&mut w, false);
    assert!(pass.ran_commit);
    assert!(!pass.ran_full);
    assert_eq!(w.changed_calls, vec![(ScanRepo::Dev, DEV_SHA_1.into())]);
    assert_eq!(w.diff_calls, vec![(ScanRepo::Dev, DEV_SHA_1.into())]);
    assert_eq!(w.mechanical_calls[0].dev_from, DEV_SHA_1);
    assert_eq!(w.mechanical_calls[0].dev_to, DEV_SHA_2);
    assert!(w.prompts[0].contains(&format!("pr-watch-dev {DEV_SHA_1}..{DEV_SHA_2}")));
    assert!(w.prompts[0].contains("actions/checkout@v4"));
    assert_eq!(w.queued.len(), 3);
    assert!(w.queued.iter().all(|(lane, _)| lane == "tools"));
    let saved = w.saved.expect("saved");
    assert_eq!(saved.last_commit_sha, APP_SHA_1);
    assert_eq!(saved.last_dev_commit_sha, DEV_SHA_2);
    let tip = saved.summary_tip(&jiff::Zoned::now());
    assert!(tip.contains(&DEV_SHA_2[..12]), "{tip}");

    let mut bad_dev = FakeWorld::new();
    bad_dev.state.last_full_at = bad_dev.now - 3600;
    bad_dev.state.last_commit_sha = APP_SHA_1.into();
    bad_dev.state.last_dev_commit_sha = String::new();
    bad_dev.head = APP_SHA_1.into();
    bad_dev.dev_head = DEV_SHA_2.into();
    let recovered = SecurityEngine::pass(&mut bad_dev, false);
    assert!(recovered.ran_full);
    assert!(bad_dev.mechanical_calls[0].full);
    assert_eq!(bad_dev.saved.expect("saved").last_dev_commit_sha, DEV_SHA_2);

    let root = std::env::temp_dir().join(format!("sec-dev-repo-git-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev_repo = root.join("pr-watch-dev");
    let tools = dev_repo.join("dev");
    let app_sha = init_git_repo(&app, "app-seed");
    let dev_sha1 = init_git_repo(&dev_repo, "dev-seed");
    let status = Command::new("git")
        .arg("-C")
        .arg(&app)
        .args(["update-ref", "refs/remotes/origin/main", &app_sha])
        .status()
        .expect("update-ref");
    assert!(status.success());
    std::fs::create_dir_all(app.join("crates")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir_all(&tools).unwrap();

    let dev_sha2 = commit_file(
        &dev_repo,
        ".github/workflows/dev-ci.yml",
        "steps:\n  - uses: actions/checkout@v4\n",
        "add unpinned dev workflow",
    );

    let env = ShipEnv {
        lane: "tools".into(),
        ..ShipEnv::default()
    };
    let mut real = Real::at_with(&tools, &env);
    assert_eq!(real.origin_main_sha(ScanRepo::Dev), dev_sha2);
    assert!(real.commit_reachable(ScanRepo::Dev, &dev_sha1));
    assert!(!real.commit_reachable(ScanRepo::Dev, UNREACHABLE_SHA));
    let changed = real
        .changed_files_since(ScanRepo::Dev, &dev_sha1)
        .expect("dev changed");
    assert_eq!(changed, vec![".github/workflows/dev-ci.yml"]);
    assert!(real
        .diff_since(ScanRepo::Dev, &dev_sha1)
        .expect("dev diff")
        .contains("actions/checkout@v4"));

    let report = real.mechanical(&MechanicalInput {
        full: false,
        app: RepoDelta {
            from_sha: &app_sha,
            to_sha: &app_sha,
            changed_files: &[],
            diff: "",
        },
        dev: RepoDelta {
            from_sha: &dev_sha1,
            to_sha: &dev_sha2,
            changed_files: &changed,
            diff: "",
        },
    });
    assert!(report
        .static_hits
        .iter()
        .any(|h| h.kind == "unpinned-action"
            && h.file == "pr-watch-dev/.github/workflows/dev-ci.yml"
            && h.lane == "tools"));

    let _ = std::fs::remove_dir_all(&root);
}
