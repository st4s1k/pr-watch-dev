mod helpers;
mod scan;

pub use scan::{crate_name_for_path, scan_repos, scan_source, should_skip_file};

use super::files::put_unique;
use super::limited;
use super::refactorfind::Measure;
use crate::Error;
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const REFACTOR_TESTS_FILE: &str = "refactor-tests.json";
const MUTANTS_LIMIT: Duration = Duration::from_secs(300);
const MUTANTS_CAP: usize = 60;
const TOP: usize = 3;

pub const TAXONOMY: &str = "\
1. Hollow / assertion-free (\"AI slop\"): #[test] without #[should_panic] having zero real assertions or expectations, is_ok()/is_some()-only checks, assert!(true), assert_eq!(x, x), struct-literal self-field check right after construction, or testing derived Debug/Clone/Default.\n\
2. Tautological / transcription: computes expected value via production formula or constants, mirroring bugs instead of testing requirements.\n\
3. Over-mocked / mock-testing: mocks away logic under test, proving only that stubs return stubbed values (kills 0 real mutants).\n\
4. Change-detector (negative value): asserts internal structure, private call order, or source-text greps (include_str! or string scans) instead of observable behaviour.\n\
5. Subsumed / redundant: kills 0 unique mutants and covers 0 unique behaviour beyond existing tests (copy-pasted siblings belonging in one table, or slow E2E duplicating fast unit tests).";

pub const VERIFICATION_GATE: &str = "\
Objective verification gate (required on every useless-test item):\n\
- Deletion or consolidation: run `cargo mutants -p <crate> --test-tool nextest --profile mutants` before and after and verify 0 previously killed mutants are lost (caught_before subset of caught_after, killed_after >= killed_before). If deleting a test lets even 1 previously killed mutant survive, keep or rewrite it cleanly.\n\
- Weak or hollow test hardening: verify mutation_score_after > mutation_score_before (every targeted missed mutant caught).";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmellKind {
    HollowNoAssert,
    HollowIsOkOnly,
    Tautology,
    SourceTextGrep,
    RedundantBlock,
}

