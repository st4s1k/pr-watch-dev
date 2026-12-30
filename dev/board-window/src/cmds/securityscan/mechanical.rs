use crate::watchdog::alerts::{AlertNotice, AlertState};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

pub const WORKSPACE_LOCKS: [&str; 4] = [
    "Cargo.lock",
    "dev/board-window/Cargo.lock",
    "dev/ticketboard/crates/ticketboard/Cargo.lock",
    "dev/cargo-slot/Cargo.lock",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CveFinding {
    pub id: String,
    pub package: String,
    pub title: String,
    pub severity: String,
    pub patched: String,
    pub lockfile: String,
    pub lane: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretFinding {
    pub rule: String,
    pub file: String,
    pub line: u64,
    pub description: String,
    pub commit: String,
    pub lane: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticFinding {
    pub kind: String,
    pub file: String,
    pub line: u64,
    pub detail: String,
    pub lane: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MechanicalReport {
    pub cves: Vec<CveFinding>,
    pub secrets: Vec<SecretFinding>,
    pub static_hits: Vec<StaticFinding>,
    pub gh_alerts: Vec<AlertNotice>,
    pub missing_tools: Vec<String>,
    pub notices: Vec<AlertNotice>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolRun {
    pub missing: bool,
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub trait MechanicalTool {
    fn run_tool(&mut self, program: &str, args: &[&str], cwd: &Path) -> ToolRun;
    fn file_exists(&self, root: &Path, rel: &str) -> bool;
    fn read_file(&self, root: &Path, rel: &str) -> Option<String>;
    fn list_files(&self, root: &Path, prefix: &str, ext: &str) -> Vec<String>;
}

pub fn lane_for_path(path: &str) -> &'static str {
    if path.starts_with("dev/") || path.starts_with(".github/") || path.starts_with("pr-watch-dev/")
    {
        "tools"
    } else {
        "bugs"
    }
}

pub fn parse_cargo_audit(json: &str, lockfile: &str) -> Vec<CveFinding> {
    let Ok(val) = serde_json::from_str::<Value>(json) else {
        return vec![];
    };
    let Some(list) = val["vulnerabilities"]["list"].as_array() else {
        return vec![];
    };
    let lane = lane_for_path(lockfile);
    list.iter()
        .filter_map(|entry| {
            let adv = entry.get("advisory")?;
            let id = adv["id"].as_str()?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let package = adv["package"]
                .as_str()
                .or_else(|| entry["package"]["name"].as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let title = adv["title"].as_str().unwrap_or("").trim().to_string();
            let severity = severity_from_advisory(adv);
            let patched = entry["versions"]["patched"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            Some(CveFinding {
                id,
                package,
                title,
                severity,
                patched,
                lockfile: lockfile.to_string(),
                lane,
            })
        })
        .collect()
}

fn severity_from_advisory(adv: &Value) -> String {
    if let Some(sev) = adv["severity"].as_str().filter(|s| !s.is_empty()) {
        return sev.to_lowercase();
    }
    if let Some(cvss) = adv["cvss"].as_str() {
        if cvss.contains("/C:H") || cvss.contains("/I:H") || cvss.contains("/A:H") {
            return "high".to_string();
        }
    }
    "moderate".to_string()
}

pub fn parse_cargo_deny(output: &str, lockfile: &str) -> Vec<CveFinding> {
    let lane = lane_for_path(lockfile);
    let mut out = Vec::new();
    for line in output.lines() {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if val["type"].as_str() != Some("diagnostic") {
            continue;
        }
        let fields = &val["fields"];
        let severity = fields["severity"].as_str().unwrap_or("warning");
        if severity != "error" {
            continue;
        }
        let code = fields["code"].as_str().unwrap_or("cargo-deny").trim();
        let message = fields["message"].as_str().unwrap_or("").trim();
        if message.is_empty() {
            continue;
        }
        let advisory_id = fields["advisory"]["id"]
            .as_str()
            .unwrap_or(code)
            .to_string();
        let package = fields["advisory"]["package"]
            .as_str()
            .unwrap_or("")
            .to_string();
        out.push(CveFinding {
            id: advisory_id,
            package,
            title: message.to_string(),
            severity: "high".to_string(),
            patched: String::new(),
            lockfile: lockfile.to_string(),
            lane,
        });
    }
    out
}

pub fn parse_gitleaks(json: &str) -> Vec<SecretFinding> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return vec![];
    };
    items
        .into_iter()
        .filter_map(|item| {
            let rule = item["RuleID"]
                .as_str()
                .or_else(|| item["rule"].as_str())?
                .trim()
                .to_string();
            let file = item["File"]
                .as_str()
                .or_else(|| item["file"].as_str())?
                .trim()
                .to_string();
            if rule.is_empty() || file.is_empty() {
                return None;
            }
            let line = item["StartLine"]
                .as_u64()
                .or_else(|| item["line"].as_u64())
                .unwrap_or(1);
            let description = item["Description"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();
            let commit = item["Commit"].as_str().unwrap_or("").trim().to_string();
            let lane = lane_for_path(&file);
            Some(SecretFinding {
                rule,
                file,
                line,
                description,
                commit,
                lane,
            })
        })
        .collect()
}

pub fn is_sha40(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn scan_workflow(path: &str, content: &str) -> Vec<StaticFinding> {
    let mut hits = Vec::new();
    for (idx, raw) in content.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let rest = trimmed.strip_prefix('-').map_or(trimmed, str::trim_start);
        let Some(after) = rest.strip_prefix("uses:") else {
            continue;
        };
        let value = after
            .split('#')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches(|c| c == '\'' || c == '"');
        if value.is_empty() || value.starts_with("./") || value.starts_with("docker://") {
            continue;
        }
        let pinned = value
            .split_once('@')
            .is_some_and(|(_, reference)| is_sha40(reference));
        if !pinned {
            hits.push(StaticFinding {
                kind: "unpinned-action".to_string(),
                file: path.to_string(),
                line: (idx as u64) + 1,
                detail: format!("GitHub Action `{value}` is not pinned to a 40-char commit SHA"),
                lane: "tools",
            });
        }
    }
    hits
}

fn check_rust_line(path: &str, line_no: u64, raw: &str, out: &mut Vec<StaticFinding>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let lane = lane_for_path(path);
    if trimmed.contains("danger_accept_invalid_certs") {
        out.push(StaticFinding {
            kind: "invalid-certs".to_string(),
            file: path.to_string(),
            line: line_no,
            detail: "TLS certificate validation disabled via danger_accept_invalid_certs"
                .to_string(),
            lane,
        });
    }
    if has_unsafe_token(trimmed) {
        out.push(StaticFinding {
            kind: "unsafe-code".to_string(),
            file: path.to_string(),
            line: line_no,
            detail: "unsafe block or function in shipped crate".to_string(),
            lane,
        });
    }
    if has_shell_command_injection_risk(trimmed) {
        out.push(StaticFinding {
            kind: "shell-exec".to_string(),
            file: path.to_string(),
            line: line_no,
            detail: "sh -c invocation with non-literal command string".to_string(),
            lane,
        });
    }
    if has_permissive_mode(trimmed) {
        out.push(StaticFinding {
            kind: "permissive-mode".to_string(),
            file: path.to_string(),
            line: line_no,
            detail: "overly permissive file mode (0o644/0o666/0o777) on sensitive state or token"
                .to_string(),
            lane,
        });
    }
}

fn has_unsafe_token(line: &str) -> bool {
    let mut rest = line;
    while let Some(pos) = rest.find("unsafe") {
        let before_ok = pos == 0
            || !rest.as_bytes()[pos - 1].is_ascii_alphanumeric()
                && rest.as_bytes()[pos - 1] != b'_';
        let after = &rest[pos + "unsafe".len()..];
        let after_ok = after
            .as_bytes()
            .first()
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_');
        if before_ok && after_ok {
            let trimmed_after = after.trim_start();
            if trimmed_after.starts_with('{')
                || trimmed_after.starts_with("fn ")
                || trimmed_after.starts_with("impl ")
                || trimmed_after.starts_with("trait ")
            {
                return true;
            }
        }
        rest = after;
    }
    false
}

fn has_shell_command_injection_risk(line: &str) -> bool {
    let mentions_sh =
        line.contains("\"sh\"") || line.contains("\"/bin/sh\"") || line.contains("sh -c");
    let mentions_dash_c = line.contains("\"-c\"") || line.contains("sh -c");
    if !(mentions_sh && mentions_dash_c) {
        return false;
    }
    line.contains("format!")
        || line.contains('&')
        || line.contains(", cmd")
        || line.contains(", script")
}

fn has_permissive_mode(line: &str) -> bool {
    let has_mode = line.contains("0o644") || line.contains("0o666") || line.contains("0o777");
    if !has_mode {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("secret")
        || lower.contains("key")
        || lower.contains("auth")
        || lower.contains("state")
        || lower.contains("mode")
        || lower.contains("perm")
}

pub fn scan_rust_file(path: &str, content: &str) -> Vec<StaticFinding> {
    if !path.starts_with("crates/")
        || !Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
        || path.contains("/tests/")
    {
        return vec![];
    }
    let mut hits = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        check_rust_line(path, (idx as u64) + 1, line, &mut hits);
    }
    hits
}

pub fn scan_rust_diff(diff: &str) -> Vec<StaticFinding> {
    let mut hits = Vec::new();
    let mut file = String::new();
    let mut line_no: u64 = 0;
    for raw in diff.lines() {
        if let Some(path) = raw.strip_prefix("+++ b/") {
            file = path.trim().to_string();
            line_no = 0;
            continue;
        }
        if let Some(hunk) = raw.strip_prefix("@@ ") {
            if let Some(plus) = hunk.split_whitespace().find(|p| p.starts_with('+')) {
                let start = plus
                    .trim_start_matches('+')
                    .split(',')
                    .next()
                    .unwrap_or("0");
                line_no = start.parse::<u64>().unwrap_or(0);
            }
            continue;
        }
        if file.is_empty()
            || !file.starts_with("crates/")
            || !Path::new(&file)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
            || file.contains("/tests/")
        {
            continue;
        }
        if let Some(added) = raw.strip_prefix('+') {
            if !raw.starts_with("+++") {
                check_rust_line(&file, line_no.max(1), added, &mut hits);
                line_no += 1;
            }
        } else if !raw.starts_with('-') {
            line_no += 1;
        }
    }
    hits
}

pub fn read_github_alerts(text: &str) -> Vec<AlertNotice> {
    if text.trim().is_empty() {
        return vec![];
    }
    AlertState::of(text).notices
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RepoDelta<'a> {
    pub from_sha: &'a str,
    pub to_sha: &'a str,
    pub changed_files: &'a [String],
    pub diff: &'a str,
}

pub struct ScanPlan<'a> {
    pub repo: &'a Path,
    pub dev_repo: &'a Path,
    pub full: bool,
    pub app: RepoDelta<'a>,
    pub dev: RepoDelta<'a>,
    pub gh_alerts_json: &'a str,
}

impl ScanPlan<'_> {
    pub fn root_for(&self, rel: &str) -> &Path {
        if rel.starts_with("dev/") {
            self.dev_repo
        } else {
            self.repo
        }
    }
}

fn dev_reported_path(path: &str) -> String {
    if path.starts_with("dev/") || path.starts_with("pr-watch-dev/") {
        path.to_string()
    } else {
        format!("pr-watch-dev/{path}")
    }
}

fn run_gitleaks(
    tool: &mut dyn MechanicalTool,
    root: &Path,
    full: bool,
    delta: &RepoDelta<'_>,
    is_dev: bool,
) -> Result<Vec<SecretFinding>, ()> {
    let res = if full {
        tool.run_tool(
            "gitleaks",
            &[
                "git",
                "--log-level",
                "error",
                "--report-format",
                "json",
                "--report-path",
                "-",
                "--no-banner",
            ],
            root,
        )
    } else {
        if is_sha40(delta.to_sha) && delta.from_sha == delta.to_sha {
            return Ok(vec![]);
        }
        let to = if is_sha40(delta.to_sha) {
            delta.to_sha
        } else {
            "HEAD"
        };
        let range = format!("{}..{to}", delta.from_sha);
        tool.run_tool(
            "gitleaks",
            &[
                "git",
                "--log-level",
                "error",
                "--log-opts",
                &range,
                "--report-format",
                "json",
                "--report-path",
                "-",
                "--no-banner",
            ],
            root,
        )
    };
    if res.missing {
        return Err(());
    }
    let mut secrets = parse_gitleaks(&res.stdout);
    if is_dev {
        for secret in &mut secrets {
            secret.lane = "tools";
            secret.file = dev_reported_path(&secret.file);
        }
    }
    Ok(secrets)
}

fn scan_repo_workflows(
    tool: &dyn MechanicalTool,
    root: &Path,
    full: bool,
    changed_files: &[String],
    is_dev: bool,
) -> Vec<StaticFinding> {
    let workflows: Vec<String> = if full {
        tool.list_files(root, ".github/workflows", "yml")
    } else {
        changed_files
            .iter()
            .filter(|f| {
                f.starts_with(".github/workflows/")
                    && Path::new(f)
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("yml"))
            })
            .cloned()
            .collect()
    };
    let mut hits = Vec::new();
    for wf in workflows {
        if let Some(content) = tool.read_file(root, &wf) {
            let label = if is_dev { dev_reported_path(&wf) } else { wf };
            hits.extend(scan_workflow(&label, &content));
        }
    }
    hits
}

pub fn run_mechanical(tool: &mut dyn MechanicalTool, plan: &ScanPlan<'_>) -> MechanicalReport {
    let mut report = MechanicalReport {
        gh_alerts: read_github_alerts(plan.gh_alerts_json),
        ..MechanicalReport::default()
    };
    let mut missing = BTreeSet::new();

    let dev_separate = plan.dev_repo != plan.repo;
    let app_full = plan.full || !is_sha40(plan.app.from_sha);
    let dev_full =
        plan.full || (dev_separate && !is_sha40(plan.dev.from_sha)) || (!dev_separate && app_full);

    let lockfiles: Vec<&str> = WORKSPACE_LOCKS
        .iter()
        .copied()
        .filter(|lock| {
            let root = plan.root_for(lock);
            if !tool.file_exists(root, lock) {
                return false;
            }
            if dev_separate && lock.starts_with("dev/") {
                dev_full || plan.dev.changed_files.iter().any(|c| c == lock)
            } else {
                app_full || plan.app.changed_files.iter().any(|c| c == lock)
            }
        })
        .collect();

    let mut audit_missing = false;
    for lock in &lockfiles {
        let lock_root = plan.root_for(lock);
        if !audit_missing {
            let res = tool.run_tool("cargo", &["audit", "--json", "-f", lock], lock_root);
            if res.missing || is_cargo_subcommand_missing(&res) {
                audit_missing = true;
                missing.insert("cargo-audit".to_string());
            } else {
                report.cves.extend(parse_cargo_audit(&res.stdout, lock));
            }
        }
        let dir = Path::new(lock)
            .parent()
            .filter(|p| !p.as_os_str().is_empty());
        let deny_toml = dir.map_or_else(
            || "deny.toml".to_string(),
            |p| format!("{}/deny.toml", p.display()),
        );
        if tool.file_exists(lock_root, &deny_toml) {
            let workdir = dir.map_or_else(|| lock_root.to_path_buf(), |p| lock_root.join(p));
            let res = tool.run_tool(
                "cargo",
                &[
                    "deny",
                    "--format",
                    "json",
                    "check",
                    "advisories",
                    "bans",
                    "sources",
                ],
                &workdir,
            );
            if !res.missing && !is_cargo_subcommand_missing(&res) {
                report.cves.extend(parse_cargo_deny(&res.stdout, lock));
            }
        }
    }

    let mut gitleaks_missing = false;
    if let Ok(secrets) = run_gitleaks(tool, plan.repo, app_full, &plan.app, false) {
        report.secrets.extend(secrets);
    } else {
        gitleaks_missing = true;
        missing.insert("gitleaks".to_string());
    }
    if dev_separate && !gitleaks_missing {
        if let Ok(secrets) = run_gitleaks(tool, plan.dev_repo, dev_full, &plan.dev, true) {
            report.secrets.extend(secrets);
        } else {
            missing.insert("gitleaks".to_string());
        }
    }

    report.static_hits.extend(scan_repo_workflows(
        tool,
        plan.repo,
        app_full,
        plan.app.changed_files,
        false,
    ));
    if dev_separate {
        report.static_hits.extend(scan_repo_workflows(
            tool,
            plan.dev_repo,
            dev_full,
            plan.dev.changed_files,
            true,
        ));
    }

    if app_full {
        for rs in tool.list_files(plan.repo, "crates", "rs") {
            if let Some(content) = tool.read_file(plan.repo, &rs) {
                report.static_hits.extend(scan_rust_file(&rs, &content));
            }
        }
    } else {
        report.static_hits.extend(scan_rust_diff(plan.app.diff));
    }

    for name in missing {
        report.notices.push(AlertNotice {
            key: format!("security-missing-tool:{name}"),
            words: format!(
                "Security scanner: optional tool `{name}` is not installed; install it to enable that check."
            ),
            url: None,
            urgent: false,
        });
        report.missing_tools.push(name);
    }

    report
}

fn is_cargo_subcommand_missing(res: &ToolRun) -> bool {
    let lower = res.stderr.to_ascii_lowercase();
    lower.contains("no such command") || lower.contains("not found")
}
