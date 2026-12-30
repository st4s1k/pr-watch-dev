use std::collections::BTreeSet;
use std::path::Path;
use syn::visit::{self, Visit};
use syn::{
    Expr, ExprCall, ExprIf, ExprMacro, ExprMethodCall, ExprPath, ImplItemFn, ItemFn, Lit, Macro,
    Stmt,
};

pub(super) fn has_attr(attrs: &[syn::Attribute], name: &str) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident(name)
            || a.path()
                .segments
                .last()
                .is_some_and(|seg| seg.ident == name)
    })
}

pub(super) fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.meta
                .require_list()
                .is_ok_and(|list| list.tokens.to_string().contains("test"))
    })
}

pub(super) fn is_asserting_method(method: &str) -> bool {
    method.starts_with("expect_")
        || method.starts_with("assert_")
        || method.starts_with("check_")
        || method.starts_with("verify_")
        || method.starts_with("get_by_")
        || method.starts_with("get_all_by_")
        || method == "snapshot"
        || method.starts_with("snapshot_")
        || method.starts_with("try_snapshot")
}

pub(super) fn is_asserting_fn(ident: &str) -> bool {
    ident.starts_with("assert_")
        || ident.starts_with("check_")
        || ident.starts_with("verify_")
        || ident.starts_with("expect_")
}

fn is_ignored_local_helper_name(name: &str) -> bool {
    matches!(
        name,
        "new" | "default" | "from" | "into" | "clone" | "fmt" | "drop"
    )
}

fn is_ignored_cross_file_helper_name(name: &str) -> bool {
    is_ignored_local_helper_name(name)
        || matches!(
            name,
            "build"
                | "init"
                | "setup"
                | "run"
                | "get"
                | "set"
                | "push"
                | "pop"
                | "len"
                | "is_empty"
                | "read"
                | "write"
                | "open"
                | "close"
                | "parse"
                | "load"
                | "save"
                | "add"
                | "remove"
                | "world"
                | "make"
                | "fresh"
                | "ready"
                | "fixture"
        )
}

pub(super) fn is_source_include(mac: &Macro) -> bool {
    let raw = mac.tokens.to_string();
    let mut paths = Vec::new();
    let mut rest = raw.as_str();
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else {
            break;
        };
        paths.push(&rest[..end]);
        rest = &rest[end + 1..];
    }
    if paths.is_empty() {
        return false;
    }
    let joined = paths.concat();
    let ext = Path::new(&joined)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some(
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "py"
                | "sh"
                | "bash"
                | "zsh"
                | "swift"
        )
    )
}