impl SmellKind {
    pub fn class_number(self) -> u8 {
        match self {
            SmellKind::HollowNoAssert | SmellKind::HollowIsOkOnly => 1,
            SmellKind::Tautology => 2,
            SmellKind::SourceTextGrep => 4,
            SmellKind::RedundantBlock => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SmellKind::HollowNoAssert => "hollow (no assertions)",
            SmellKind::HollowIsOkOnly => "hollow (is_ok/is_some only)",
            SmellKind::Tautology => "tautological",
            SmellKind::SourceTextGrep => "change-detector (source-text grep)",
            SmellKind::RedundantBlock => "subsumed/redundant block",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestSmell {
    pub crate_name: String,
    pub file: String,
    pub test_name: String,
    pub kind: SmellKind,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UselessTestScan {
    pub smells: Vec<TestSmell>,
    pub measures: Vec<Measure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutantOutcome {
    Caught,
    Missed,
    Unviable,
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutantRecord {
    pub id: String,
    pub file: String,
    pub line: u64,
    pub function: String,
    pub replacement: String,
    pub outcome: MutantOutcome,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationReport {
    pub caught: usize,
    pub missed: usize,
    pub unviable: usize,
    pub timeout: usize,
    pub mutants: Vec<MutantRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MutationGate {
    pub deletion_ok: bool,
    pub hardening_ok: bool,
    pub score_before: f64,
    pub score_after: f64,
    pub lost_mutants: Vec<String>,
}

impl MutationReport {
    pub fn score_pct(&self) -> f64 {
        let denom = self.caught + self.missed;
        if denom == 0 {
            100.0
        } else {
            self.caught.to_f64().unwrap_or(0.0) * 100.0 / denom.to_f64().unwrap_or(1.0)
        }
    }

    pub fn missed_locations(&self) -> Vec<String> {
        self.mutants
            .iter()
            .filter(|m| m.outcome == MutantOutcome::Missed)
            .map(|m| {
                format!(
                    "{}:{} ({}) -> {}",
                    m.file, m.line, m.function, m.replacement
                )
            })
            .collect()
    }

    pub fn parse_outcomes(json: &str) -> Result<MutationReport, Error> {
        let val: Value = serde_json::from_str(json)
            .map_err(|err| Error::Unread(format!("mutants outcomes.json does not parse: {err}")))?;
        let outcomes = val["outcomes"]
            .as_array()
            .ok_or_else(|| Error::Unread("mutants outcomes.json missing outcomes array".into()))?;
        let mut report = MutationReport::default();
        for entry in outcomes {
            let Some(summary) = entry["summary"].as_str() else {
                continue;
            };
            let outcome = match summary {
                "CaughtMutant" => {
                    report.caught += 1;
                    MutantOutcome::Caught
                }
                "MissedMutant" => {
                    report.missed += 1;
                    MutantOutcome::Missed
                }
                "Unviable" => {
                    report.unviable += 1;
                    MutantOutcome::Unviable
                }
                "Timeout" => {
                    report.timeout += 1;
                    MutantOutcome::Timeout
                }
                _ => continue,
            };
            let mutant = &entry["scenario"]["Mutant"];
            if !mutant.is_object() {
                continue;
            }
            let file = mutant["file"].as_str().unwrap_or("").to_string();
            let line = mutant["span"]["start"]["line"]
                .as_u64()
                .or_else(|| mutant["line"].as_u64())
                .unwrap_or(0);
            let function = mutant["function"]["function_name"]
                .as_str()
                .or_else(|| mutant["function"].as_str())
                .unwrap_or("")
                .to_string();
            let replacement = mutant["replacement"].as_str().unwrap_or("").to_string();
            let id = format!("{file}:{line}:{function}:{replacement}");
            report.mutants.push(MutantRecord {
                id,
                file,
                line,
                function,
                replacement,
                outcome,
            });
        }
        Ok(report)
    }

    pub fn compare(before: &MutationReport, after: &MutationReport) -> MutationGate {
        let before_caught: BTreeSet<&str> = before
            .mutants
            .iter()
            .filter(|m| m.outcome == MutantOutcome::Caught)
            .map(|m| m.id.as_str())
            .collect();
        let after_caught: BTreeSet<&str> = after
            .mutants
            .iter()
            .filter(|m| m.outcome == MutantOutcome::Caught)
            .map(|m| m.id.as_str())
            .collect();
        let mut lost: Vec<String> = before_caught
            .difference(&after_caught)
            .map(|id| (*id).to_string())
            .collect();
        lost.sort();
        let deletion_ok = lost.is_empty() && after.caught >= before.caught;
        let score_before = before.score_pct();
        let score_after = after.score_pct();
        let hardening_ok = score_after > score_before;
        MutationGate {
            deletion_ok,
            hardening_ok,
            score_before,
            score_after,
            lost_mutants: lost,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrateMutationRecord {
    pub crate_name: String,
    pub updated_at: i64,
    pub score_pct: f64,
    pub caught: usize,
    pub missed: usize,
    pub unviable: usize,
    pub timeout: usize,
    pub useless_removed: usize,
    pub test_lines_removed: i64,
    pub nextest_ms_delta: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RefactorTestsState {
    pub cursor: usize,
    pub last_diff_at: i64,
    pub records: BTreeMap<String, CrateMutationRecord>,
}

impl RefactorTestsState {
    pub fn read(path: &Path) -> Result<RefactorTestsState, Error> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RefactorTestsState::default())
            }
            Err(err) => {
                return Err(Error::IoAt {
                    at: path.display().to_string(),
                    source: err,
                })
            }
        };
        serde_json::from_str(&text).map_err(|err| {
            Error::Unread(format!("state/{REFACTOR_TESTS_FILE} does not parse: {err}"))
        })
    }

    pub fn write(&self, path: &Path) -> Result<(), Error> {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        put_unique(path, &format!("{}\n", super::files::pretty(&value)))
    }

    pub fn pick_next_crate(&mut self, crates: &[String]) -> Option<String> {
        if crates.is_empty() {
            return None;
        }
        let chosen = crates[self.cursor % crates.len()].clone();
        self.cursor = (self.cursor + 1) % crates.len();
        Some(chosen)
    }

    pub fn record_report(&mut self, crate_name: &str, now: i64, report: &MutationReport) {
        let prev = self.records.get(crate_name).cloned().unwrap_or_default();
        self.records.insert(
            crate_name.to_string(),
            CrateMutationRecord {
                crate_name: crate_name.to_string(),
                updated_at: now,
                score_pct: report.score_pct(),
                caught: report.caught,
                missed: report.missed,
                unviable: report.unviable,
                timeout: report.timeout,
                useless_removed: prev.useless_removed,
                test_lines_removed: prev.test_lines_removed,
                nextest_ms_delta: prev.nextest_ms_delta,
            },
        );
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MutantExecResult {
    pub missing: bool,
    pub outcomes_json: Option<String>,
    pub detail: String,
}

pub trait MutantRunner {
    fn run_in_diff(&mut self, repo: &Path, diff_file: &Path) -> MutantExecResult;
    fn run_crate(
        &mut self,
        repo: &Path,
        manifest: Option<&Path>,
        crate_name: &str,
        shard: Option<&str>,
    ) -> MutantExecResult;
}

fn has_cargo_mutants() -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| dir.join("cargo-mutants").is_file())
    })
}

pub struct RealMutantRunner;

impl RealMutantRunner {
    fn run_cmd(repo: &Path, args: &[String]) -> MutantExecResult {
        if !has_cargo_mutants() {
            return MutantExecResult {
                missing: true,
                outcomes_json: None,
                detail: "cargo-mutants binary is not installed".to_string(),
            };
        }
        let out_dir = std::env::temp_dir().join(format!("prw-mutants-{}", std::process::id()));
        if let Err(err) = fs::remove_dir_all(&out_dir) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "uselesstests: could not remove {}: {err}",
                    out_dir.display()
                );
            }
        }
        let mut full_args = vec!["mutants".to_string()];
        full_args.extend(args.iter().cloned());
        full_args.extend([
            "--test-tool".to_string(),
            "nextest".to_string(),
            "--profile".to_string(),
            "mutants".to_string(),
            "--jobs".to_string(),
            "1".to_string(),
            "--".to_string(),
            "--test-threads".to_string(),
            "4".to_string(),
        ]);
        let cargo = crate::program::Program::cargo();
        let mut cmd = if cfg!(target_os = "macos") && Path::new("/usr/sbin/taskpolicy").is_file() {
            let mut c = Command::new("/usr/sbin/taskpolicy");
            c.args(["-c", "utility"]).arg(&cargo);
            c
        } else {
            Command::new(&cargo)
        };
        cmd.args(&full_args)
            .arg("-o")
            .arg(&out_dir)
            .current_dir(repo)
            .stdin(Stdio::null());
        let ended = limited::bounded(&mut cmd, MUTANTS_LIMIT);
        let outcomes_path = out_dir.join("mutants.out/outcomes.json");
        let outcomes_json = fs::read_to_string(&outcomes_path).ok();
        if let Err(err) = fs::remove_dir_all(&out_dir) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "uselesstests: could not remove {}: {err}",
                    out_dir.display()
                );
            }
        }
        let missing = ended.log.to_ascii_lowercase().contains("no such command");
        MutantExecResult {
            missing,
            outcomes_json,
            detail: ended.last_line().to_string(),
        }
    }
}

