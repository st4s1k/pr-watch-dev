use super::refactorfind::{ask, worst_crates, FinderWorld, Kind, Measure, MOST_ITEMS};
use super::uselesstests::{TAXONOMY, VERIFICATION_GATE};
use crate::decisionlist::DecisionList;
use crate::queue::checks::Checks;
use crate::reader::jobclock::{DAY, WEEK};
use std::fmt::Write as _;
use std::path::Path;

pub struct RefactorAudit;

const QUALITY_CHECKS: &str = "\
Hunt specifically for these six code-quality defects:\n\
1. Copied faulty neighbor patterns.\n\
2. Crutches or caller-side workarounds instead of fixing the owner.\n\
3. Hanging or silently dropped Result or Option errors (let _ =, bare .ok() hiding failures) or unhandled state branches.\n\
4. Missing tests for new branches, error paths, or edge cases.\n\
5. Badly built modules that should be cleanly rewritten (L · refactor) rather than patched.\n\
6. Useless, tautological, or doubled tests (follows DECISIONS \"Tests: one rule, a table per lane (2026-10-27).\" and prw-tests two-edit test). Every queued useless-test item MUST cite exact file:line, taxonomy class (1-5), why it proves nothing (or which surviving test owns the rule), and the cargo-mutants verification gate.";

const ITEM_FORMAT: &str = "\
Write at most 3 items. Route each finding to its lane:\n\
- bugs: defects, dropped errors, or missing edge handling in crates/ (tag *(S|M|L · bug)*, omit Follows: DECISIONS).\n\
- refactor: clean rewrites or dedupe in crates/ (tag *(S|M|L · refactor)*; allow L · refactor when patching would preserve poor design; include Follows: DECISIONS \"<entry title>\").\n\
- tools: dev/ defects (*(S|M|L · bug)*, omit Follows: DECISIONS) or dev/ rewrites (*(S|M|L · refactor)*, include Follows: DECISIONS \"<entry title>\").\n\
Write each item in your answer as this block:\n\
ITEM <refactor|bugs|tools> <kebab-name>\n\
**<title>** *(S|M|L · refactor|bug)* Concrete defect or invariant and exact location (file:line).\n\
Gain: <a number and its unit, optional when file:line defect/rewrite evidence is given>\n\
Follows: DECISIONS \"<entry title>\" (required for refactor items; omit for bug items)\n\
END ITEM\n\
Never edit code, commit or push. End with READY finder, or FAILED finder · <why>.";

impl RefactorAudit {
    pub const READ_STAMP: &str = ".finder-read";
    pub const DIFF_READ_STAMP: &str = ".finder-diff-read";
    pub const READ_DEMAND_GAP: i64 = 6 * 3600;

    pub fn read_prompt(tools: &str, repo: &str, crates: &[(String, Vec<Measure>)]) -> String {
        let named: String = crates.iter().fold(String::new(), |mut out, (name, found)| {
            let each: Vec<String> = found
                .iter()
                .map(|m| {
                    if m.kind == Kind::Repaired {
                        format!("repaired {}: {} fix commits in 30 days", m.what, m.number)
                    } else {
                        format!("{} {}: {}", ask(m).0, m.what, m.number)
                    }
                })
                .collect();
            let _ = writeln!(out, "- {name}: {}", each.join("; "));
            if found.iter().any(|m| m.kind == Kind::Repaired) {
                let _ = writeln!(out, "  Read the repaired files first, in that order.");
            }
            out
        });
        let dev_repo = DecisionList::dev_repo_of(tools, repo);
        let decisions = DecisionList::ask_in(&dev_repo);
        let where_code = if dev_repo == Path::new(repo) {
            repo.to_string()
        } else {
            format!("{repo} (and dev crates in {})", dev_repo.display())
        };
        format!(
            "You are the finder's weekly read, and nobody is watching. The measures name these crates (app crates under crates/ and dev crates under dev/ such as prw-dev, ticketboard, cargo-slot):\n{named}\n\
             Read these crates' code in {where_code} and find what counts miss: a wrong owner, bug-prone code, a rule written twice. Read \
             the settled choices first ({decisions}).\n\
             {QUALITY_CHECKS}\n\
             Useless-test 5-class taxonomy:\n\
             {TAXONOMY}\n\
             {VERIFICATION_GATE}\n\
             {ITEM_FORMAT}"
        )
    }

    pub fn diff_prompt(tools: &str, repo: &str, diff: &str) -> String {
        Self::diff_prompt_with(tools, repo, diff, "")
    }

    pub fn diff_prompt_with(tools: &str, repo: &str, diff: &str, findings: &str) -> String {
        let dev_repo = DecisionList::dev_repo_of(tools, repo);
        let decisions = DecisionList::ask_in(&dev_repo);
        let where_code = if dev_repo == Path::new(repo) {
            repo.to_string()
        } else {
            format!("{repo} (and dev commits in {})", dev_repo.display())
        };
        let extra = if findings.trim().is_empty() {
            String::new()
        } else {
            format!("\nMutation and static test-smell findings:\n{findings}\n")
        };
        format!(
            "You are the finder's daily diff audit, and nobody is watching. These commits landed on origin/main in the last 24 hours across crates/ and dev/:\n{diff}\n\
             Inspect these commits and their surrounding modules in {where_code} (for example with git show <sha>). Read the settled choices first ({decisions}).\n\
             {QUALITY_CHECKS}\n\
             Useless-test 5-class taxonomy:\n\
             {TAXONOMY}\n\
             {VERIFICATION_GATE}{extra}\n\
             {ITEM_FORMAT}"
        )
    }