fn matching_open_paren(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    for i in (0..bytes.len()).rev() {
        let b = bytes[i];
        if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
            in_str = !in_str;
        } else if !in_str {
            match b {
                b')' => depth += 1,
                b'(' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

pub(super) fn is_predicate_is_ok_or_some(first: &str) -> bool {
    let Some(recv) = first
        .strip_suffix(".is_ok()")
        .or_else(|| first.strip_suffix(".is_some()"))
    else {
        return false;
    };
    if recv.contains("query_by_") || recv.contains("query_all_by_") {
        return true;
    }
    if !recv.ends_with(')') {
        return false;
    }
    let Some(open) = matching_open_paren(recv) else {
        return false;
    };
    let inner = &recv[open + 1..recv.len() - 1];
    if !inner.is_empty() {
        return true;
    }
    let before = &recv[..open];
    let callee = before
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .next()
        .unwrap_or("");
    matches!(
        callee,
        "check" | "validate" | "verify" | "is_valid" | "parse" | "matches"
    )
}

pub(super) fn proptest_body_asserts(body: &str) -> bool {
    body.contains("prop_assert")
        || body.contains("assert!")
        || body.contains("assert_eq!")
        || body.contains("assert_ne!")
        || body.contains("panic!")
}

pub(super) fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

pub(super) fn split_top_level_args(text: &str) -> Vec<String> {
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

struct ReturnFinder(bool);

impl<'ast> Visit<'ast> for ReturnFinder {
    fn visit_expr_return(&mut self, _: &'ast syn::ExprReturn) {
        self.0 = true;
    }
}

pub(super) fn expr_has_return(expr: &Expr) -> bool {
    let mut finder = ReturnFinder(false);
    finder.visit_expr(expr);
    finder.0
}

pub(super) fn block_has_return(block: &syn::Block) -> bool {
    let mut finder = ReturnFinder(false);
    finder.visit_block(block);
    finder.0
}

struct EnvFinder(bool);

impl<'ast> Visit<'ast> for EnvFinder {
    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        if path
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "var" || seg.ident == "var_os")
        {
            self.0 = true;
        }
        visit::visit_expr_path(self, path);
    }

    fn visit_lit(&mut self, lit: &'ast Lit) {
        if let Lit::Str(s) = lit {
            if s.value() == "PRW_PICTURES" {
                self.0 = true;
            }
        }
    }
}

pub(super) fn expr_mentions_env(expr: &Expr) -> bool {
    let mut finder = EnvFinder(false);
    finder.visit_expr(expr);
    finder.0
}

struct FnSummary {
    name: String,
    is_test: bool,
    direct_assert: bool,
    direct_picture_or_env: bool,
    callees: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct HelperIndex {
    pub(super) asserting: BTreeSet<String>,
    pub(super) picture_or_env: BTreeSet<String>,
    pub(super) spawned_tests: BTreeSet<String>,
    fns: Vec<FnSummary>,
}

impl HelperIndex {
    pub(super) fn from_file(parsed: &syn::File) -> Self {
        let mut index = Self::default();
        index.collect_file(parsed, false);
        index.propagate(false);
        index
    }

    pub(super) fn collect_file(&mut self, parsed: &syn::File, cross_file: bool) {
        let mut collector = HelperCollector {
            fns: Vec::new(),
            has_current_exe: false,
            str_literals: Vec::new(),
        };
        collector.visit_file(parsed);
        if collector.has_current_exe {
            for lit in collector.str_literals {
                let tail = lit.rsplit("::").next().unwrap_or(&lit);
                if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    self.spawned_tests.insert(tail.to_string());
                }
            }
        }
        if cross_file {
            self.fns.extend(
                collector
                    .fns
                    .into_iter()
                    .filter(|f| !f.is_test && !is_ignored_cross_file_helper_name(&f.name)),
            );
        } else {
            self.fns.extend(collector.fns);
        }
    }

    pub(super) fn propagate(&mut self, cross_file: bool) {
        let skip = |name: &str| {
            if cross_file {
                is_ignored_cross_file_helper_name(name)
            } else {
                is_ignored_local_helper_name(name)
            }
        };
        for f in &self.fns {
            if f.is_test || skip(&f.name) {
                continue;
            }
            if f.direct_assert {
                self.asserting.insert(f.name.clone());
            }
            if f.direct_picture_or_env {
                self.picture_or_env.insert(f.name.clone());
            }
        }
        loop {
            let mut changed = false;
            for f in &self.fns {
                if f.is_test || skip(&f.name) {
                    continue;
                }
                if !self.asserting.contains(&f.name)
                    && f.callees.iter().any(|c| self.asserting.contains(c))
                {
                    self.asserting.insert(f.name.clone());
                    changed = true;
                }
                if !self.picture_or_env.contains(&f.name)
                    && f.callees.iter().any(|c| self.picture_or_env.contains(c))
                {
                    self.picture_or_env.insert(f.name.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
}

struct FnProbe {
    direct_assert: bool,
    direct_picture_or_env: bool,
    callees: BTreeSet<String>,
    has_current_exe: bool,
    str_literals: Vec<String>,
}

impl FnProbe {
    fn new() -> Self {
        Self {
            direct_assert: false,
            direct_picture_or_env: false,
            callees: BTreeSet::new(),
            has_current_exe: false,
            str_literals: Vec::new(),
        }
    }
}

impl<'ast> Visit<'ast> for FnProbe {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        if let Stmt::Local(local) = stmt {
            if let Some(init) = &local.init {
                if let Some((_, diverge)) = &init.diverge {
                    if expr_mentions_env(&init.expr) && expr_has_return(diverge) {
                        self.direct_picture_or_env = true;
                    }
                }
            }
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr_if(&mut self, expr: &'ast ExprIf) {
        if expr_mentions_env(&expr.cond) && block_has_return(&expr.then_branch) {
            self.direct_picture_or_env = true;
        }
        visit::visit_expr_if(self, expr);
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        let name = mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        if matches!(
            name.as_str(),
            "assert"
                | "assert_eq"
                | "assert_ne"
                | "assert_matches"
                | "debug_assert"
                | "debug_assert_eq"
                | "debug_assert_ne"
                | "prop_assert"
                | "prop_assert_eq"
                | "prop_assert_ne"
                | "panic"
                | "unreachable"
        ) || (name == "proptest" && proptest_body_asserts(&compact(&mac.tokens.to_string())))
        {
            self.direct_assert = true;
        }
        visit::visit_macro(self, mac);
    }

    fn visit_expr_macro(&mut self, expr: &'ast ExprMacro) {
        self.visit_macro(&expr.mac);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let method = call.method.to_string();
        if is_asserting_method(&method) {
            self.direct_assert = true;
        }
        self.callees.insert(method);
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(path) = &*call.func {
            if let Some(last) = path.path.segments.last() {
                let ident = last.ident.to_string();
                if ident == "current_exe" {
                    self.has_current_exe = true;
                }
                if is_asserting_fn(&ident) {
                    self.direct_assert = true;
                }
                self.callees.insert(ident);
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_lit(&mut self, lit: &'ast Lit) {
        if let Lit::Str(s) = lit {
            let val = s.value();
            if val == "PRW_PICTURES" {
                self.direct_picture_or_env = true;
            }
            self.str_literals.push(val);
        }
    }
}

struct HelperCollector {
    fns: Vec<FnSummary>,
    has_current_exe: bool,
    str_literals: Vec<String>,
}

impl HelperCollector {
    fn record(&mut self, name: String, is_test: bool, block: &syn::Block) {
        let mut probe = FnProbe::new();
        probe.visit_block(block);
        self.has_current_exe |= probe.has_current_exe;
        self.str_literals.extend(probe.str_literals);
        self.fns.push(FnSummary {
            name,
            is_test,
            direct_assert: probe.direct_assert,
            direct_picture_or_env: probe.direct_picture_or_env,
            callees: probe.callees,
        });
    }
}

impl<'ast> Visit<'ast> for HelperCollector {
    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        let is_test = has_attr(&item.attrs, "test");
        self.record(item.sig.ident.to_string(), is_test, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        let is_test = has_attr(&item.attrs, "test");
        self.record(item.sig.ident.to_string(), is_test, &item.block);
        visit::visit_impl_item_fn(self, item);
    }
}
