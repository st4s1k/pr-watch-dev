use prw_dev::program::Program;
use prw_dev::ship::cargo::{Checks, BOARD_CRATES, BUILT_WITH_BOARD};
use prw_dev::ship::packages::{Packages, DEV_FILTER};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

fn metadata(dev: &[&str]) -> String {
    let mut packages = vec![json!({"name": "prw-ui", "features": {}})];
    for name in dev {
        packages.push(json!({"name": name, "features": {"dev": ["dep:puffin", "dep:prw-dev"]}}));
    }
    json!({"packages": packages}).to_string()
}

#[test]
fn new_dev_packages_are_found() {
    let found = Packages::of(&metadata(&["prw-window", "prw-app"])).unwrap();
    assert_eq!(found.dev, ["prw-window", "prw-app"]);
    assert_eq!(
        found.dev_clippy().join(" "),
        "clippy -p prw-window -p prw-app --all-targets --features dev --message-format=json"
    );
    assert_eq!(
        found.dev_test().join(" "),
        format!(
            "nextest run --no-fail-fast -p prw-window -p prw-app --features dev -E {DEV_FILTER}"
        )
    );
    assert_eq!(
        found.app_test(&[], &BTreeMap::new()).join(" "),
        "nextest run --no-fail-fast -E not package(=codeguard)"
    );
}

fn checks(files: &[&str]) -> Checks {
    let files: Vec<String> = files.iter().map(ToString::to_string).collect();
    Checks::of(&files)
}

fn touched(files: &[&str]) -> Vec<String> {
    checks(files).touched.to_vec()
}

#[test]
fn app_tests_run_only_for_the_changed_crates_and_what_uses_them() {
    let package = |name: &str, dir: &str| json!({"name": name, "manifest_path": format!("/r/{dir}/Cargo.toml"), "features": {"dev": ["dep:prw-dev"]}});
    let metadata = json!({"workspace_root": "/r", "packages": [
        package("ticket-workflow", "crates/ticket-workflow"),
        package("prw-ui", "crates/ui"),
        package("prw-chat", "crates/features/chat"),
    ]});
    let found = Packages::of(&metadata.to_string()).unwrap();
    let narrow = found.app_test(
        &touched(&[
            "crates/ui/src/lib.rs",
            "crates/features/chat/Cargo.toml",
            "docs/a.md",
        ]),
        &BTreeMap::new(),
    );
    assert!(
        narrow.contains(&"--no-tests=pass".to_string()),
        "{narrow:?}"
    );
    let e_pos = narrow.iter().position(|arg| arg == "-E").unwrap();
    let p_flags: Vec<&str> = narrow[..e_pos]
        .windows(2)
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1].as_str())
        .collect();
    assert_eq!(
        p_flags.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from(["prw-ui", "prw-chat"])
    );
    assert!(
        narrow
            .last()
            .unwrap()
            .starts_with("(rdeps(=prw-ui) | rdeps(=prw-chat)) & not "),
        "{narrow:?}"
    );
    for wide in [
        &["crates/ui/src/lib.rs", "Cargo.lock"][..],
        &["crates/gone/src/lib.rs"][..],
        &["rust/a.rs"][..],
    ] {
        let args = found.app_test(&touched(wide), &BTreeMap::new());
        assert!(!args.iter().any(|arg| arg == "-p"), "{args:?}");
        assert!(args.last().unwrap().starts_with("not "), "{args:?}");
    }
}

