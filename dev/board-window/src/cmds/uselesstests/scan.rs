use super::helpers::{
    block_has_return, compact, expr_has_return, expr_mentions_env, has_attr, is_asserting_fn,
    is_asserting_method, is_cfg_test, is_predicate_is_ok_or_some, is_source_include,
    proptest_body_asserts, split_top_level_args, HelperIndex,
};
use super::{SmellKind, TestSmell, UselessTestScan, TOP};
use crate::cmds::refactorfind::{Kind, Measure};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};
use syn::{
    BinOp, Expr, ExprBinary, ExprCall, ExprField, ExprIf, ExprMacro, ExprMethodCall, ExprPath,
    ExprUnary, ItemFn, ItemMod, Lit, Macro, Member, Pat, Stmt, UnOp,
};

struct FnAnalysis<'a> {
    helpers: &'a HelperIndex,
    real_asserts: usize,
    is_ok_only_asserts: usize,
    is_picture_or_env: bool,
    tautologies: Vec<String>,
    source_greps: usize,
    struct_bindings: BTreeMap<String, BTreeSet<String>>,
    assert_sig: Vec<String>,
    body_sig: Vec<String>,
}

impl<'a> FnAnalysis<'a> {
    fn new(helpers: &'a HelperIndex) -> Self {
        Self {
            helpers,
            real_asserts: 0,
            is_ok_only_asserts: 0,
            is_picture_or_env: false,
            tautologies: vec![],
            source_greps: 0,
            struct_bindings: BTreeMap::new(),
            assert_sig: vec![],
            body_sig: vec![],
        }
    }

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

fn binop_tag(op: &BinOp) -> &'static str {
    match op {
        BinOp::Add(_) | BinOp::AddAssign(_) => "+",
        BinOp::Sub(_) | BinOp::SubAssign(_) => "-",
        BinOp::Mul(_) | BinOp::MulAssign(_) => "*",
        BinOp::Div(_) | BinOp::DivAssign(_) => "/",
        BinOp::Rem(_) | BinOp::RemAssign(_) => "%",
        BinOp::And(_) => "&&",
        BinOp::Or(_) => "||",
        BinOp::BitXor(_) | BinOp::BitXorAssign(_) => "^",
        BinOp::BitAnd(_) | BinOp::BitAndAssign(_) => "&",
        BinOp::BitOr(_) | BinOp::BitOrAssign(_) => "|",
        BinOp::Shl(_) | BinOp::ShlAssign(_) => "<<",
        BinOp::Shr(_) | BinOp::ShrAssign(_) => ">>",
        BinOp::Eq(_) => "==",
        BinOp::Lt(_) => "<",
        BinOp::Le(_) => "<=",
        BinOp::Ne(_) => "!=",
        BinOp::Ge(_) => ">=",
        BinOp::Gt(_) => ">",
        _ => "op",
    }
}

fn unop_tag(op: UnOp) -> &'static str {
    match op {
        UnOp::Deref(_) => "*",
        UnOp::Not(_) => "!",
        UnOp::Neg(_) => "-",
        _ => "uop",
    }
}

