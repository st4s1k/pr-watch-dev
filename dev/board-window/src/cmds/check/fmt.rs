use super::Check;
use crate::program::Program;
use crate::ship::cargo::BOARD_CRATE;
use std::path::Path;
use std::process::Command;

pub struct FmtTests;

impl FmtTests {
    pub fn run(tools: &Path, tmp: Option<&Path>) -> (bool, String) {
        let mut bad: Vec<String> = vec![];
        let checks = Check::changed_checks(tools);
        for dir in &checks.crates {
            let packages = if *dir == BOARD_CRATE {
                checks.board_scoped()
            } else {
                &[]
            };
            let (passed, said) =
                Self::crate_at_packages(&tools.join("..").join(dir), packages, tmp);
            if !passed {
                bad.push(format!("cargo fmt --check fails in {dir}:\n{said}"));
            }
        }
        (bad.is_empty(), bad.join("\n"))
    }

    pub fn crate_at(folder: &Path, tmp: Option<&Path>) -> (bool, String) {
        Self::crate_at_packages(folder, &[], tmp)
    }

    fn crate_at_packages(folder: &Path, packages: &[&str], tmp: Option<&Path>) -> (bool, String) {
        let mut cargo = Command::new(Program::cargo_of_env());
        cargo
            .args(["fmt", "--check", "--manifest-path"])
            .arg(folder.join("Cargo.toml"));
        for package in packages {
            cargo.args(["-p", package]);
        }
        Check::command(&mut cargo, tmp)
    }
}