#[test]
fn app_test_narrows_compilation_to_transitive_reverse_deps_excluding_codeguard() {
    let package = |name: &str, dir: &str, deps: Value| {
        json!({
            "name": name,
            "manifest_path": format!("/r/{dir}/Cargo.toml"),
            "features": {"dev": ["dep:prw-dev"]},
            "dependencies": deps,
        })
    };
    let metadata = json!({
        "workspace_root": "/r",
        "packages": [
            package("prw-core", "crates/core", json!([
                {"name": "prw-ui", "kind": "dev", "source": null},
            ])),
            package("prw-ui", "crates/ui", json!([
                {"name": "prw-core", "kind": null, "source": null},
            ])),
            package("prw-window", "crates/window", json!([
                {"name": "prw-ui", "kind": "dev", "source": null},
                {"name": "prw-dev", "kind": null, "source": null, "path": "/r/dev/board-window"},
            ])),
            package("prw-cli", "crates/cli", json!([
                {"name": "prw-ui", "kind": "build", "source": null},
            ])),
            package("prw-app", "crates/app", json!([
                {"name": "prw-window", "kind": null, "source": null},
            ])),
            package("codeguard", "crates/codeguard", json!([
                {"name": "prw-core", "kind": null, "source": null},
            ])),
            package("prw-after-guard", "crates/after-guard", json!([
                {"name": "codeguard", "kind": null, "source": null},
            ])),
            package("prw-unrelated", "crates/unrelated", json!([
                {"name": "prw-core", "kind": null, "source": "registry+https://github.com/rust-lang/crates.io-index"},
            ])),
        ]
    });
    let found = Packages::of(&metadata.to_string()).unwrap();

    let args = found.app_test(&touched(&["crates/core/src/lib.rs"]), &BTreeMap::new());
    let e_pos = args.iter().position(|arg| arg == "-E").unwrap();
    let p_flags: Vec<&str> = args[..e_pos]
        .windows(2)
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1].as_str())
        .collect();
    assert_eq!(
        p_flags,
        vec![
            "prw-after-guard",
            "prw-app",
            "prw-cli",
            "prw-core",
            "prw-ui",
            "prw-window",
        ]
    );
    assert_eq!(
        args[e_pos + 1],
        "(rdeps(=prw-core)) & not package(=codeguard)"
    );

    let leaf = found.app_test(&touched(&["crates/unrelated/src/lib.rs"]), &BTreeMap::new());
    assert_eq!(
        leaf,
        [
            "nextest",
            "run",
            "--no-fail-fast",
            "--no-tests=pass",
            "-p",
            "prw-unrelated",
            "-E",
            "(rdeps(=prw-unrelated)) & not package(=codeguard)",
        ]
    );

    assert_eq!(
        found.app_test(&[], &BTreeMap::new()),
        [
            "nextest",
            "run",
            "--no-fail-fast",
            "-E",
            "not package(=codeguard)",
        ]
    );
}

#[test]
fn the_apps_nextest_file_runs_every_app_test() {
    let alone = checks(&[".config/nextest.toml"]);
    assert!(alone.app && !alone.is_empty(), "{alone:?}");
    assert!(alone.touched.is_empty(), "{alone:?}");
    let with_a_crate = checks(&["crates/ui/src/lib.rs", ".config/nextest.toml"]);
    assert!(with_a_crate.touched.is_empty(), "{with_a_crate:?}");
}

#[test]
fn a_dev_crates_nextest_file_checks_that_crate_alone() {
    for dir in ["dev/cargo-slot", "dev/ticketboard/crates/ticketboard"] {
        let found = checks(&[&format!("{dir}/.config/nextest.toml")]);
        assert_eq!(found.crates, [dir]);
        assert!(!found.app && !found.guard && !found.devboard, "{found:?}");
    }
    let board = checks(&["dev/board-window/.config/nextest.toml"]);
    assert!(board.devboard && !board.app && !board.guard, "{board:?}");
    assert_eq!(board.crates, ["dev/board-window"]);
}

#[test]
fn a_file_that_only_looks_like_a_nextest_file_starts_no_check() {
    for path in [
        "docs/a.md",
        ".config/other.toml",
        ".config/nextest.toml.bak",
        "docs/.config/nextest.toml",
        "dev/cargo-slot/README.md",
        "dev/cargo-slot/.config/nextest.toml.bak",
    ] {
        assert!(checks(&[path]).is_empty(), "{path}");
    }
    let in_a_crate = checks(&["crates/ui/.config/nextest.toml.bak"]);
    assert_eq!(in_a_crate, checks(&["crates/ui/README.md"]));
}

fn manifests(root: &Path, manifest: &str) -> Vec<Value> {
    let out = Command::new(Program::cargo_of_env())
        .args(["metadata", "--no-deps", "--format-version=1", "--offline"])
        .args(["--manifest-path", manifest])
        .current_dir(root)
        .output()
        .unwrap();
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    json["packages"].as_array().unwrap().clone()
}

