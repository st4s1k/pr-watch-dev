use prw_dev::program::Program;
use prw_dev::selfwatch::SelfWatch;
use prw_dev::ship::ciworld::RealCi;
use prw_dev::ship::packages::Packages;
use serde_json::json;
use std::fs;
use std::time::Duration;

#[test]
fn selfwatch_detects_replaced_binary_after_settle() {
    let dir = std::env::temp_dir().join(format!("prw-selfwatch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("prw-dev");
    fs::write(&bin, b"v1").unwrap();
    let watch = SelfWatch::of(bin.clone())
        .unwrap()
        .with_settle(Duration::ZERO);
    assert_eq!(watch.check_now(), None);
    let next = dir.join("prw-dev.new");
    fs::write(&next, b"v2-longer").unwrap();
    fs::rename(&next, &bin).unwrap();
    assert_eq!(watch.check_now(), Some(bin));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ci_repo_slug_parses_https_and_ssh_origins() {
    assert_eq!(
        RealCi::repo_slug("https://github.com/st4s1k/pr-watch.git").as_deref(),
        Some("st4s1k/pr-watch")
    );
    assert_eq!(
        RealCi::repo_slug("git@github.com:st4s1k/pr-watch-dev.git").as_deref(),
        Some("st4s1k/pr-watch-dev")
    );
    assert_eq!(
        RealCi::repo_slug("https://github.com/st4s1k/pr-watch-dev/").as_deref(),
        Some("st4s1k/pr-watch-dev")
    );
    assert_eq!(RealCi::repo_slug("https://example.com/a/b"), None);
}

#[test]
fn packages_of_accepts_workspace_without_dev_feature() {
    let metadata = json!({
        "workspace_root": "/r",
        "packages": [
            {"name": "prw-ui", "manifest_path": "/r/crates/ui/Cargo.toml", "features": {}},
            {"name": "prw-app", "manifest_path": "/r/crates/app/Cargo.toml", "features": {"plus": []}},
        ]
    });
    let found = Packages::of(&metadata.to_string()).unwrap();
    assert_eq!(found.dev, Vec::<String>::new());
    assert_eq!(found.crates.len(), 2);
}

#[test]
fn dev_repo_of_resolves_parent_git_checkout_for_tools_lane() {
    let dir = std::env::temp_dir().join(format!("prw-devrepo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let dev_repo = dir.join("pr-watch-dev");
    let app_repo = dir.join("pr-watch");
    let tools = dev_repo.join("dev");
    fs::create_dir_all(dev_repo.join(".git")).unwrap();
    fs::create_dir_all(&tools).unwrap();
    fs::create_dir_all(app_repo.join("crates")).unwrap();
    fs::write(app_repo.join("Cargo.toml"), "[workspace]\n").unwrap();
    assert_eq!(Program::dev_repo_of(&tools), dev_repo);
    assert_eq!(Program::repo_for_lane(&tools, "tools"), dev_repo);
    assert_eq!(Program::repo_for_lane(&tools, "bugs"), app_repo);
    let _ = fs::remove_dir_all(&dir);
}
