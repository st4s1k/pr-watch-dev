use prw_dev::cmds::securityscan::audit::{AuditFinding, SecurityEngine, SecurityWorld};
use prw_dev::cmds::securityscan::mechanical::{
    parse_cargo_audit, parse_cargo_deny, parse_gitleaks, read_github_alerts, run_mechanical,
    scan_rust_diff, scan_rust_file, scan_workflow, MechanicalReport, MechanicalTool, ScanPlan,
    ToolRun,
};
use prw_dev::cmds::securityscan::state::{write_state, SecurityState, SECURITY_FILE};
use prw_dev::reader::jobclock::DAY;
use std::collections::BTreeMap;
use std::path::Path;

struct FakeTool {
    runs: Vec<(String, Vec<String>)>,
    files: BTreeMap<String, String>,
    responses: BTreeMap<String, ToolRun>,
}

impl FakeTool {
    fn new() -> Self {
        Self {
            runs: vec![],
            files: BTreeMap::new(),
            responses: BTreeMap::new(),
        }
    }
}

impl MechanicalTool for FakeTool {
    fn run_tool(&mut self, program: &str, args: &[&str], _cwd: &Path) -> ToolRun {
        self.runs.push((
            program.to_string(),
            args.iter().map(|s| (*s).to_string()).collect(),
        ));
        let key = format!("{program} {}", args.first().copied().unwrap_or(""));
        self.responses.get(&key).cloned().unwrap_or(ToolRun {
            missing: false,
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn file_exists(&self, rel: &str) -> bool {
        self.files.contains_key(rel)
    }

    fn read_file(&self, rel: &str) -> Option<String> {
        self.files.get(rel).cloned()
    }

    fn list_files(&self, prefix: &str, ext: &str) -> Vec<String> {
        let dot_ext = format!(".{ext}");
        self.files
            .keys()
            .filter(|k| k.starts_with(prefix) && k.ends_with(&dot_ext))
            .cloned()
            .collect()
    }
}

struct FakeWorld {
    now: i64,
    paused: bool,
    state: SecurityState,
    saved: Option<SecurityState>,
    head: String,
    changed: Vec<String>,
    diff: String,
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
            head: "abc123456789".into(),
            changed: vec![],
            diff: String::new(),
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
    fn origin_main_sha(&mut self) -> String {
        self.head.clone()
    }
    fn changed_files_since(&mut self, _from_sha: &str) -> Vec<String> {
        self.changed.clone()
    }
    fn diff_since(&mut self, _from_sha: &str) -> String {
        self.diff.clone()
    }
    fn mechanical(
        &mut self,
        _full: bool,
        _from_sha: &str,
        _changed: &[String],
        _diff: &str,
    ) -> MechanicalReport {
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
    tool.files.insert("Cargo.lock".into(), String::new());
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
        "gitleaks detect".into(),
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
            full: true,
            from_sha: "",
            changed_files: &[],
            diff: "",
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
    assert_eq!(saved.last_commit_sha, "abc123456789");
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
    w2.state.last_commit_sha = "same".into();
    w2.head = "same".into();
    let skipped = SecurityEngine::pass(&mut w2, false);
    assert!(!skipped.ran_full && !skipped.ran_commit);
    assert_eq!(w2.prompts, Vec::<String>::new());
}