impl MutantRunner for RealMutantRunner {
    fn run_in_diff(&mut self, repo: &Path, diff_file: &Path) -> MutantExecResult {
        Self::run_cmd(
            repo,
            &["--in-diff".to_string(), diff_file.display().to_string()],
        )
    }

    fn run_crate(
        &mut self,
        repo: &Path,
        manifest: Option<&Path>,
        crate_name: &str,
        shard: Option<&str>,
    ) -> MutantExecResult {
        let mut args = vec!["-p".to_string(), crate_name.to_string()];
        if let Some(path) = manifest {
            args.push("--manifest-path".to_string());
            args.push(path.display().to_string());
        }
        if let Some(shard) = shard {
            args.push("--shard".to_string());
            args.push(shard.to_string());
        }
        Self::run_cmd(repo, &args)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrateTarget {
    pub repo: PathBuf,
    pub manifest: Option<PathBuf>,
}

pub fn manifest_rel_for_crate(crate_name: &str) -> Option<&'static str> {
    match crate_name {
        "prw-dev" | "prw-dev-reader" | "prw-dev-ui" => Some("dev/board-window/Cargo.toml"),
        "ticketboard" => Some("dev/ticketboard/crates/ticketboard/Cargo.toml"),
        "prw-cargo-slot" | "cargo-slot" => Some("dev/cargo-slot/Cargo.toml"),
        _ => None,
    }
}

pub fn target_for_crate(app_repo: &Path, dev_repo: &Path, crate_name: &str) -> CrateTarget {
    match manifest_rel_for_crate(crate_name) {
        Some(rel) => CrateTarget {
            repo: dev_repo.to_path_buf(),
            manifest: Some(dev_repo.join(rel)),
        },
        None => CrateTarget {
            repo: app_repo.to_path_buf(),
            manifest: None,
        },
    }
}

pub fn run_diff_mutants(
    runner: &mut dyn MutantRunner,
    repo: &Path,
    diff_text: &str,
    say: &mut dyn FnMut(&str),
) -> Option<MutationReport> {
    if diff_text.trim().is_empty() {
        return None;
    }
    let tmp = std::env::temp_dir().join(format!("prw-diff-{}.patch", std::process::id()));
    if fs::write(&tmp, diff_text).is_err() {
        return None;
    }
    let res = runner.run_in_diff(repo, &tmp);
    if let Err(err) = fs::remove_file(&tmp) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!("uselesstests: could not remove {}: {err}", tmp.display());
        }
    }
    if res.missing {
        say("finder: cargo-mutants is not installed; skipping mutation scan and falling back to static smell + AI audit");
        return None;
    }
    let Some(json) = res.outcomes_json else {
        say(&format!(
            "finder: cargo-mutants diff scan produced no outcomes.json: {}",
            res.detail
        ));
        return None;
    };
    match MutationReport::parse_outcomes(&json) {
        Ok(report) => Some(report),
        Err(err) => {
            say(&format!(
                "finder: cargo-mutants diff scan could not parse outcomes.json: {err}"
            ));
            None
        }
    }
}

