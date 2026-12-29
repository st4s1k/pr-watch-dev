use super::cargo::{Checks, BOARD_CRATE, CARGO_MISSING, CRATES};
use super::lints::Lints;
use super::packages::{Packages, GUARD_PACKAGE};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::Path;

const LARGE_HARNESSES: [&str; 3] = [BOARD_CRATE, "crates/window", "crates/ticket-workflow"];

fn is_mod_ident(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_wide_file(rest: &str) -> bool {
    matches!(
        rest,
        "Cargo.toml"
            | "Cargo.lock"
            | "clippy.toml"
            | ".config/nextest.toml"
            | "build.rs"
            | "src/lib.rs"
            | "src/main.rs"
            | "tests/all.rs"
            | "tests/testsuite/main.rs"
    ) || rest.starts_with("tests/common/")
        || rest.starts_with("tests/testsuite/common/")
        || Path::new(rest).extension() != Some(OsStr::new("rs"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrateScope {
    pub wide: bool,
    pub src: bool,
    pub modules: BTreeSet<String>,
}

impl CrateScope {
    pub fn is_large_harness(dir: &str) -> bool {
        LARGE_HARNESSES.contains(&dir)
    }

    pub fn record(&mut self, rest: &str) {
        let rest = rest
            .strip_prefix("crates/ui/")
            .or_else(|| rest.strip_prefix("crates/reader/"))
            .unwrap_or(rest);
        if is_wide_file(rest) {
            self.wide = true;
            return;
        }
        if let Some(inside) = rest.strip_prefix("src/") {
            self.src = true;
            let without_ext = inside.strip_suffix(".rs").unwrap_or(inside);
            let parts: Vec<&str> = without_ext.split('/').collect();
            for (i, part) in parts.iter().enumerate() {
                let is_last = i + 1 == parts.len();
                if i == 0 && !is_last && *part == "bin" {
                    continue;
                }
                if is_last && *part == "mod" {
                    continue;
                }
                if is_mod_ident(part) {
                    self.modules.insert((*part).to_string());
                }
            }
            return;
        }
        if let Some(inside) = rest.strip_prefix("tests/") {
            let rel = inside.strip_prefix("testsuite/").unwrap_or(inside);
            let first = rel.split('/').next().unwrap_or("");
            let name = first.strip_suffix(".rs").unwrap_or(first);
            if is_mod_ident(name) {
                self.modules.insert(name.to_string());
            } else {
                self.wide = true;
            }
            return;
        }
        self.wide = true;
    }

    pub fn quick_filter(&self) -> Option<String> {
        if self.wide || (!self.src && self.modules.is_empty()) {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        if self.src {
            parts.push("kind(lib)".to_string());
            parts.push("kind(bin)".to_string());
        }
        for module in &self.modules {
            parts.push(format!("test(/^{module}::/)"));
        }
        Some(parts.join(" | "))
    }

    pub fn grouped(expr: &str) -> String {
        if expr.contains(" | ") {
            format!("({expr})")
        } else {
            expr.to_string()
        }
    }
}

fn crate_relative(path: &str) -> Option<(String, &str)> {
    for dir in CRATES {
        if let Some(rest) = path.strip_prefix(dir).and_then(|r| r.strip_prefix('/')) {
            return Some((dir.to_string(), rest));
        }
    }
    let dir = Checks::crate_dir(path)?;
    let rest = path.strip_prefix(&dir)?.strip_prefix('/')?;
    Some((dir, rest))
}

pub(super) fn scopes_of(files: &[String]) -> BTreeMap<String, CrateScope> {
    let mut scopes: BTreeMap<String, CrateScope> = BTreeMap::new();
    for path in files {
        if let Some((dir, rest)) = crate_relative(path) {
            scopes.entry(dir).or_default().record(rest);
        }
    }
    scopes
}

const MACOS_FILES: [&str; 8] = [
    "notifier.rs",
    "dock.rs",
    "loginlaunch.rs",
    "macbar.rs",
    "macpanel.rs",
    "processactivity.rs",
    "smlogin.rs",
    "trash.rs",
];
const MACOS_MARKERS: [&str; 4] = ["target_os = \"macos\"", "objc2", "tray_icon", "tray-icon"];

fn is_rust_or_manifest(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| e == "rs")
        || Path::new(path)
            .file_name()
            .is_some_and(|name| name == "Cargo.toml")
}

pub(super) fn is_macos_path(path: &str) -> bool {
    is_rust_or_manifest(path)
        && (path.starts_with("dev/board-window/src/tray/")
            || Path::new(path)
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| MACOS_FILES.contains(&name)))
}

pub(super) fn has_macos_marker(
    path: &str,
    file_at: &mut impl FnMut(&str) -> Option<String>,
) -> bool {
    is_rust_or_manifest(path)
        && file_at(path).is_some_and(|text| MACOS_MARKERS.iter().any(|m| text.contains(m)))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Platform {
    #[default]
    Any,
    MacOs,
}

impl Platform {
    pub fn of(macos: bool) -> Self {
        if macos {
            Self::MacOs
        } else {
            Self::Any
        }
    }

    pub fn needs_macos(self) -> bool {
        self == Self::MacOs
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickSkip {
    pub crates: Vec<&'static str>,
    pub touched: Vec<String>,
    pub skills: bool,
}

impl QuickSkip {
    pub fn is_empty(&self) -> bool {
        self.crates.is_empty() && self.touched.is_empty() && !self.skills
    }
}

pub(super) fn skip_covered_quick(checks: &mut Checks, cars: &[(Checks, bool)]) {
    for &dir in &checks.crates {
        let mut owners = cars
            .iter()
            .filter(|(car, _)| car.crates.contains(&dir) || (dir == BOARD_CRATE && car.devboard));
        if let (Some((_, true)), None) = (owners.next(), owners.next()) {
            checks.skip_quick.crates.push(dir);
        }
    }
    for dir in &checks.touched {
        let mut owners = cars
            .iter()
            .filter(|(car, _)| car.touched.iter().any(|t| t == dir));
        if let (Some((_, true)), None) = (owners.next(), owners.next()) {
            checks.skip_quick.touched.push(dir.clone());
        }
    }
    if checks.skills.is_changed() {
        let mut owners = cars.iter().filter(|(car, _)| car.skills.is_changed());
        if let (Some((_, true)), None) = (owners.next(), owners.next()) {
            checks.skip_quick.skills = true;
        }
    }
}

const FMT: (&str, &[&str]) = ("fmt", &["fmt", "--check"]);
const CLIPPY: (&str, &[&str]) = (Lints::STEP, &Lints::ARGS);
const GUARD_TEST: (&str, &[&str]) = (
    "guard test",
    &["nextest", "run", "--no-fail-fast", "-p", GUARD_PACKAGE],
);
const DOCTEST: (&str, &[&str]) = ("doctest", &["test", "--doc"]);

pub(super) type Step = (&'static str, Vec<String>);

fn owned((name, args): (&'static str, &[&str])) -> Step {
    (name, args.iter().map(ToString::to_string).collect())
}

fn of_crate(step: (&'static str, &[&str]), dir: &str, packages: &[&str]) -> Step {
    let (name, mut words) = owned(step);
    let manifest = format!("{dir}/Cargo.toml");
    let mut insert = vec!["--manifest-path".to_string(), manifest];
    for package in packages {
        insert.push("-p".to_string());
        insert.push((*package).to_string());
    }
    words.splice(1..1, insert);
    (name, words)
}

fn crate_test(name: &'static str, dir: &str, packages: &[&str]) -> Step {
    let manifest = format!("{dir}/Cargo.toml");
    let mut words: Vec<String> = [
        "nextest",
        "run",
        "--no-fail-fast",
        "--manifest-path",
        &manifest,
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect();
    for package in packages {
        words.push("-p".to_string());
        words.push((*package).to_string());
    }
    (name, words)
}

fn filtered_crate_test(name: &'static str, dir: &str, packages: &[&str], filter: &str) -> Step {
    let manifest = format!("{dir}/Cargo.toml");
    let mut words: Vec<String> = [
        "nextest",
        "run",
        "--no-fail-fast",
        "--no-tests=pass",
        "--manifest-path",
        &manifest,
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect();
    for package in packages {
        words.push("-p".to_string());
        words.push((*package).to_string());
    }
    words.push("-E".to_string());
    words.push(filter.to_string());
    (name, words)
}

#[derive(Clone, Copy)]
pub(super) struct RepoLayout {
    pub guard: bool,
    pub board: bool,
}

impl Default for RepoLayout {
    fn default() -> Self {
        Self {
            guard: true,
            board: true,
        }
    }
}

impl RepoLayout {
    pub(super) fn of(root: &std::path::Path) -> Self {
        let has_root = root.join("Cargo.toml").is_file();
        let has_board = root.join(BOARD_CRATE).join("Cargo.toml").is_file();
        match (has_root, has_board) {
            (true, false) => Self {
                guard: true,
                board: false,
            },
            (false, true) => Self {
                guard: false,
                board: true,
            },
            _ => Self::default(),
        }
    }
}

pub(super) fn phases(checks: &Checks, packages: &Packages, doctests: bool) -> [Vec<Step>; 3] {
    phases_with(checks, packages, doctests, RepoLayout::default())
}

pub(super) fn phases_with(
    checks: &Checks,
    packages: &Packages,
    doctests: bool,
    layout: RepoLayout,
) -> [Vec<Step>; 3] {
    let (mut fmt, mut quick, mut slow) = (vec![], vec![], vec![]);
    if checks.app {
        fmt.push(owned(FMT));
        quick.push(owned(CLIPPY));
        if !packages.dev.is_empty() {
            quick.push((Lints::DEV_STEP, packages.dev_clippy()));
        }
    }
    let packages_for = |dir: &str| {
        if dir == BOARD_CRATE {
            checks.board_scoped()
        } else {
            &[]
        }
    };
    for dir in &checks.crates {
        let scoped = packages_for(dir);
        fmt.push(of_crate(FMT, dir, scoped));
        quick.push(of_crate(CLIPPY, dir, scoped));
    }
    if !checks.is_empty() && layout.guard {
        quick.push(owned(GUARD_TEST));
    }
    let quick_touched: Vec<String> = checks
        .touched
        .iter()
        .filter(|dir| !checks.skip_quick.touched.contains(dir))
        .cloned()
        .collect();
    let quick_skills = checks.skills.is_changed() && !checks.skip_quick.skills;
    if let Some(args) = packages.touched_test(&quick_touched, quick_skills, &checks.scopes) {
        quick.push(("touched test", args));
    }
    for dir in &checks.crates {
        let filter = checks.large_quick_filter(dir);
        let scoped = packages_for(dir);
        let name = if *dir == BOARD_CRATE {
            "devboard test"
        } else {
            "crate test"
        };
        if !checks.skip_quick.crates.contains(dir) {
            quick.push(match &filter {
                Some(expr) => filtered_crate_test(name, dir, scoped, &CrateScope::grouped(expr)),
                None => crate_test(name, dir, scoped),
            });
        }
        if let Some(expr) = filter {
            slow.push(filtered_crate_test(
                name,
                dir,
                scoped,
                &format!("not ({expr})"),
            ));
        }
    }
    if checks.app {
        slow.push(("test", packages.app_test(&checks.touched, &checks.scopes)));
        if !packages.dev.is_empty() {
            slow.push(("dev test", packages.dev_test()));
        }
        if doctests {
            slow.push(owned(DOCTEST));
        }
    }
    if checks.devboard && layout.board && !checks.crates.contains(&BOARD_CRATE) {
        slow.push(crate_test("devboard test", BOARD_CRATE, &[]));
    }
    [fmt, quick, slow]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotWait {
    Block,
    SkipIfBusy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CargoEnd {
    Ran(Vec<String>),
    Skipped,
    Cancelled,
}

impl CargoEnd {
    pub fn into_bad(self) -> Vec<String> {
        match self {
            CargoEnd::Ran(bad) => bad,
            CargoEnd::Skipped | CargoEnd::Cancelled => vec![],
        }
    }

    pub(super) fn span_fields(&self) -> (&'static str, usize) {
        match self {
            CargoEnd::Skipped => ("skipped", 0),
            CargoEnd::Cancelled => ("cancelled", 0),
            CargoEnd::Ran(bad) => {
                let result = match bad.first() {
                    None => "pass",
                    Some(step) if step == CARGO_MISSING => "missing",
                    Some(_) => "fail",
                };
                (result, bad.len())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Steps {
    All,
    Quick,
    Fmt,
    Rest,
}

impl Steps {
    pub(super) fn of(self, [fmt, quick, slow]: [Vec<Step>; 3]) -> [Vec<Step>; 3] {
        match self {
            Steps::All => [fmt, quick, slow],
            Steps::Quick => [fmt, quick, vec![]],
            Steps::Fmt => [fmt, vec![], vec![]],
            Steps::Rest => [vec![], vec![], slow],
        }
    }

    pub fn any(self, checks: &Checks) -> bool {
        let steps = self.of(phases(checks, &Packages::default(), false));
        steps.iter().any(|part| !part.is_empty())
    }

    pub fn name(self) -> &'static str {
        match self {
            Steps::Quick => "quick checks (fmt, clippy, guard + touched tests)",
            Steps::Fmt => "fmt",
            Steps::All | Steps::Rest => "cargo tests",
        }
    }

    pub fn log(self) -> &'static str {
        match self {
            Steps::Quick => "quick",
            Steps::Fmt => "fmt",
            Steps::All | Steps::Rest => "cargo",
        }
    }
}
