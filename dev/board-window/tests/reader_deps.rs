use prw_dev::program::Program;
use std::path::Path;
use std::process::Command;

const FORBIDDEN: &[&str] = &[
    "eframe ",
    "egui ",
    "egui_plot ",
    "egui_extras ",
    "egui_commonmark ",
    "egui_kittest ",
    "wgpu ",
    "prw-ui ",
    "reqwest ",
    "anyhow ",
    "tray-icon ",
    "winit ",
    "rfd ",
    "resvg ",
    "objc2-app-kit ",
    "objc2-foundation ",
    "prw-adapters ",
    "prw-errors ",
    "prw-updates ",
    "prw-writing ",
];

#[test]
fn prw_dev_reader_tree_has_no_gui_http_or_anyhow_deps() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let out = Command::new(Program::cargo_of_env())
        .args([
            "tree",
            "--manifest-path",
            &manifest.display().to_string(),
            "-p",
            "prw-dev-reader",
            "--all-targets",
        ])
        .output()
        .expect("cargo tree runs");
    assert!(
        out.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree = String::from_utf8_lossy(&out.stdout);
    let hit: Vec<&str> = FORBIDDEN
        .iter()
        .copied()
        .filter(|dep| tree.contains(dep))
        .collect();
    assert!(
        hit.is_empty(),
        "forbidden deps in prw-dev-reader: {hit:?}\n{tree}"
    );
}