#[test]
fn the_crates_that_make_the_devboard_tests_run_are_the_ones_it_depends_on() {
    let dev_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let app_root = canon(&Program::repo_of(&dev_root.join("dev")));
    let known: BTreeMap<String, Value> = manifests(&app_root, "Cargo.toml")
        .into_iter()
        .map(|p| {
            let dir = canon(
                Path::new(p["manifest_path"].as_str().unwrap())
                    .parent()
                    .unwrap(),
            );
            (dir.display().to_string(), p)
        })
        .collect();
    let mut next = manifests(dev_root, "dev/board-window/Cargo.toml");
    let mut found = BTreeSet::new();
    while let Some(package) = next.pop() {
        for dep in package["dependencies"].as_array().unwrap() {
            let Some(raw) = dep["path"].as_str().filter(|_| dep["kind"].is_null()) else {
                continue;
            };
            let dir = canon(Path::new(raw));
            let Ok(inside) = dir.strip_prefix(&app_root) else {
                continue;
            };
            let key = dir.display().to_string();
            if found.insert(inside.display().to_string()) {
                next.push(known[&key].clone());
            }
        }
    }
    let listed: BTreeSet<String> = BOARD_CRATES.iter().map(ToString::to_string).collect();
    assert_eq!(listed, found);
}

#[test]
fn the_app_crates_that_build_with_the_devboard_are_the_ones_that_depend_on_it() {
    let dev_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let app_root = canon(&Program::repo_of(&dev_root.join("dev")));
    let board = canon(&dev_root.join("dev/board-window"));
    let found: BTreeSet<String> = manifests(&app_root, "Cargo.toml")
        .into_iter()
        .filter(|package| {
            package["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|dep| {
                    dep["path"]
                        .as_str()
                        .is_some_and(|dir| canon(Path::new(dir)) == board)
                })
        })
        .map(|package| {
            let manifest = canon(Path::new(package["manifest_path"].as_str().unwrap()));
            let dir = manifest.parent().unwrap().strip_prefix(&app_root).unwrap();
            dir.display().to_string()
        })
        .collect();
    let listed: BTreeSet<String> = BUILT_WITH_BOARD.iter().map(ToString::to_string).collect();
    assert_eq!(listed, found);
}

#[test]
fn one_dev_package_is_tested_alone() {
    let found = Packages::of(&metadata(&["prw-window"])).unwrap();
    assert_eq!(
        found.dev_test().join(" "),
        format!("nextest run --no-fail-fast -p prw-window --features dev -E {DEV_FILTER}")
    );
}

#[test]
fn no_metadata_means_the_old_names() {
    assert_eq!(Packages::of("nonsense"), None);
    assert_eq!(
        Packages::default().dev_clippy().join(" "),
        "clippy -p prw-app -p prw-window --all-targets --features dev --message-format=json"
    );
}

#[test]
fn dev_test_filter_selects_only_dev_tests() {
    let args = Packages::default().dev_test();
    let pos = args
        .iter()
        .position(|arg| arg == "-E")
        .expect("dev_test must pass -E filter");
    assert_eq!(args[pos + 1], DEV_FILTER);
    assert!(DEV_FILTER.contains("package(=prw-app)"), "{DEV_FILTER}");
    assert!(DEV_FILTER.contains("binary(=pr-watch-app)"), "{DEV_FILTER}");
    assert!(DEV_FILTER.contains("package(=prw-window)"), "{DEV_FILTER}");
    assert!(
        DEV_FILTER.contains("devchat|devpanes|profile|uikit|windowhosts"),
        "{DEV_FILTER}"
    );
    assert!(
        DEV_FILTER.contains("not (package(=prw-app) | package(=prw-window))"),
        "{DEV_FILTER}"
    );
}