impl<'ast> Visit<'ast> for FnAnalysis<'_> {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        if let Stmt::Local(local) = stmt {
            if let Pat::Ident(pat_ident) = &local.pat {
                self.body_sig.push(format!("let:{}", pat_ident.ident));
            }
            if let Some(init) = &local.init {
                if let Some((_, diverge)) = &init.diverge {
                    if expr_mentions_env(&init.expr) && expr_has_return(diverge) {
                        self.is_picture_or_env = true;
                    }
                }
                if let (Pat::Ident(pat_ident), Expr::Struct(expr_struct)) =
                    (&local.pat, &*init.expr)
                {
                    if pat_ident.mutability.is_none() {
                        let var = pat_ident.ident.to_string();
                        let mut fields = BTreeSet::new();
                        for f in &expr_struct.fields {
                            if let Member::Named(id) = &f.member {
                                fields.insert(id.to_string());
                            }
                        }
                        self.struct_bindings.insert(var, fields);
                    }
                }
            }
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr_if(&mut self, expr: &'ast ExprIf) {
        self.body_sig.push("if".to_string());
        if expr_mentions_env(&expr.cond) && block_has_return(&expr.then_branch) {
            self.is_picture_or_env = true;
        }
        visit::visit_expr_if(self, expr);
    }

    fn visit_expr_match(&mut self, expr: &'ast syn::ExprMatch) {
        self.body_sig.push("match".to_string());
        visit::visit_expr_match(self, expr);
    }

    fn visit_expr_for_loop(&mut self, expr: &'ast syn::ExprForLoop) {
        self.body_sig.push("for".to_string());
        visit::visit_expr_for_loop(self, expr);
    }

    fn visit_expr_while(&mut self, expr: &'ast syn::ExprWhile) {
        self.body_sig.push("while".to_string());
        visit::visit_expr_while(self, expr);
    }

    fn visit_expr_binary(&mut self, expr: &'ast ExprBinary) {
        self.body_sig.push(binop_tag(&expr.op).to_string());
        visit::visit_expr_binary(self, expr);
    }

    fn visit_expr_unary(&mut self, expr: &'ast ExprUnary) {
        self.body_sig.push(unop_tag(expr.op).to_string());
        visit::visit_expr_unary(self, expr);
    }

    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        let joined: Vec<String> = path
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        self.body_sig.push(format!("p:{}", joined.join("::")));
        visit::visit_expr_path(self, path);
    }

    fn visit_expr_field(&mut self, expr: &'ast ExprField) {
        match &expr.member {
            Member::Named(id) => self.body_sig.push(format!(".{id}")),
            Member::Unnamed(idx) => self.body_sig.push(format!(".{}", idx.index)),
        }
        visit::visit_expr_field(self, expr);
    }

    fn visit_lit(&mut self, lit: &'ast Lit) {
        match lit {
            Lit::Str(s) => {
                let val = s.value();
                if val == "PRW_PICTURES" {
                    self.is_picture_or_env = true;
                }
                self.body_sig.push(format!("s:{val}"));
            }
            Lit::Int(n) => self.body_sig.push(format!("i:{}", n.base10_digits())),
            Lit::Float(n) => self.body_sig.push(format!("f:{}", n.base10_digits())),
            Lit::Bool(b) => self.body_sig.push(format!("b:{}", b.value)),
            Lit::Char(c) => self.body_sig.push(format!("c:{}", c.value())),
            Lit::Byte(b) => self.body_sig.push(format!("u:{}", b.value())),
            _ => self.body_sig.push("lit".to_string()),
        }
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        let name = mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        let body = compact(&mac.tokens.to_string());
        self.body_sig.push(format!("m:{name}:{body}"));
        if name == "include_str" || name == "include_bytes" {
            if is_source_include(mac) {
                self.source_greps += 1;
            }
        } else if name == "panic" || name == "unreachable" {
            self.real_asserts += 1;
        } else if name == "proptest" {
            if proptest_body_asserts(&body) {
                self.real_asserts += 1;
            }
        } else if matches!(name.as_str(), "assert" | "debug_assert" | "prop_assert") {
            self.assert_sig.push(format!("{name}:{body}"));
            let args = split_top_level_args(&body);
            let first = args.first().map_or("", String::as_str);
            if first == "true" {
                self.tautologies.push(format!("{name}!(true)"));
            } else if name != "prop_assert"
                && (first.ends_with(".is_ok()") || first.ends_with(".is_some()"))
                && !is_predicate_is_ok_or_some(first)
            {
                self.is_ok_only_asserts += 1;
            } else {
                self.real_asserts += 1;
            }
        } else if matches!(
            name.as_str(),
            "assert_eq"
                | "assert_ne"
                | "assert_matches"
                | "debug_assert_eq"
                | "debug_assert_ne"
                | "prop_assert_eq"
                | "prop_assert_ne"
        ) {
            self.assert_sig.push(format!("{name}:{body}"));
            let args = split_top_level_args(&body);
            let is_eq = matches!(
                name.as_str(),
                "assert_eq" | "debug_assert_eq" | "prop_assert_eq"
            );
            if is_eq && args.len() >= 2 && args[0] == args[1] {
                self.tautologies
                    .push(format!("{name}!({}, {})", args[0], args[1]));
            } else if is_eq && args.len() >= 2 && self.is_struct_self_field(&args[0]) {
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
        self.body_sig.push(format!(".{method}()"));
        if is_asserting_method(&method) || self.helpers.asserting.contains(&method) {
            self.real_asserts += 1;
        }
        if self.helpers.picture_or_env.contains(&method) {
            self.is_picture_or_env = true;
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        self.body_sig.push("()".to_string());
        if let Expr::Path(path) = &*call.func {
            if let Some(last) = path.path.segments.last() {
                let ident = last.ident.to_string();
                if is_asserting_fn(&ident) || self.helpers.asserting.contains(&ident) {
                    self.real_asserts += 1;
                }
                if self.helpers.picture_or_env.contains(&ident) {
                    self.is_picture_or_env = true;
                }
            }
        }
        visit::visit_expr_call(self, call);
    }
}

struct FileScanner<'a> {
    crate_name: &'a str,
    file: &'a str,
    helpers: &'a HelperIndex,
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
        if has_attr(&item.attrs, "should_panic") || has_attr(&item.attrs, "ignore") {
            return;
        }
        let test_name = item.sig.ident.to_string();
        if self.helpers.spawned_tests.contains(&test_name) {
            return;
        }
        let mut analysis = FnAnalysis::new(self.helpers);
        analysis.visit_block(&item.block);
        if analysis.is_picture_or_env {
            return;
        }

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
                detail: "uses include_str!/include_bytes! on source code inside #[test]"
                    .to_string(),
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
            let sig = analysis.body_sig.join(";");
            if let Some(first_test) = self.seen_sigs.get(&sig) {
                self.smells.push(TestSmell {
                    crate_name: self.crate_name.to_string(),
                    file: self.file.to_string(),
                    test_name: test_name.clone(),
                    kind: SmellKind::RedundantBlock,
                    detail: format!("repeats identical test body from `{first_test}`"),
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

fn scan_parsed(
    crate_name: &str,
    file: &str,
    parsed: &syn::File,
    helpers: &HelperIndex,
) -> Vec<TestSmell> {
    let mut scanner = FileScanner {
        crate_name,
        file,
        helpers,
        in_test_context: file.contains("/tests/"),
        smells: vec![],
        seen_sigs: BTreeMap::new(),
    };
    scanner.visit_file(parsed);
    scanner.smells
}

pub fn scan_source(crate_name: &str, file: &str, src: &str) -> Vec<TestSmell> {
    if should_skip_file(file) {
        return vec![];
    }
    let Ok(parsed) = syn::parse_file(src) else {
        return vec![];
    };
    let helpers = HelperIndex::from_file(&parsed);
    scan_parsed(crate_name, file, &parsed, &helpers)
}

fn package_name_from_toml(text: &str) -> Option<String> {
    let mut in_package = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            if key.trim() == "name" {
                let name = val.trim().trim_matches('"');
                if !name.is_empty() {
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

fn package_name_for_file(
    base: &Path,
    rel: &str,
    cache: &mut BTreeMap<PathBuf, Option<String>>,
) -> Option<String> {
    let full = base.join(rel);
    let mut dir = full.parent();
    while let Some(cur) = dir {
        let manifest = cur.join("Cargo.toml");
        if manifest.is_file() {
            let entry = cache.entry(cur.to_path_buf()).or_insert_with(|| {
                fs::read_to_string(&manifest)
                    .ok()
                    .and_then(|text| package_name_from_toml(&text))
            });
            if let Some(name) = entry {
                return Some(name.clone());
            }
        }
        if cur == base {
            break;
        }
        dir = cur.parent();
    }
    crate_name_for_path(rel)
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
        return Some("prw-cargo-slot".to_string());
    }
    let rest = rel.strip_prefix("crates/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.first() == Some(&"features") {
        return parts.get(1).map(|s| format!("prw-{s}"));
    }
    let stem = *parts.first()?;
    if matches!(
        stem,
        "pr-watch" | "ticket-workflow" | "codeguard" | "testkit" | "testprograms"
    ) {
        Some(stem.to_string())
    } else {
        Some(format!("prw-{stem}"))
    }
}

pub fn scan_repos(app_repo: &Path, dev_repo: &Path) -> UselessTestScan {
    let mut manifest_cache: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    let mut per_crate_files: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let roots = vec![(app_repo, "crates"), (dev_repo, "dev")];
    for (base, sub) in roots {
        let mut files = Vec::new();
        walk_rs(&base.join(sub), base, &mut files);
        for rel in files {
            if should_skip_file(&rel) {
                continue;
            }
            let Some(crate_name) = package_name_for_file(base, &rel, &mut manifest_cache) else {
                continue;
            };
            let is_test_dir = rel.contains("/tests/");
            if let Ok(content) = fs::read_to_string(base.join(&rel)) {
                if is_test_dir || content.contains("#[test]") {
                    per_crate_files
                        .entry(crate_name)
                        .or_default()
                        .push((rel, content));
                }
            }
        }
    }
    let mut smells = Vec::new();
    for (crate_name, entries) in per_crate_files {
        let mut parsed_files: Vec<(String, bool, syn::File)> = Vec::new();
        let mut crate_helpers = HelperIndex::default();
        for (rel, content) in entries {
            let has_tests = content.contains("#[test]");
            let is_test_dir = rel.contains("/tests/");
            let Ok(parsed) = syn::parse_file(&content) else {
                continue;
            };
            if is_test_dir {
                crate_helpers.collect_file(&parsed, true);
            }
            if has_tests {
                parsed_files.push((rel, is_test_dir, parsed));
            }
        }
        crate_helpers.propagate(true);
        for (rel, _, parsed) in parsed_files {
            let mut helpers = HelperIndex::from_file(&parsed);
            helpers
                .asserting
                .extend(crate_helpers.asserting.iter().cloned());
            helpers
                .picture_or_env
                .extend(crate_helpers.picture_or_env.iter().cloned());
            helpers
                .spawned_tests
                .extend(crate_helpers.spawned_tests.iter().cloned());
            helpers.propagate(false);
            smells.extend(scan_parsed(&crate_name, &rel, &parsed, &helpers));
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