    pub fn items_of(answer: &str) -> Vec<(String, String, String)> {
        let mut items = vec![];
        let mut open: Option<(String, String, String)> = None;
        for line in answer.lines() {
            if let Some(head) = line.trim().strip_prefix("ITEM ") {
                let mut words = head.split_whitespace();
                open = Some((
                    words.next().unwrap_or_default().to_string(),
                    words.next().unwrap_or_default().to_string(),
                    String::new(),
                ));
            } else if line.trim() == "END ITEM" {
                items.extend(open.take());
            } else if let Some((_, _, text)) = open.as_mut() {
                text.push_str(line);
                text.push('\n');
            }
        }
        items
    }

    fn queue_answer(w: &mut dyn FinderWorld, answer: &str) {
        let decisions = w.decisions();
        let mut went = 0;
        for (lane, name, text) in Self::items_of(answer) {
            if let Some(why) = Self::refusal(&lane, &text, &decisions) {
                w.say(&format!("finder: {name} not queued: {why}"));
                continue;
            }
            let (ok, said) = w.add(&name, &text, &lane);
            w.say(&format!("finder: {name} {said}"));
            went += usize::from(ok);
            if went == MOST_ITEMS {
                break;
            }
        }
    }

    pub fn model_read_gap(refactor_queued: usize, mechanical_went: usize) -> i64 {
        if refactor_queued <= 1 && mechanical_went < 2 {
            Self::READ_DEMAND_GAP
        } else {
            WEEK
        }
    }

    pub fn model_read_due(w: &mut dyn FinderWorld) -> bool {
        let started = w.seconds();
        w.last_read() + WEEK <= started && !w.paused()
    }

    pub fn model_read(
        w: &mut dyn FinderWorld,
        measures: &[Measure],
        refactor_queued: usize,
        mechanical_went: usize,
    ) {
        let started = w.seconds();
        let gap = Self::model_read_gap(refactor_queued, mechanical_went);
        let crates = worst_crates(measures);
        if w.last_read() + gap > started || crates.is_empty() || w.paused() {
            return;
        }
        let names: Vec<&str> = crates.iter().map(|(name, _)| name.as_str()).collect();
        w.say(&format!(
            "finder: the model read of {} starts",
            names.join(", ")
        ));
        let (tools, repo) = w.places();
        let Some(answer) = w.read(&Self::read_prompt(&tools, &repo, &crates)) else {
            return w.say("finder: the model read was cut; the next pass tries again");
        };
        w.read_done(started);
        Self::queue_answer(w, &answer);
    }

    pub fn diff_read(w: &mut dyn FinderWorld) {
        Self::diff_read_with(w, false);
    }

    pub fn diff_read_with(w: &mut dyn FinderWorld, now: bool) {
        let started = w.seconds();
        if (!now && w.last_diff_read() + DAY > started) || w.paused() {
            return;
        }
        let diff = w.recent_diff();
        if diff.trim().is_empty() {
            return;
        }
        w.say("finder: the daily diff audit starts");
        let (tools, repo) = w.places();
        let findings = w.mutation_findings();
        let Some(answer) = w.read(&Self::diff_prompt_with(&tools, &repo, &diff, &findings)) else {
            return w.say("finder: the daily diff audit was cut; the next pass tries again");
        };
        w.diff_read_done(started);
        Self::queue_answer(w, &answer);
    }

    fn refusal(lane: &str, text: &str, decisions: &str) -> Option<String> {
        if !matches!(lane, "refactor" | "bugs" | "tools") {
            return Some(format!("lane {lane}"));
        }
        let Some((_, kind)) = Checks::tag_of(text) else {
            return Some("no size/kind tag".to_string());
        };
        let ok_kind = match lane {
            "refactor" => kind == "refactor",
            "bugs" => kind == "bug",
            "tools" => matches!(kind.as_str(), "bug" | "refactor"),
            _ => false,
        };
        if !ok_kind {
            return Some(format!("kind {kind} in lane {lane}"));
        }
        if !Checks::has_gain(text) && !Checks::has_file_line(text) {
            return Some("no gain as a number or file:line evidence".to_string());
        }
        if kind == "bug" {
            return Checks::follows_of(text)
                .is_some()
                .then(|| "bug item takes no DECISIONS line".to_string());
        }
        match Checks::follows_of(text) {
            None => Some("no DECISIONS line".to_string()),
            Some(title) => (!Checks::decisions_has_title(decisions, &title))
                .then(|| "DECISIONS has no such entry".to_string()),
        }
    }
}