#[test]
fn touched_test_maps_changed_crates_and_skills_and_skips_wide_and_codeguard() {
    let package = |name: &str, dir: &str| json!({"name": name, "manifest_path": format!("/r/{dir}/Cargo.toml"), "features": {"dev": ["dep:prw-dev"]}});
    let metadata = json!({"workspace_root": "/r", "packages": [
        package("prw-pr", "crates/features/pr"),
        package("prw-ui", "crates/ui"),
        package("prw-guard", "crates/features/guard"),
        package("codeguard", "crates/codeguard"),
    ]});
    let found = Packages::of(&metadata.to_string()).unwrap();

    let direct_checks = checks(&[
        "crates/features/pr/src/lib.rs",
        "crates/ui/src/kit.rs",
        "crates/codeguard/tests/code.rs",
    ]);
    let direct = found
        .touched_test(&direct_checks.touched, false, &direct_checks.scopes)
        .expect("direct touched crates");
    assert_eq!(
        direct,
        [
            "nextest",
            "run",
            "--no-fail-fast",
            "--no-tests=pass",
            "-p",
            "prw-pr",
            "-p",
            "prw-ui",
            "-E",
            "package(=prw-pr) | package(=prw-ui)",
        ]
    );

    let skills_only = checks(&["skills-prw/pr-review/SKILL.md"]);
    assert!(
        skills_only.skills.is_changed() && !skills_only.is_empty(),
        "{skills_only:?}"
    );
    assert_eq!(
        found.touched_test(
            &skills_only.touched,
            skills_only.skills.is_changed(),
            &skills_only.scopes,
        ),
        Some(vec![
            "nextest".into(),
            "run".into(),
            "--no-fail-fast".into(),
            "--no-tests=pass".into(),
            "-p".into(),
            "prw-guard".into(),
            "-E".into(),
            "package(=prw-guard)".into(),
        ])
    );

    let both_guard_and_skills = checks(&[
        "crates/features/guard/src/lib.rs",
        "skills-prw/pr-review/SKILL.md",
    ]);
    assert_eq!(
        found.touched_test(
            &both_guard_and_skills.touched,
            both_guard_and_skills.skills.is_changed(),
            &both_guard_and_skills.scopes,
        ),
        Some(vec![
            "nextest".into(),
            "run".into(),
            "--no-fail-fast".into(),
            "--no-tests=pass".into(),
            "-p".into(),
            "prw-guard".into(),
            "-E".into(),
            "package(=prw-guard)".into(),
        ])
    );

    assert_eq!(found.touched_test(&[], false, &BTreeMap::new()), None);
    let lock = checks(&["Cargo.lock"]);
    assert_eq!(found.touched_test(&lock.touched, false, &lock.scopes), None);
    let guard = checks(&["crates/codeguard/tests/code.rs"]);
    assert_eq!(
        found.touched_test(&guard.touched, false, &guard.scopes),
        None
    );
    let every = Checks::of_changed(None);
    assert_eq!(
        found.touched_test(&every.touched, every.skills.is_changed(), &every.scopes),
        None
    );
}

