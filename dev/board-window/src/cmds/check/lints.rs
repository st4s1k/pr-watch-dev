use super::Check;
use crate::program::Program;
use crate::ship::cargo::BOARD_CRATE;
use crate::ship::lints::Lints;
use std::path::Path;
use std::process::Command;

pub struct LintTests;

impl LintTests {
    pub fn run(tools: &Path, tmp: Option<&Path>) -> (bool, String) {
        let mut bad: Vec<String> = vec![];
        let checks = Check::changed_checks(tools);
        for dir in &checks.crates {
            let packages = if *dir == BOARD_CRATE {
                checks.board_scoped()
            } else {
                &[]
            };
            let folder = tools.join("..").join(dir);
            let mut cargo = Command::new(Program::cargo_of_env());
            cargo
                .args(Lints::clippy_args(packages))
                .arg("--manifest-path")
                .arg(folder.join("Cargo.toml"));
            let (passed, output) = Check::command(&mut cargo, tmp);
            bad.extend(Lints::verdict(&output, passed));
        }
        (bad.is_empty(), bad.join("\n"))
    }
}
