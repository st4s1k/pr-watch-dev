use prw_dev::cmds::devsetup::app::{AppBundle, APP_NAME, BOARD_EXECUTABLE, BUNDLE_ID, EXECUTABLE};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("appbundle-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn bundle_launch_detection_requires_app_contents_macos_and_no_subcommand() {
    let bundled = Path::new("/Applications/PR Watch Devboard.app/Contents/MacOS/prw-dev");
    let plain = Path::new("/Users/dev/pr-watch-dev/dev/board-window/target/release/prw-dev");

    assert!(AppBundle::in_app_bundle(bundled));
    assert!(!AppBundle::in_app_bundle(plain));
    assert!(!AppBundle::in_app_bundle(Path::new(
        "/Applications/NotAnApp/Contents/MacOS/prw-dev"
    )));

    assert!(AppBundle::should_launch_board(bundled, &[]));
    assert!(AppBundle::should_launch_board(
        bundled,
        &["-psn_0_123456".to_string()]
    ));
    assert!(!AppBundle::should_launch_board(
        bundled,
        &["run".to_string(), "status".to_string()]
    ));
    assert!(!AppBundle::should_launch_board(
        bundled,
        &["--help".to_string()]
    ));

    assert!(!AppBundle::should_launch_board(plain, &[]));
    assert!(!AppBundle::should_launch_board(
        plain,
        &["-psn_0_123456".to_string()]
    ));
}

#[test]
fn info_plist_and_icns_have_expected_bundle_metadata() {
    let plist = AppBundle::info_plist("v1.2.3");
    assert!(plist.contains(&format!(
        "<key>CFBundleName</key><string>{APP_NAME}</string>"
    )));
    assert!(plist.contains(&format!(
        "<key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>"
    )));
    assert!(plist.contains(&format!(
        "<key>CFBundleExecutable</key><string>{EXECUTABLE}</string>"
    )));
    assert!(plist.contains("<key>CFBundleIconFile</key><string>AppIcon</string>"));
    assert!(plist.contains("<key>CFBundleShortVersionString</key><string>1.2.3</string>"));
    assert!(plist.contains("<key>CFBundleVersion</key><string>1.2.3</string>"));

    let icns = AppBundle::encode_icns().unwrap();
    assert!(icns.starts_with(b"icns"));
    let declared = u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize;
    assert_eq!(declared, icns.len());
    assert!(icns.len() > 1000);
}

#[test]
fn create_in_writes_complete_app_bundle_and_replaces_existing_bundle() {
    let dir = temp_dir("create");
    let bins = dir.join("bins");
    let out = dir.join("out");
    fs::create_dir_all(&bins).unwrap();
    fs::write(bins.join(EXECUTABLE), "#!/bin/sh\necho cli\n").unwrap();
    fs::write(bins.join(BOARD_EXECUTABLE), "#!/bin/sh\necho board\n").unwrap();

    let app = AppBundle::create_in(&bins, &out, "v0.4.0").unwrap();
    assert_eq!(app, out.join("PR Watch Devboard.app"));
    assert!(app.join("Contents/MacOS").join(EXECUTABLE).is_file());
    assert!(app.join("Contents/MacOS").join(BOARD_EXECUTABLE).is_file());
    assert!(app.join("Contents/Resources/AppIcon.icns").is_file());
    let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("<string>0.4.0</string>"));

    let updated = AppBundle::create_in(&bins, &out, "v0.5.0").unwrap();
    assert_eq!(updated, app);
    let plist_after = fs::read_to_string(updated.join("Contents/Info.plist")).unwrap();
    assert!(plist_after.contains("<string>0.5.0</string>"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn setup_app_installs_bundle_into_target_directory() {
    let dir = temp_dir("setup-app");
    let repo = dir.join("repo");
    let release_dir = repo.join("dev/board-window/target/release");
    let apps = dir.join("apps");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&release_dir).unwrap();
    fs::write(release_dir.join(EXECUTABLE), "#!/bin/sh\nexit 0\n").unwrap();
    fs::write(release_dir.join(BOARD_EXECUTABLE), "#!/bin/sh\nexit 0\n").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_prw-dev"))
        .args(["run", "setup", "app"])
        .env("PR_WATCH_TOOLS", repo.join("dev"))
        .env("HOME", dir.join("home"))
        .env("PRW_DEV_APP_DIR", &apps)
        .env("PRW_SKIP_CODESIGN", "1")
        .env_remove("PR_WATCH_DEV_HOME")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(apps
        .join("PR Watch Devboard.app/Contents/Info.plist")
        .is_file());
    assert!(apps
        .join("PR Watch Devboard.app/Contents/Resources/AppIcon.icns")
        .is_file());
    assert!(apps
        .join("PR Watch Devboard.app/Contents/MacOS")
        .join(EXECUTABLE)
        .is_file());
    assert!(apps
        .join("PR Watch Devboard.app/Contents/MacOS")
        .join(BOARD_EXECUTABLE)
        .is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_outside_bundle_keeps_usage_error_with_no_args_or_psn() {
    for args in [vec![], vec!["-psn_0_12345"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_prw-dev"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("usage:"), "{args:?}: {err}");
    }
}