#[test]
fn checks_extracts_src_stems_and_test_modules_and_marks_crate_wide_files() {
    let board_test = checks(&["dev/board-window/tests/push.rs"]);
    assert_eq!(
        board_test.large_quick_filter("dev/board-window").as_deref(),
        Some("test(/^push::/)")
    );

    let board_sub = checks(&["dev/board-window/tests/ship/cargo.rs"]);
    assert_eq!(
        board_sub.large_quick_filter("dev/board-window").as_deref(),
        Some("test(/^ship::/)")
    );

    let board_src = checks(&["dev/board-window/src/ship/cargo.rs"]);
    assert_eq!(
        board_src.large_quick_filter("dev/board-window").as_deref(),
        Some("kind(lib) | kind(bin) | test(/^cargo::/) | test(/^ship::/)")
    );

    let board_mod = checks(&["dev/board-window/src/tray/mod.rs"]);
    assert_eq!(
        board_mod.large_quick_filter("dev/board-window").as_deref(),
        Some("kind(lib) | kind(bin) | test(/^tray::/)")
    );

    let board_nested = checks(&["dev/board-window/src/cmds/devsetup/mod.rs"]);
    assert_eq!(
        board_nested
            .large_quick_filter("dev/board-window")
            .as_deref(),
        Some("kind(lib) | kind(bin) | test(/^cmds::/) | test(/^devsetup::/)")
    );

    let board_bin = checks(&["dev/board-window/src/bin/dev-guard.rs"]);
    assert_eq!(
        board_bin.large_quick_filter("dev/board-window").as_deref(),
        Some("kind(lib) | kind(bin)")
    );

    let board_both = checks(&[
        "dev/board-window/src/ship/cargo.rs",
        "dev/board-window/tests/push.rs",
    ]);
    assert_eq!(
        board_both.large_quick_filter("dev/board-window").as_deref(),
        Some("kind(lib) | kind(bin) | test(/^cargo::/) | test(/^push::/) | test(/^ship::/)")
    );

    let win = checks(&["crates/window/tests/controls/settings.rs"]);
    assert_eq!(
        win.large_quick_filter("crates/window").as_deref(),
        Some("test(/^controls::/)")
    );

    let tw = checks(&["crates/ticket-workflow/tests/testsuite/sessions.rs"]);
    assert_eq!(
        tw.large_quick_filter("crates/ticket-workflow").as_deref(),
        Some("test(/^sessions::/)")
    );

    let small = checks(&["crates/ui/src/kit.rs", "dev/cargo-slot/src/wrapper.rs"]);
    assert_eq!(small.large_quick_filter("crates/ui"), None);
    assert_eq!(small.large_quick_filter("dev/cargo-slot"), None);
    assert!(small.scopes.contains_key("crates/ui"));
    assert!(small.scopes.contains_key("dev/cargo-slot"));

    for (dir, wide, narrow) in [
        (
            "dev/board-window",
            "dev/board-window/Cargo.toml",
            "dev/board-window/tests/push.rs",
        ),
        (
            "dev/board-window",
            "dev/board-window/.config/nextest.toml",
            "dev/board-window/tests/push.rs",
        ),
        (
            "dev/board-window",
            "dev/board-window/src/lib.rs",
            "dev/board-window/tests/push.rs",
        ),
        (
            "dev/board-window",
            "dev/board-window/src/main.rs",
            "dev/board-window/tests/push.rs",
        ),
        (
            "dev/board-window",
            "dev/board-window/tests/all.rs",
            "dev/board-window/tests/push.rs",
        ),
        (
            "dev/board-window",
            "dev/board-window/tests/common/shipkit.rs",
            "dev/board-window/tests/push.rs",
        ),
        (
            "crates/window",
            "crates/window/tests/common/panelled.rs",
            "crates/window/tests/chat.rs",
        ),
        (
            "crates/ticket-workflow",
            "crates/ticket-workflow/tests/testsuite/main.rs",
            "crates/ticket-workflow/tests/testsuite/sessions.rs",
        ),
        (
            "crates/ticket-workflow",
            "crates/ticket-workflow/tests/testsuite/common/mod.rs",
            "crates/ticket-workflow/tests/testsuite/sessions.rs",
        ),
        (
            "crates/ticket-workflow",
            "crates/ticket-workflow/tests/testsuite/shapes/session_surface.txt",
            "crates/ticket-workflow/tests/testsuite/sessions.rs",
        ),
    ] {
        let mixed = checks(&[narrow, wide]);
        assert_eq!(
            mixed.large_quick_filter(dir),
            None,
            "{wide} must disable narrowing for {dir}"
        );
    }
}