pub fn run_rotating_crate_mutants(
    runner: &mut dyn MutantRunner,
    app_repo: &Path,
    dev_repo: &Path,
    state: &mut RefactorTestsState,
    crates: &[String],
    now: i64,
    say: &mut dyn FnMut(&str),
) -> Option<(String, MutationReport)> {
    let chosen = state.pick_next_crate(crates)?;
    let target = target_for_crate(app_repo, dev_repo, &chosen);
    let shard = format!("1/{}", crates.len().clamp(1, MUTANTS_CAP));
    let res = runner.run_crate(
        &target.repo,
        target.manifest.as_deref(),
        &chosen,
        Some(&shard),
    );
    if res.missing {
        say("finder: cargo-mutants is not installed; skipping rotating crate mutation scan");
        return None;
    }
    let Some(json) = res.outcomes_json else {
        say(&format!(
            "finder: cargo-mutants for {chosen} produced no outcomes.json: {}",
            res.detail
        ));
        return None;
    };
    let report = match MutationReport::parse_outcomes(&json) {
        Ok(report) => report,
        Err(err) => {
            say(&format!(
                "finder: cargo-mutants for {chosen} could not parse outcomes.json: {err}"
            ));
            return None;
        }
    };
    state.record_report(&chosen, now, &report);
    Some((chosen, report))
}

pub fn format_mutation_summary(report: Option<&MutationReport>, smells: &[TestSmell]) -> String {
    let mut out = String::new();
    if let Some(rep) = report {
        let header = format!(
            "Mutation check on recent diff: score {:.1}% (caught {}, missed {}, unviable {}, timeout {}).\n",
            rep.score_pct(),
            rep.caught,
            rep.missed,
            rep.unviable,
            rep.timeout
        );
        out.push_str(&header);
        for loc in rep.missed_locations().iter().take(15) {
            let line = format!("- Missed mutant: {loc}\n");
            out.push_str(&line);
        }
    }
    if !smells.is_empty() {
        let header = format!("Static useless-test smells detected ({}):\n", smells.len());
        out.push_str(&header);
        for smell in smells.iter().take(20) {
            let line = format!(
                "- [class {} {}] {}::{} ({}): {}\n",
                smell.kind.class_number(),
                smell.kind.label(),
                smell.file,
                smell.test_name,
                smell.crate_name,
                smell.detail
            );
            out.push_str(&line);
        }
    }
    out
}
