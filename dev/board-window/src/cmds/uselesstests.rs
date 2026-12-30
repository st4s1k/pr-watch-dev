use super::files::put_unique;
use super::limited;
use super::refactorfind::{Kind, Measure};
use crate::Error;
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use syn::visit::{self, Visit};
use syn::{Expr, ExprMacro, ExprMethodCall, ItemFn, ItemMod, Macro, Pat, Stmt};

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
    let json = res.outcomes_json?;
    MutationReport::parse_outcomes(&json).ok()
}

pub fn run_rotating_crate_mutants(
    runner: &mut dyn MutantRunner,
    repo: &Path,
    manifest: Option<&Path>,
    state: &mut RefactorTestsState,
    crates: &[String],
    now: i64,
    say: &mut dyn FnMut(&str),
) -> Option<(String, MutationReport)> {
    let chosen = state.pick_next_crate(crates)?;
    let shard = format!("1/{}", crates.len().clamp(1, MUTANTS_CAP));
    let res = runner.run_crate(repo, manifest, &chosen, Some(&shard));
    if res.missing {
        say("finder: cargo-mutants is not installed; skipping rotating crate mutation scan");
        return None;
    }
    let json = res.outcomes_json?;
    let report = MutationReport::parse_outcomes(&json).ok()?;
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

fn has_attr(attrs: &[syn::Attribute], name: &str) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident(name)
            || a.path()
                .segments
                .last()
                .is_some_and(|seg| seg.ident == name)
    })
}

fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.meta
                .require_list()
                .is_ok_and(|list| list.tokens.to_string().contains("test"))
    })
}

struct FnAnalysis {
    real_asserts: usize,
    is_ok_only_asserts: usize,
    tautologies: Vec<String>,
    source_greps: usize,
    struct_bindings: BTreeMap<String, BTreeSet<String>>,
    assert_sig: Vec<String>,
}

impl FnAnalysis {
    fn new() -> Self {
        Self {
            real_asserts: 0,
            is_ok_only_asserts: 0,
            tautologies: vec![],
            source_greps: 0,
            struct_bindings: BTreeMap::new(),
            assert_sig: vec![],
        }
    }
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn split_top_level_args(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut in_str = false;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
            in_str = !in_str;
        } else if !in_str {
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    parts.push(text[start..i].trim().to_string());
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start < text.len() {
        parts.push(text[start..].trim().to_string());
    }
    parts
}

impl<'ast> Visit<'ast> for FnAnalysis {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        if let Stmt::Local(local) = stmt {
            if let (Pat::Ident(pat_ident), Some(init)) = (&local.pat, &local.init) {
                if let Expr::Struct(expr_struct) = &*init.expr {
                    let var = pat_ident.ident.to_string();
                    let mut fields = BTreeSet::new();
                    for f in &expr_struct.fields {
                        if let syn::Member::Named(id) = &f.member {
                            fields.insert(id.to_string());
                        }
                    }
                    self.struct_bindings.insert(var, fields);
                }
            }
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        let name = mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        let body = compact(&mac.tokens.to_string());
        if name == "include_str" || name == "include_bytes" {
            self.source_greps += 1;
        } else if name == "panic" || name == "unreachable" {
            self.real_asserts += 1;
        } else if name == "assert" {
            self.assert_sig.push(format!("assert:{body}"));
            let args = split_top_level_args(&body);
            let first = args.first().map_or("", String::as_str);
            if first == "true" {
                self.tautologies.push("assert!(true)".to_string());
            } else if first.ends_with(".is_ok()") || first.ends_with(".is_some()") {
                self.is_ok_only_asserts += 1;
            } else {
                self.real_asserts += 1;
            }
        } else if name == "assert_eq" || name == "assert_ne" || name == "assert_matches" {
            self.assert_sig.push(format!("{name}:{body}"));
            let args = split_top_level_args(&body);
            if name == "assert_eq" && args.len() >= 2 && args[0] == args[1] {
                self.tautologies
                    .push(format!("assert_eq!({}, {})", args[0], args[1]));
            } else if name == "assert_eq" && args.len() >= 2 && self.is_struct_self_field(&args[0])
            {
                self.tautologies
                    .push(format!("struct-literal self-field check ({})", args[0]));
            } else {
                self.real_asserts += 1;
            }
        }
        visit::visit_macro(self, mac);
    }

    fn visit_expr_macro(&mut self, expr: &'ast ExprMacro) {
        self.visit_macro(&expr.mac);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let method = call.method.to_string();
        if method.starts_with("expect_")
            || method.starts_with("assert_")
            || method.starts_with("check_")
            || method.starts_with("verify_")
        {
            self.real_asserts += 1;
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(path) = &*call.func {
            if let Some(last) = path.path.segments.last() {
                let ident = last.ident.to_string();
                if ident.starts_with("assert_")
                    || ident.starts_with("check_")
                    || ident.starts_with("verify_")
                    || ident.starts_with("expect_")
                {
                    self.real_asserts += 1;
                }
            }
        }
        visit::visit_expr_call(self, call);
    }
}

impl FnAnalysis {
    fn is_struct_self_field(&self, expr: &str) -> bool {
        let Some((var, field)) = expr.split_once('.') else {
            return false;
        };
        !field.contains('(')
            && !field.contains('.')
            && self
                .struct_bindings
                .get(var)
                .is_some_and(|fields| fields.contains(field))
    }
}

struct FileScanner<'a> {
    crate_name: &'a str,
    file: &'a str,
    in_test_context: bool,
    smells: Vec<TestSmell>,
    seen_sigs: BTreeMap<String, String>,
}

impl<'ast> Visit<'ast> for FileScanner<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        let prev = self.in_test_context;
        if is_cfg_test(&item.attrs) {
            self.in_test_context = true;
        }
        visit::visit_item_mod(self, item);
        self.in_test_context = prev;
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        if !has_attr(&item.attrs, "test") {
            visit::visit_item_fn(self, item);
            return;
        }
        if has_attr(&item.attrs, "should_panic") {
            return;
        }
        let test_name = item.sig.ident.to_string();
        let mut analysis = FnAnalysis::new();
        analysis.visit_block(&item.block);

