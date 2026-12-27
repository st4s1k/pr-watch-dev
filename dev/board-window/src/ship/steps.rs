use super::cargo::{Checks, BOARD_CRATE, CARGO_MISSING};
use super::lints::Lints;
use super::packages::{Packages, GUARD_PACKAGE};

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

fn of_crate(step: (&'static str, &[&str]), dir: &str) -> Step {
    let (name, mut words) = owned(step);
    let manifest = format!("{dir}/Cargo.toml");
    words.splice(1..1, ["--manifest-path".to_string(), manifest]);
    (name, words)
}

fn crate_test(name: &'static str, dir: &str) -> Step {
    let manifest = format!("{dir}/Cargo.toml");
    let words = [
        "nextest",
        "run",
        "--no-fail-fast",
        "--manifest-path",
        &manifest,
    ];
    owned((name, &words))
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
    for dir in &checks.crates {
        fmt.push(of_crate(FMT, dir));
        quick.push(of_crate(CLIPPY, dir));
    }
    if !checks.is_empty() && layout.guard {
        quick.push(owned(GUARD_TEST));
    }
    if let Some(args) = packages.touched_test(&checks.touched, checks.skills.is_changed()) {
        quick.push(("touched test", args));
    }
    for dir in &checks.crates {
        let name = if *dir == BOARD_CRATE {
            "devboard test"
        } else {
            "crate test"
        };
        quick.push(crate_test(name, dir));
    }
    if checks.app {
        slow.push(("test", packages.app_test(&checks.touched)));
        if !packages.dev.is_empty() {
            slow.push(("dev test", packages.dev_test()));
        }
        if doctests {
            slow.push(owned(DOCTEST));
        }
    }
    if checks.devboard && layout.board && !checks.crates.contains(&BOARD_CRATE) {
        slow.push(crate_test("devboard test", BOARD_CRATE));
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
}

impl CargoEnd {
    pub fn into_bad(self) -> Vec<String> {
        match self {
            CargoEnd::Ran(bad) => bad,
            CargoEnd::Skipped => vec![],
        }
    }

    pub(super) fn span_fields(&self) -> (&'static str, usize) {
        match self {
            CargoEnd::Skipped => ("skipped", 0),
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
    Rest,
}

impl Steps {
    pub(super) fn of(self, [fmt, quick, slow]: [Vec<Step>; 3]) -> [Vec<Step>; 3] {
        match self {
            Steps::All => [fmt, quick, slow],
            Steps::Quick => [fmt, quick, vec![]],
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
            Steps::All | Steps::Rest => "cargo tests",
        }
    }

    pub fn log(self) -> &'static str {
        match self {
            Steps::Quick => "quick",
            Steps::All | Steps::Rest => "cargo",
        }
    }
}
