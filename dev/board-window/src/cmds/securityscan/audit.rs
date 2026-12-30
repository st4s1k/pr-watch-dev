use super::mechanical::{
    is_sha40, CveFinding, MechanicalReport, RepoDelta, SecretFinding, StaticFinding,
};
use super::state::{SecurityState, SecuritySummary};
use crate::queue::checks::Checks;
use crate::queue::text::slug_of;
use crate::reader::jobclock::DAY;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanRepo {
    App,
    Dev,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MechanicalInput<'a> {
    pub full: bool,
    pub app: RepoDelta<'a>,
    pub dev: RepoDelta<'a>,
}

pub struct SecurityPass {
    pub ran_commit: bool,
    pub ran_full: bool,
    pub queued: usize,
    pub topics: usize,
}

pub trait SecurityWorld {
    fn now_seconds(&mut self) -> i64;
    fn today(&mut self) -> String;
    fn paused(&mut self) -> bool;
    fn read_state(&mut self) -> SecurityState;
    fn save_state(&mut self, state: &SecurityState);
    fn origin_main_sha(&mut self, repo: ScanRepo) -> String;
    fn commit_reachable(&mut self, repo: ScanRepo, sha: &str) -> bool;
    fn changed_files_since(&mut self, repo: ScanRepo, from_sha: &str) -> Option<Vec<String>>;
    fn diff_since(&mut self, repo: ScanRepo, from_sha: &str) -> Option<String>;
    fn mechanical(&mut self, input: &MechanicalInput<'_>) -> MechanicalReport;
    fn existing_ids(&mut self) -> Vec<String>;
    fn open_topics(&mut self) -> Vec<String>;
    fn run_audit(&mut self, prompt: &str) -> Option<String>;
    fn queue_high(&mut self, lane: &str, text: &str) -> (bool, String, String);
    fn open_asking_topic(&mut self, slug: &str, text: &str) -> bool;
    fn places(&mut self) -> (String, String);
    fn say(&mut self, line: &str);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditFinding {
    Item {
        lane: String,
        slug: String,
        text: String,
    },
    Topic {
        slug: String,
        text: String,
    },
}

const OUTPUT_RULES: &str = "\
Output rules:\n\
- Concrete vulnerability or CVE -> emit an ITEM block for `bugs` (app crates/) or `tools` (dev/ or .github/ only). Tag *(S|M · bug)*, include exact `file:line`, concrete exploit path, and a red-first regression test. Omit `Follows: DECISIONS` on bug items.\n\
- Security vs ease-of-use trade-off (DECISIONS \"Security is weighed against ease of use: a fix costs you a prompt or a press only when the harm is likely (2026-12-17).\") -> emit a TOPIC block.\n\
Format:\n\
ITEM <bugs|tools> <kebab-slug>\n\
**<title>** *(S|M · bug)* Concrete exploit path at file:line and red-first regression test.\n\
END ITEM\n\
TOPIC <kebab-slug>\n\
# <title>\n\
State: asking, high\n\
<options, trade-offs, and recommendation>\n\
END TOPIC\n\
Never edit code, commit, or push. End with READY security, or FAILED security · <why>.";

pub struct SecurityEngine;

impl SecurityEngine {
    pub fn commit_prompt(
        tools: &str,
        repo: &str,
        range: &str,
        diff: &str,
        mech: &MechanicalReport,
    ) -> String {
        let context = format_mechanical(mech);
        format!(
            "You are the Security scanner's per-commit audit (read-only) in {repo} (tools: {tools}).\n\
             Audit commits `{range}` for newly introduced injection, guard bypass, secret leak, path traversal, or permission flaws.\n\
             Mechanical scan context:\n{context}\n\
             Diff:\n{diff}\n\
             {OUTPUT_RULES}"
        )
    }

    pub fn full_prompt(tools: &str, repo: &str, head_sha: &str, mech: &MechanicalReport) -> String {
        let context = format_mechanical(mech);
        format!(
            "You are the Security scanner's daily full-app audit (read-only) in {repo} (tools: {tools}) at `{head_sha}`.\n\
             Reason across crate boundaries for these five threat surfaces:\n\
             1. Prompt & command/arg injection: untrusted GitHub PR titles, bodies, branches, diffs, and Jira comments flowing into AI prompts, git/gh commands, or file paths (path traversal).\n\
             2. Agent guard & sandbox bypasses (`crates/features/guard/`): unauthorized main pushes, Jira writes, or worktree escapes.\n\
             3. Credential/token safety: keychain, GitHub, Jira, and Slack tokens must never be logged or leaked in error reports, prompts, ps arguments, or crash logs.\n\
             4. Updater/installer integrity (`crates/features/updates/`): SHA-256 verification, zip/tar slip (`../`), and atomic swap permissions.\n\
             5. Local IPC, SQLite, and file permissions (`0o600` on sensitive state).\n\
             Mechanical scan context:\n{context}\n\
             {OUTPUT_RULES}"
        )
    }

    pub fn parse_findings(answer: &str) -> Vec<AuditFinding> {
        enum Open {
            Item(String, String, String),
            Topic(String, String),
        }
        let mut out = Vec::new();
        let mut open: Option<Open> = None;
        for line in answer.lines() {
            let trimmed = line.trim();
            if let Some(head) = trimmed.strip_prefix("ITEM ") {
                let mut words = head.split_whitespace();
                let lane = words.next().unwrap_or_default().to_string();
                let slug = words.next().unwrap_or_default().to_string();
                open = Some(Open::Item(lane, slug, String::new()));
            } else if trimmed == "END ITEM" {
                if let Some(Open::Item(lane, slug, text)) = open.take() {
                    out.push(AuditFinding::Item { lane, slug, text });
                }
            } else if let Some(head) = trimmed.strip_prefix("TOPIC ") {
                let slug = head
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                open = Some(Open::Topic(slug, String::new()));
            } else if trimmed == "END TOPIC" {
                if let Some(Open::Topic(slug, text)) = open.take() {
                    out.push(AuditFinding::Topic { slug, text });
                }
            } else if let Some(cur) = open.as_mut() {
                match cur {
                    Open::Item(_, _, text) | Open::Topic(_, text) => {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
        }
        out
    }

    fn item_refusal(lane: &str, text: &str) -> Option<String> {
        if !matches!(lane, "bugs" | "tools") {
            return Some(format!("lane {lane}"));
        }
        let Some((_, kind)) = Checks::tag_of(text) else {
            return Some("no size/kind tag".to_string());
        };
        if kind != "bug" {
            return Some(format!("kind {kind} in security item"));
        }
        if !Checks::has_file_line(text) {
            return Some("no file:line location".to_string());
        }
        if Checks::follows_of(text).is_some() {
            return Some("bug item takes no DECISIONS line".to_string());
        }
        None
    }

    pub fn format_cve_item(cve: &CveFinding, today: &str) -> (String, String) {
        let target = if cve.package.is_empty() {
            format!("{} ({})", cve.id, cve.lockfile)
        } else {
            format!("{} {} ({})", cve.id, cve.package, cve.lockfile)
        };
        let title = format!("{target}: fix security advisory");
        let slug = slug_of(&title);
        let patch_note = if cve.patched.is_empty() {
            "No patched version listed yet; mitigate or replace the affected dependency."
                .to_string()
        } else {
            format!(
                "Upgrade `{}` to a patched version ({}).",
                cve.package, cve.patched
            )
        };
        let text = format!(
            "**{title}** *(S · bug)*\n\
             Found by Security scanner ({today}) at {}:1.\n\
             Severity: {}. Advisory: {}.\n\
             Exploit/impact: vulnerable dependency in `{}`.\n\
             Fix: {patch_note}\n\
             Test: verify `cargo audit -f {}` reports 0 matches for {}.\n",
            cve.lockfile, cve.severity, cve.title, cve.lockfile, cve.lockfile, cve.id
        );
        (slug, text)
    }

    pub fn format_secret_item(secret: &SecretFinding, today: &str) -> (String, String) {
        let label = file_label(&secret.file);
        let title = format!(
            "{label}:{}: remove {} secret in {}",
            secret.line, secret.rule, secret.file
        );
        let slug = slug_of(&title);
        let lane_file = &secret.file;
        let text = format!(
            "**{title}** *(S · bug)*\n\
             Found by Security scanner ({today}) at {lane_file}:{}.\n\
             Rule: `{}`. Detail: {}.\n\
             Fix: revoke/rotate the secret, remove it from `{lane_file}`, and add a regression check so secrets never enter tracked files.\n",
            secret.line, secret.rule, secret.description
        );
        (slug, text)
    }

    pub fn format_static_item(hit: &StaticFinding, today: &str) -> (String, String) {
        let label = file_label(&hit.file);
        let title = format!("{label}:{}: fix {} in {}", hit.line, hit.kind, hit.file);
        let slug = slug_of(&title);
        let text = format!(
            "**{title}** *(S · bug)*\n\
             Found by Security scanner ({today}) at {}:{}.\n\
             Detail: {}.\n\
             Fix: remediate the root cause at {}:{} and add a red-first regression test.\n",
            hit.file, hit.line, hit.detail, hit.file, hit.line
        );
        (slug, text)
    }

    pub fn pass(w: &mut dyn SecurityWorld, force_full: bool) -> SecurityPass {
        if w.paused() {
            w.say("security: paused, skipping pass");
            return SecurityPass {
                ran_commit: false,
                ran_full: false,
                queued: 0,
                topics: 0,
            };
        }
        let now = w.now_seconds();
        let today = w.today();
        let mut state = w.read_state();
        let app_head = valid_sha40(w.origin_main_sha(ScanRepo::App));
        let dev_head = valid_sha40(w.origin_main_sha(ScanRepo::Dev));
        let scheduled_full_due =
            force_full || state.last_full_at == 0 || state.last_full_at + DAY <= now;
        let app_commit_due = !app_head.is_empty() && app_head != state.last_commit_sha;
        let dev_commit_due = !dev_head.is_empty() && dev_head != state.last_dev_commit_sha;
        let commit_due = app_commit_due || dev_commit_due;

        if !scheduled_full_due && !commit_due {
            return SecurityPass {
                ran_commit: false,
                ran_full: false,
                queued: 0,
                topics: 0,
            };
        }

        let app_watermark_ok = watermark_ok(w, ScanRepo::App, &app_head, &state.last_commit_sha);
        let dev_watermark_ok =
            watermark_ok(w, ScanRepo::Dev, &dev_head, &state.last_dev_commit_sha);
        let mut full_due = scheduled_full_due || !app_watermark_ok || !dev_watermark_ok;
        if !scheduled_full_due && (!app_watermark_ok || !dev_watermark_ok) {
            w.say(
                "security: missing, invalid, or unreachable watermark; falling back to full scan",
            );
        }

        let mut app_changed = vec![];
        let mut app_diff = String::new();
        let mut dev_changed = vec![];
        let mut dev_diff = String::new();

        if !full_due && app_commit_due {
            if let (Some(changed), Some(diff)) = (
                w.changed_files_since(ScanRepo::App, &state.last_commit_sha),
                w.diff_since(ScanRepo::App, &state.last_commit_sha),
            ) {
                app_changed = changed;
                app_diff = diff;
            } else {
                full_due = true;
                w.say("security: app git diff failed; falling back to full scan");
            }
        }

        if !full_due && dev_commit_due {
            if let (Some(changed), Some(diff)) = (
                w.changed_files_since(ScanRepo::Dev, &state.last_dev_commit_sha),
                w.diff_since(ScanRepo::Dev, &state.last_dev_commit_sha),
            ) {
                dev_changed = changed;
                dev_diff = diff;
            } else {
                full_due = true;
                w.say("security: dev git diff failed; falling back to full scan");
            }
        }

        let app_from = if full_due {
            ""
        } else {
            state.last_commit_sha.as_str()
        };
        let dev_from = if full_due {
            ""
        } else {
            state.last_dev_commit_sha.as_str()
        };

        let mech = w.mechanical(&MechanicalInput {
            full: full_due,
            app: RepoDelta {
                from_sha: app_from,
                to_sha: &app_head,
                changed_files: if full_due { &[] } else { &app_changed },
                diff: if full_due { "" } else { &app_diff },
            },
            dev: RepoDelta {
                from_sha: dev_from,
                to_sha: &dev_head,
                changed_files: if full_due { &[] } else { &dev_changed },
                diff: if full_due { "" } else { &dev_diff },
            },
        });
        let mut seen_ids: BTreeSet<String> = w.existing_ids().into_iter().collect();
        let mut seen_topics: BTreeSet<String> = w.open_topics().into_iter().collect();

        let mut queued = 0usize;
        let mut topics = 0usize;

        for cve in &mech.cves {
            let (slug, text) = Self::format_cve_item(cve, &today);
            if seen_ids.contains(&slug) {
                continue;
            }
            let (ok, id, said) = w.queue_high(cve.lane, &text);
            w.say(&format!("security: cve {} {said}", cve.id));
            if ok {
                seen_ids.insert(slug);
                if !id.is_empty() {
                    seen_ids.insert(id);
                }
                queued += 1;
            }
        }

        for secret in &mech.secrets {
            let (slug, text) = Self::format_secret_item(secret, &today);
            if seen_ids.contains(&slug) {
                continue;
            }
            let (ok, id, said) = w.queue_high(secret.lane, &text);
            w.say(&format!("security: secret {} {said}", secret.rule));
            if ok {
                seen_ids.insert(slug);
                if !id.is_empty() {
                    seen_ids.insert(id);
                }
                queued += 1;
            }
        }

        for hit in &mech.static_hits {
            let (slug, text) = Self::format_static_item(hit, &today);
            if seen_ids.contains(&slug) {
                continue;
            }
            let (ok, id, said) = w.queue_high(hit.lane, &text);
            w.say(&format!("security: static {} {said}", hit.kind));
            if ok {
                seen_ids.insert(slug);
                if !id.is_empty() {
                    seen_ids.insert(id);
                }
                queued += 1;
            }
        }

        let (tools, repo) = w.places();
        let prompt = if full_due {
            let head_label = full_head_label(&app_head, &dev_head);
            Self::full_prompt(&tools, &repo, &head_label, &mech)
        } else {
            let scope = commit_scope(
                app_commit_due,
                &RepoDelta {
                    from_sha: app_from,
                    to_sha: &app_head,
                    changed_files: &app_changed,
                    diff: &app_diff,
                },
                dev_commit_due,
                &RepoDelta {
                    from_sha: dev_from,
                    to_sha: &dev_head,
                    changed_files: &dev_changed,
                    diff: &dev_diff,
                },
            );
            Self::commit_prompt(&tools, &repo, &scope.range, &scope.diff, &mech)
        };

        let mut ai_queued = 0usize;
        let mut ai_topics = 0usize;
        if let Some(answer) = w.run_audit(&prompt) {
            for finding in Self::parse_findings(&answer) {
                match finding {
                    AuditFinding::Item { lane, slug, text } => {
                        let norm_slug = slug_of(&slug);
                        if seen_ids.contains(&slug) || seen_ids.contains(&norm_slug) {
                            w.say(&format!("security: {slug} skipped (already tracked)"));
                            continue;
                        }
                        if let Some(why) = Self::item_refusal(&lane, &text) {
                            w.say(&format!("security: {slug} not queued: {why}"));
                            continue;
                        }
                        let (ok, id, said) = w.queue_high(&lane, &text);
                        w.say(&format!("security: {slug} {said}"));
                        if ok {
                            seen_ids.insert(slug);
                            seen_ids.insert(norm_slug);
                            if !id.is_empty() {
                                seen_ids.insert(id);
                            }
                            ai_queued += 1;
                            queued += 1;
                        }
                    }
                    AuditFinding::Topic { slug, text } => {
                        let norm_slug = slug_of(&slug);
                        if norm_slug.is_empty() || seen_topics.contains(&norm_slug) {
                            w.say(&format!("security: topic {slug} skipped (already open)"));
                            continue;
                        }
                        let body = normalize_asking_topic(&text, &today);
                        if w.open_asking_topic(&norm_slug, &body) {
                            seen_topics.insert(norm_slug);
                            ai_topics += 1;
                            topics += 1;
                            w.say(&format!("security: opened asking topic {slug}"));
                        }
                    }
                }
            }
        } else {
            w.say("security: AI audit session skipped or cut off; mechanical scan recorded");
        }

        let updated_head = !app_head.is_empty() || !dev_head.is_empty();
        if !app_head.is_empty() {
            state.last_commit_sha = app_head;
        } else if !is_sha40(&state.last_commit_sha) {
            state.last_commit_sha.clear();
        }
        if !dev_head.is_empty() {
            state.last_dev_commit_sha = dev_head;
        } else if !is_sha40(&state.last_dev_commit_sha) {
            state.last_dev_commit_sha.clear();
        }
        if updated_head {
            state.last_commit_at = now;
        }
        if full_due {
            state.last_full_at = now;
        }
        state.summary = SecuritySummary {
            cves: mech.cves.len(),
            secrets: mech.secrets.len(),
            static_hits: mech.static_hits.len(),
            gh_alerts: mech.gh_alerts.len(),
            ai_queued,
            ai_topics,
        };
        state.missing_tools = mech.missing_tools;
        state.notices = mech.notices;
        w.save_state(&state);

        SecurityPass {
            ran_commit: commit_due,
            ran_full: full_due,
            queued,
            topics,
        }
    }
}

struct CommitScope {
    range: String,
    diff: String,
}

fn valid_sha40(sha: String) -> String {
    if is_sha40(&sha) {
        sha
    } else {
        String::new()
    }
}

fn watermark_ok(w: &mut dyn SecurityWorld, repo: ScanRepo, head: &str, saved: &str) -> bool {
    if head.is_empty() || saved == head {
        return true;
    }
    is_sha40(saved) && w.commit_reachable(repo, saved)
}

fn full_head_label(app_head: &str, dev_head: &str) -> String {
    match (app_head.is_empty(), dev_head.is_empty()) {
        (false, false) => format!("{app_head} (dev: {dev_head})"),
        (false, true) => app_head.to_string(),
        (true, false) => format!("dev: {dev_head}"),
        (true, true) => String::new(),
    }
}

fn commit_scope(
    app_due: bool,
    app: &RepoDelta<'_>,
    dev_due: bool,
    dev: &RepoDelta<'_>,
) -> CommitScope {
    let mut ranges = Vec::new();
    let mut diffs = Vec::new();
    if app_due {
        ranges.push(format!("{}..{}", app.from_sha, app.to_sha));
        if !app.diff.is_empty() {
            diffs.push(app.diff.to_string());
        }
    }
    if dev_due {
        ranges.push(format!("pr-watch-dev {}..{}", dev.from_sha, dev.to_sha));
        if !dev.diff.is_empty() {
            if app_due {
                diffs.push(format!("# pr-watch-dev\n{}", dev.diff));
            } else {
                diffs.push(dev.diff.to_string());
            }
        }
    }
    CommitScope {
        range: ranges.join(", "),
        diff: diffs.join("\n"),
    }
}

fn file_label(path: &str) -> String {
    let base = file_basename(path);
    if path.starts_with("pr-watch-dev/") {
        format!("dev-{base}")
    } else {
        base.to_string()
    }
}

fn file_basename(path: &str) -> &str {
    std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
}

fn normalize_asking_topic(raw: &str, today: &str) -> String {
    let mut text = raw.trim().to_string();
    if !text.contains("State:") {
        let mut lines = text.lines();
        let head = lines.next().unwrap_or("# Security trade-off");
        let rest: String = lines.collect::<Vec<_>>().join("\n");
        text = format!("{head}\n\nState: asking, high. Opened: {today}.\n\n{rest}");
    } else if !text.contains("State: asking, high") {
        text = text.replacen("State: asking", "State: asking, high", 1);
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn format_mechanical(mech: &MechanicalReport) -> String {
    let mut out = format!(
        "- CVEs: {} | Secrets: {} | Static hits: {} | GitHub alerts: {}\n",
        mech.cves.len(),
        mech.secrets.len(),
        mech.static_hits.len(),
        mech.gh_alerts.len()
    );
    for cve in &mech.cves {
        let line = format!(
            "  - CVE {} ({}, {}): {}\n",
            cve.id, cve.package, cve.lockfile, cve.title
        );
        out.push_str(&line);
    }
    for secret in &mech.secrets {
        let line = format!(
            "  - Secret {} at {}:{}\n",
            secret.rule, secret.file, secret.line
        );
        out.push_str(&line);
    }
    for hit in &mech.static_hits {
        let line = format!(
            "  - Static {} at {}:{}: {}\n",
            hit.kind, hit.file, hit.line, hit.detail
        );
        out.push_str(&line);
    }
    for alert in &mech.gh_alerts {
        let line = format!("  - GitHub alert: {}\n", alert.words);
        out.push_str(&line);
    }
    if !mech.missing_tools.is_empty() {
        let line = format!(
            "- Missing optional tools: {}\n",
            mech.missing_tools.join(", ")
        );
        out.push_str(&line);
    }
    out
}