#[test]
fn large_workspace_harnesses_narrow_in_quick_and_exclude_in_rest_while_small_crates_stay_full() {
    let package = |name: &str, dir: &str, deps: Value| {
        json!({
            "name": name,
            "manifest_path": format!("/r/{dir}/Cargo.toml"),
            "features": {},
            "dependencies": deps,
        })
    };
    let metadata = json!({
        "workspace_root": "/r",
        "packages": [
            package("prw-ui", "crates/ui", json!([])),
            package("prw-pr", "crates/features/pr", json!([])),
            package("prw-window", "crates/window", json!([
                {"name": "prw-ui", "kind": null, "source": null},
            ])),
            package("prw-app", "crates/app", json!([
                {"name": "prw-window", "kind": null, "source": null},
            ])),
            package("ticket-workflow", "crates/ticket-workflow", json!([])),
            package("codeguard", "crates/codeguard", json!([])),
        ]
    });
    let found = Packages::of(&metadata.to_string()).unwrap();

    let win_test = checks(&["crates/window/tests/chat.rs", "crates/window/tests/keys.rs"]);
    assert_eq!(
        found.touched_test(&win_test.touched, false, &win_test.scopes),
        Some(vec![
            "nextest".into(),
            "run".into(),
            "--no-fail-fast".into(),
            "--no-tests=pass".into(),
            "-p".into(),
            "prw-window".into(),
            "-E".into(),
            "package(=prw-window) & (test(/^chat::/) | test(/^keys::/))".into(),
        ])
    );
    assert_eq!(
        found
            .app_test(&win_test.touched, &win_test.scopes)
            .last()
            .unwrap(),
        "(rdeps(=prw-window)) & not package(=codeguard) & not (package(=prw-window) & (test(/^chat::/) | test(/^keys::/)))"
    );

    let win_src = checks(&["crates/window/src/chat.rs"]);
    assert_eq!(
        found
            .touched_test(&win_src.touched, false, &win_src.scopes)
            .unwrap()
            .last()
            .unwrap(),
        "package(=prw-window) & (kind(lib) | kind(bin) | test(/^chat::/))"
    );
    assert_eq!(
        found
            .app_test(&win_src.touched, &win_src.scopes)
            .last()
            .unwrap(),
        "(rdeps(=prw-window)) & not package(=codeguard) & not (package(=prw-window) & (kind(lib) | kind(bin) | test(/^chat::/)))"
    );

    let mixed = checks(&["crates/window/src/chat.rs", "crates/ui/src/kit.rs"]);
    assert_eq!(
        found
            .touched_test(&mixed.touched, false, &mixed.scopes)
            .unwrap()
            .last()
            .unwrap(),
        "(package(=prw-window) & (kind(lib) | kind(bin) | test(/^chat::/))) | package(=prw-ui)"
    );
    assert_eq!(
        found
            .app_test(&mixed.touched, &mixed.scopes)
            .last()
            .unwrap(),
        "(rdeps(=prw-window) | rdeps(=prw-ui)) & not package(=codeguard) & not (package(=prw-window) & (kind(lib) | kind(bin) | test(/^chat::/)))"
    );

    let both_large = checks(&[
        "crates/window/tests/chat.rs",
        "crates/ticket-workflow/tests/testsuite/sessions.rs",
    ]);
    assert_eq!(
        found
            .touched_test(&both_large.touched, false, &both_large.scopes)
            .unwrap()
            .last()
            .unwrap(),
        "(package(=prw-window) & test(/^chat::/)) | (package(=ticket-workflow) & test(/^sessions::/))"
    );
    assert_eq!(
        found
            .app_test(&both_large.touched, &both_large.scopes)
            .last()
            .unwrap(),
        "(rdeps(=prw-window) | rdeps(=ticket-workflow)) & not package(=codeguard) & not ((package(=prw-window) & test(/^chat::/)) | (package(=ticket-workflow) & test(/^sessions::/)))"
    );

    let win_wide = checks(&["crates/window/src/lib.rs"]);
    assert_eq!(
        found
            .touched_test(&win_wide.touched, false, &win_wide.scopes)
            .unwrap()
            .last()
            .unwrap(),
        "package(=prw-window)"
    );
    assert_eq!(
        found
            .app_test(&win_wide.touched, &win_wide.scopes)
            .last()
            .unwrap(),
        "(rdeps(=prw-window)) & not package(=codeguard)"
    );

    let workspace_wide = checks(&["crates/window/src/chat.rs", "Cargo.lock"]);
    assert_eq!(
        found.touched_test(&workspace_wide.touched, false, &workspace_wide.scopes),
        None
    );
    assert_eq!(
        found
            .app_test(&workspace_wide.touched, &workspace_wide.scopes)
            .last()
            .unwrap(),
        "not package(=codeguard)"
    );
}

#[test]
fn alone_of_maps_board_subcrates_to_board_manifest() {
    use prw_dev::ship::cargo::Cargo;

    assert!(Cargo::alone_of("prw-dev-ui::all::board::draws")
        .starts_with("cargo nextest run --manifest-path dev/board-window/Cargo.toml -E '"));
    assert!(Cargo::alone_of("prw-dev-reader::snapshot::reads")
        .starts_with("cargo nextest run --manifest-path dev/board-window/Cargo.toml -E '"));
}

