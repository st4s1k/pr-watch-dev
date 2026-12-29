#[allow(dead_code)]
#[path = "../reader/src/stamp.rs"]
mod stamp;
use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")));
    for path in stamp::BUILT_FROM {
        if dir.join(path).exists() {
            println!("cargo:rerun-if-changed={}", dir.join(path).display());
        }
    }
    let head_log = std::process::Command::new("git")
        .args([
            "-C",
            &dir.display().to_string(),
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "logs/HEAD",
        ])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|p| Path::new(p).exists());
    if let Some(log) = head_log {
        println!("cargo:rerun-if-changed={log}");
    }
    if let Some(sha) = stamp::Stamp::newest(dir, "HEAD") {
        println!("cargo:rustc-env=BOARD_COMMIT={sha}");
    }
}