        for t in &analysis.tautologies {
            self.smells.push(TestSmell {
                crate_name: self.crate_name.to_string(),
                file: self.file.to_string(),
                test_name: test_name.clone(),
                kind: SmellKind::Tautology,
                detail: t.clone(),
            });
        }
        if analysis.source_greps > 0 {
            self.smells.push(TestSmell {
                crate_name: self.crate_name.to_string(),
                file: self.file.to_string(),
                test_name: test_name.clone(),
                kind: SmellKind::SourceTextGrep,
                detail: "uses include_str!/include_bytes! inside #[test]".to_string(),
            });
        }
        if analysis.real_asserts == 0 && analysis.tautologies.is_empty() {
            if analysis.is_ok_only_asserts > 0 {
                self.smells.push(TestSmell {
                    crate_name: self.crate_name.to_string(),
                    file: self.file.to_string(),
                    test_name: test_name.clone(),
                    kind: SmellKind::HollowIsOkOnly,
                    detail: "only asserts is_ok()/is_some() with no behaviour check".to_string(),
                });
            } else {
                self.smells.push(TestSmell {
                    crate_name: self.crate_name.to_string(),
                    file: self.file.to_string(),
                    test_name: test_name.clone(),
                    kind: SmellKind::HollowNoAssert,
                    detail: "has no assertions or mock expectations".to_string(),
                });
            }
        }
        if analysis.assert_sig.len() >= 2 {
            let sig = analysis.assert_sig.join(";");
            if let Some(first_test) = self.seen_sigs.get(&sig) {
                self.smells.push(TestSmell {
                    crate_name: self.crate_name.to_string(),
                    file: self.file.to_string(),
                    test_name: test_name.clone(),
                    kind: SmellKind::RedundantBlock,
                    detail: format!("repeats identical assertion block from `{first_test}`"),
                });
            } else {
                self.seen_sigs.insert(sig, test_name);
            }
        }
    }
}

pub fn should_skip_file(rel: &str) -> bool {
    if rel.contains("codeguard") {
        return true;
    }
    let file_name = Path::new(rel)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    matches!(
        file_name,
        "all.rs" | "string_errors.rs" | "world_roles.rs" | "partsheet.rs"
    )
}

pub fn scan_source(crate_name: &str, file: &str, src: &str) -> Vec<TestSmell> {
    if should_skip_file(file) {
        return vec![];
    }
    let Ok(parsed) = syn::parse_file(src) else {
        return vec![];
    };
    let mut scanner = FileScanner {
        crate_name,
        file,
        in_test_context: file.contains("/tests/"),
        smells: vec![],
        seen_sigs: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    scanner.smells
}

pub fn crate_name_for_path(rel: &str) -> Option<String> {
    if rel.starts_with("dev/board-window/crates/reader/") {
        return Some("prw-dev-reader".to_string());
    }
    if rel.starts_with("dev/board-window/crates/ui/") {
        return Some("prw-dev-ui".to_string());
    }
    if rel.starts_with("dev/board-window/") {
        return Some("prw-dev".to_string());
    }
    if rel.starts_with("dev/ticketboard/") {
        return Some("ticketboard".to_string());
    }
    if rel.starts_with("dev/cargo-slot/") {
        return Some("cargo-slot".to_string());
    }
    let rest = rel.strip_prefix("crates/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.first() == Some(&"features") {
        parts.get(1).map(|s| (*s).to_string())
    } else {
        parts.first().map(|s| (*s).to_string())
    }
}

pub fn scan_repos(app_repo: &Path, dev_repo: &Path) -> UselessTestScan {
    let mut smells = Vec::new();
    let mut roots = vec![(app_repo, "crates")];
    roots.push((dev_repo, "dev"));
    for (base, sub) in roots {
        let mut files = Vec::new();
        walk_rs(&base.join(sub), base, &mut files);
        for rel in files {
            if should_skip_file(&rel) {
                continue;
            }
            let Some(crate_name) = crate_name_for_path(&rel) else {
                continue;
            };
            if let Ok(content) = fs::read_to_string(base.join(&rel)) {
                if content.contains("#[test]") {
                    smells.extend(scan_source(&crate_name, &rel, &content));
                }
            }
        }
    }
    let mut by_crate: BTreeMap<String, u64> = BTreeMap::new();
    for smell in &smells {
        *by_crate.entry(smell.crate_name.clone()).or_default() += 1;
    }
    let mut measures: Vec<Measure> = by_crate
        .into_iter()
        .map(|(what, number)| Measure {
            kind: Kind::UselessTests,
            what,
            number,
        })
        .collect();
    measures.sort_by(|a, b| {
        Reverse(a.number)
            .cmp(&Reverse(b.number))
            .then_with(|| a.what.cmp(&b.what))
    });
    measures.truncate(TOP);
    UselessTestScan { smells, measures }
}

fn walk_rs(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if name != "target" && name != ".git" && name != "node_modules" {
                walk_rs(&path, root, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}