#[test]
fn board_packages_select_cli_ui_or_workspace_by_touched_paths() {
    use prw_dev::ship::cargo::{Cargo, BOARD_PACKAGES};
    use std::os::unix::fs::PermissionsExt;

    let cli = checks(&["dev/board-window/src/ship/steps.rs"]);
    assert_eq!(cli.board_packages, ["prw-dev"]);
    assert_eq!(cli.board_scoped(), ["prw-dev"]);
    assert_eq!(
        cli.large_quick_filter("dev/board-window").as_deref(),
        Some("kind(lib) | kind(bin) | test(/^ship::/) | test(/^steps::/)")
    );

    let ui = checks(&["dev/board-window/crates/ui/src/board.rs"]);
    assert_eq!(ui.board_packages, ["prw-dev-ui"]);
    assert_eq!(ui.board_scoped(), ["prw-dev-ui"]);
    assert_eq!(
        ui.large_quick_filter("dev/board-window").as_deref(),
        Some("kind(lib) | kind(bin) | test(/^board::/)")
    );

    let ui_wide = checks(&["dev/board-window/crates/ui/src/lib.rs"]);
    assert_eq!(ui_wide.board_packages, ["prw-dev-ui"]);
    assert_eq!(ui_wide.large_quick_filter("dev/board-window"), None);

    let both = checks(&[
        "dev/board-window/src/ship/steps.rs",
        "dev/board-window/crates/ui/src/board.rs",
    ]);
    assert_eq!(both.board_packages, ["prw-dev", "prw-dev-ui"]);
    assert_eq!(both.board_scoped(), ["prw-dev", "prw-dev-ui"]);

    let empty: [&str; 0] = [];
    let reader = checks(&["dev/board-window/crates/reader/src/snapshot.rs"]);
    assert_eq!(reader.board_packages, BOARD_PACKAGES);
    assert_eq!(reader.board_scoped(), empty);

    let manifest = checks(&["dev/board-window/Cargo.toml"]);
    assert_eq!(manifest.board_packages, BOARD_PACKAGES);
    assert_eq!(manifest.board_scoped(), empty);

    let record_calls = |label: &str, c: &Checks| -> Vec<String> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("pkg-board-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cargo = dir.join("cargo");
        let calls = dir.join("calls.txt");
        let log = dir.join("cargo.log");
        std::fs::write(
            &cargo,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 0\n", calls.display()),
        )
        .unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bad = Cargo {
            root: &dir,
            log: &log,
            program: &cargo,
        }
        .run(c, &mut |run| run(), &mut |_| {});
        assert!(bad.is_empty(), "{label}: {bad:?}");
        let lines = std::fs::read_to_string(&calls)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        lines
    };

    let cli_calls = record_calls("cli", &cli);
    assert!(
        cli_calls
            .iter()
            .any(|l| l == "clippy --manifest-path dev/board-window/Cargo.toml -p prw-dev --all-targets --message-format=json"),
        "{cli_calls:?}"
    );
    assert!(
        cli_calls
            .iter()
            .any(|l| l.starts_with("nextest run --no-fail-fast --no-tests=pass --manifest-path dev/board-window/Cargo.toml -p prw-dev -E ")),
        "{cli_calls:?}"
    );

    let ui_calls = record_calls("ui", &ui_wide);
    assert!(
        ui_calls
            .iter()
            .any(|l| l == "clippy --manifest-path dev/board-window/Cargo.toml -p prw-dev-ui --all-targets --message-format=json"),
        "{ui_calls:?}"
    );
    assert!(
        ui_calls
            .iter()
            .any(|l| l == "nextest run --no-fail-fast --manifest-path dev/board-window/Cargo.toml -p prw-dev-ui"),
        "{ui_calls:?}"
    );

    let reader_calls = record_calls("reader", &reader);
    assert!(
        reader_calls
            .iter()
            .any(|l| l == "clippy --manifest-path dev/board-window/Cargo.toml --all-targets --message-format=json"),
        "{reader_calls:?}"
    );
}

#[test]
fn packages_read_ignores_ancestor_manifest_when_folder_has_none() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("packages-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(Packages::read(&dir), Packages::default());
    let _ = std::fs::remove_dir_all(&dir);
}
