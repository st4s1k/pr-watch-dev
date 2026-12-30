use prw_dev::cmds::githubrelease::{expected_assets, macos_assets, ReleaseView};
use prw_dev::cmds::releasecut::runner::{
    BuildFetch, BuildOps, BundleFail, CreateRelease, CutConfig, CutEnv, CutRunner, EditRelease,
    GitRead, GitWrite, GithubOps, RepoTarget, ScanResult,
};
use prw_dev::cmds::releasecut::{ChangelogCut, CutArgOutcome, CutArgs, ReleaseCutError};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("releasecut-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fill_expected(dir: &Path, version: &str) {
    for name in expected_assets(version) {
        fs::write(dir.join(name), "content").unwrap();
    }
}

fn args_vec(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

const SAMPLE_CHANGELOG: &str = "\
# Changelog

## Unreleased

### One fix

- **Fixed** A thing.

## 2026-12

- [v1.0.0](changelog/v1.0.0.md) · 2026-12-01 · Old
";

struct FakeWorld {
    status: Result<String, ReleaseCutError>,
    upstream: Result<String, ReleaseCutError>,
    remote_url: Result<String, ReleaseCutError>,
    head_revs: VecDeque<String>,
    upstream_revs: VecDeque<String>,
    tag_revs: BTreeMap<String, String>,
    is_ancestor_answers: VecDeque<bool>,
    remote_tags: Vec<String>,
    merged_tags: Vec<String>,
    remote_has_tag: bool,
    diff_names: Vec<String>,
    merge_ff_err: Option<String>,
    push_results: VecDeque<Result<(), ReleaseCutError>>,
    auth_err: Option<String>,
    view_results: VecDeque<Result<Option<ReleaseView>, ReleaseCutError>>,
    create_results: VecDeque<Result<(), ReleaseCutError>>,
    upload_results: VecDeque<Result<(), ReleaseCutError>>,
    edit_results: VecDeque<Result<(), ReleaseCutError>>,
    reachable_answers: VecDeque<bool>,
    has_cargo: bool,
    tests_err: Option<String>,
    release_build_result: BuildFetch,
    bundle_results: VecDeque<Result<(), BundleFail>>,
    sign_key: Option<String>,
    sign_creates_sigs: bool,
    scan_result: ScanResult,
    today: String,
    signal: i32,
    files: BTreeMap<PathBuf, String>,
    upload_files_result: Option<Result<Vec<PathBuf>, ReleaseCutError>>,
    sha256_files: Vec<PathBuf>,
    config: CutConfig,
    dist_path: PathBuf,

    out: Vec<String>,
    err: Vec<String>,
    sleeps: Vec<u64>,
    upstream_env_set: Option<String>,
    calls: Vec<String>,
    reports: Vec<(String, String, String, Option<PathBuf>)>,
    created: Vec<CreateRelease>,
    uploaded: Vec<(String, Vec<PathBuf>)>,
    edited: Vec<(String, EditRelease)>,
    bundle_calls: Vec<(Vec<String>, String, Option<String>)>,
    removed_dists: Vec<PathBuf>,
    removed_files: Vec<PathBuf>,
    reset_to: Vec<String>,
    deleted_tags: Vec<String>,
    aborted_merges: usize,
    commits: Vec<(Vec<String>, String)>,
}

impl FakeWorld {
    fn new() -> Self {
        let mut files = BTreeMap::new();
        files.insert(PathBuf::from("CHANGELOG.md"), SAMPLE_CHANGELOG.to_string());
        Self {
            status: Ok(String::new()),
            upstream: Ok("origin/main".to_string()),
            remote_url: Ok("https://github.com/st4s1k/pr-watch.git".to_string()),
            head_revs: VecDeque::from(["aaa111".to_string()]),
            upstream_revs: VecDeque::from(["aaa111".to_string()]),
            tag_revs: BTreeMap::new(),
            is_ancestor_answers: VecDeque::new(),
            remote_tags: vec!["v1.0.0".to_string()],
            merged_tags: vec!["v1.0.0".to_string()],
            remote_has_tag: false,
            diff_names: Vec::new(),
            merge_ff_err: None,
            push_results: VecDeque::from([Ok(())]),
            auth_err: None,
            view_results: VecDeque::new(),
            create_results: VecDeque::from([Ok(())]),
            upload_results: VecDeque::from([Ok(())]),
            edit_results: VecDeque::from([Ok(())]),
            reachable_answers: VecDeque::from([true]),
            has_cargo: true,
            tests_err: None,
            release_build_result: BuildFetch::Unsent("switch off".to_string()),
            bundle_results: VecDeque::new(),
            sign_key: None,
            sign_creates_sigs: true,
            scan_result: ScanResult::Absent,
            today: "2026-12-30".to_string(),
            signal: 0,
            files,
            upload_files_result: None,
            sha256_files: Vec::new(),
            config: CutConfig {
                local_remotes_only: false,
                github_host_override: None,
                release_tests: "true".to_string(),
                release_wait_secs: 60,
                prw_dev_display: "prw-dev".to_string(),
            },
            dist_path: PathBuf::from("/fake/dist"),
            out: Vec::new(),
            err: Vec::new(),
            sleeps: Vec::new(),
            upstream_env_set: None,
            calls: Vec::new(),
            reports: Vec::new(),
            created: Vec::new(),
            uploaded: Vec::new(),
            edited: Vec::new(),
            bundle_calls: Vec::new(),
            removed_dists: Vec::new(),
            removed_files: Vec::new(),
            reset_to: Vec::new(),
            deleted_tags: Vec::new(),
            aborted_merges: 0,
            commits: Vec::new(),
        }
    }

    fn default_assets(dist: &Path, version: &str, others: bool) -> Vec<PathBuf> {
        let names = if others {
            expected_assets(version)
        } else {
            macos_assets(version)
        };
        names.into_iter().map(|name| dist.join(name)).collect()
    }
}

impl GitRead for FakeWorld {
    fn status_porcelain(&mut self) -> Result<String, ReleaseCutError> {
        self.status.clone()
    }

    fn upstream(&mut self) -> Result<String, ReleaseCutError> {
        self.upstream.clone()
    }

    fn remote_url(&mut self, _remote: &str) -> Result<String, ReleaseCutError> {
        self.remote_url.clone()
    }

    fn rev_parse(&mut self, rev: &str) -> Result<String, ReleaseCutError> {
        if rev == "HEAD" {
            if self.head_revs.len() > 1 {
                Ok(self.head_revs.pop_front().unwrap())
            } else {
                Ok(self
                    .head_revs
                    .front()
                    .cloned()
                    .unwrap_or_else(|| "aaa111".to_string()))
            }
        } else if let Some(val) = self.tag_revs.get(rev) {
            Ok(val.clone())
        } else if self.upstream_revs.len() > 1 {
            Ok(self.upstream_revs.pop_front().unwrap())
        } else {
            Ok(self
                .upstream_revs
                .front()
                .cloned()
                .unwrap_or_else(|| "aaa111".to_string()))
        }
    }

    fn is_ancestor(&mut self, _ancestor: &str, _descendant: &str) -> Result<bool, ReleaseCutError> {
        Ok(self.is_ancestor_answers.pop_front().unwrap_or(true))
    }

    fn remote_tags(&mut self, _remote: &str) -> Vec<String> {
        self.remote_tags.clone()
    }

    fn merged_tags(&mut self, _upstream: &str) -> Vec<String> {
        self.merged_tags.clone()
    }

    fn remote_has_tag(&mut self, _remote: &str, _tag: &str) -> bool {
        self.remote_has_tag
    }

    fn diff_names(&mut self, _from: &str, _to: &str) -> Result<Vec<String>, ReleaseCutError> {
        Ok(self.diff_names.clone())
    }
}

impl GitWrite for FakeWorld {
    fn fetch_upstream_and_tags(
        &mut self,
        remote: &str,
        branch: &str,
        _upstream: &str,
    ) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("fetch:{remote}/{branch}"));
        Ok(())
    }

    fn fetch_branch(
        &mut self,
        remote: &str,
        branch: &str,
        _upstream: &str,
    ) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("fetch-branch:{remote}/{branch}"));
        Ok(())
    }

    fn merge_ff_only(&mut self, upstream: &str) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("merge-ff:{upstream}"));
        match &self.merge_ff_err {
            None => Ok(()),
            Some(why) => Err(ReleaseCutError::Failed(why.clone())),
        }
    }

    fn add_and_commit(&mut self, paths: &[&str], message: &str) -> Result<(), ReleaseCutError> {
        self.commits.push((
            paths.iter().map(|p| (*p).to_string()).collect(),
            message.to_string(),
        ));
        self.calls.push(format!("commit:{message}"));
        Ok(())
    }

    fn delete_local_tag(&mut self, tag: &str) {
        self.deleted_tags.push(tag.to_string());
        self.calls.push(format!("tag-d:{tag}"));
    }

    fn create_annotated_tag(&mut self, tag: &str, _message: &str) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("tag-a:{tag}"));
        Ok(())
    }

    fn push_atomic(
        &mut self,
        remote: &str,
        branch: &str,
        tag: &str,
    ) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("push:{remote}/{branch}/{tag}"));
        self.push_results.pop_front().unwrap_or(Ok(()))
    }

    fn reset_hard(&mut self, rev: &str) -> Result<(), ReleaseCutError> {
        self.reset_to.push(rev.to_string());
        self.calls.push(format!("reset:{rev}"));
        Ok(())
    }

    fn merge_no_edit(&mut self, rev: &str, _message: &str) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("merge:{rev}"));
        Ok(())
    }

    fn abort_merge(&mut self) {
        self.aborted_merges += 1;
        self.calls.push("merge-abort".to_string());
    }
}

impl GithubOps for FakeWorld {
    fn auth(&mut self, host: &str) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("auth:{host}"));
        match &self.auth_err {
            None => Ok(()),
            Some(why) => Err(ReleaseCutError::Failed(why.clone())),
        }
    }

    fn view(
        &mut self,
        _target: &RepoTarget,
        tag: &str,
    ) -> Result<Option<ReleaseView>, ReleaseCutError> {
        self.calls.push(format!("view:{tag}"));
        self.view_results.pop_front().unwrap_or(Ok(None))
    }

    fn create(&mut self, _target: &RepoTarget, req: &CreateRelease) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("create:{}", req.tag));
        self.created.push(req.clone());
        self.create_results.pop_front().unwrap_or(Ok(()))
    }

    fn upload(
        &mut self,
        _target: &RepoTarget,
        tag: &str,
        files: &[PathBuf],
    ) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("upload:{tag}"));
        self.uploaded.push((tag.to_string(), files.to_vec()));
        self.upload_results.pop_front().unwrap_or(Ok(()))
    }

    fn edit(
        &mut self,
        _target: &RepoTarget,
        tag: &str,
        patch: &EditRelease,
    ) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("edit:{tag}"));
        self.edited.push((tag.to_string(), patch.clone()));
        self.edit_results.pop_front().unwrap_or(Ok(()))
    }

    fn reachable(&mut self, remote: &str) -> bool {
        self.calls.push(format!("reachable:{remote}"));
        self.reachable_answers.pop_front().unwrap_or(true)
    }
}

impl BuildOps for FakeWorld {
    fn has_cargo(&mut self) -> bool {
        self.has_cargo
    }

    fn run_tests(&mut self, cmd: &str) -> Result<(), ReleaseCutError> {
        self.calls.push(format!("tests:{cmd}"));
        match &self.tests_err {
            None => Ok(()),
            Some(why) => Err(ReleaseCutError::Failed(why.clone())),
        }
    }

    fn release_build(&mut self, version: &str, _dist: &Path, others: bool) -> BuildFetch {
        self.calls
            .push(format!("release-build:{version}:others={others}"));
        self.release_build_result.clone()
    }

    fn run_bundle(
        &mut self,
        _dist: &Path,
        args: &[&str],
        log_name: &str,
        sign_key: Option<&str>,
    ) -> Result<(), BundleFail> {
        self.calls.push(format!("bundle:{log_name}"));
        self.bundle_calls.push((
            args.iter().map(|a| (*a).to_string()).collect(),
            log_name.to_string(),
            sign_key.map(String::from),
        ));
        let res = self.bundle_results.pop_front().unwrap_or(Ok(()));
        if res.is_ok() && log_name == "sign.log" && self.sign_creates_sigs {
            for arg in args.iter().skip(1) {
                self.files
                    .insert(PathBuf::from(format!("{arg}.sig")), "sig".to_string());
            }
        }
        res
    }

    fn sign_key(&mut self) -> Option<String> {
        self.sign_key.clone()
    }

    fn scan(&mut self, _dist: &Path, version: &str) -> ScanResult {
        self.calls.push(format!("scan:{version}"));
        self.scan_result.clone()
    }

    fn report(&mut self, version: &str, what: &str, detail: &str, log: Option<&Path>) {
        self.reports.push((
            version.to_string(),
            what.to_string(),
            detail.to_string(),
            log.map(Path::to_path_buf),
        ));
    }
}

impl CutEnv for FakeWorld {
    fn today(&self) -> String {
        self.today.clone()
    }

    fn signal_seen(&self) -> i32 {
        self.signal
    }

    fn sleep(&mut self, secs: u64) {
        self.sleeps.push(secs);
    }

    fn out(&mut self, line: &str) {
        self.out.push(line.to_string());
    }

    fn err(&mut self, line: &str) {
        self.err.push(line.to_string());
    }

    fn read_file(&self, path: &Path) -> Result<String, ReleaseCutError> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| ReleaseCutError::Failed(format!("missing {}", path.display())))
    }

    fn write_file(&mut self, path: &Path, text: &str) -> Result<(), ReleaseCutError> {
        self.files.insert(path.to_path_buf(), text.to_string());
        Ok(())
    }

    fn remove_file(&mut self, path: &Path) {
        self.removed_files.push(path.to_path_buf());
        self.files.remove(path);
    }

    fn file_exists(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    fn non_empty_file(&self, path: &Path) -> bool {
        self.files.get(path).is_some_and(|text| !text.is_empty())
    }

    fn make_dist(&mut self) -> Result<PathBuf, ReleaseCutError> {
        Ok(self.dist_path.clone())
    }

    fn remove_dist(&mut self, dir: &Path) {
        self.removed_dists.push(dir.to_path_buf());
    }

    fn upload_files(
        &self,
        dist: &Path,
        version: &str,
        others: bool,
    ) -> Result<Vec<PathBuf>, ReleaseCutError> {
        match &self.upload_files_result {
            Some(res) => res.clone(),
            None => Ok(Self::default_assets(dist, version, others)),
        }
    }

    fn sha256_files(&self, _dist: &Path, _version: &str) -> Vec<PathBuf> {
        self.sha256_files.clone()
    }

    fn config(&self) -> &CutConfig {
        &self.config
    }

    fn set_upstream_env(&mut self, upstream: &str) {
        self.upstream_env_set = Some(upstream.to_string());
    }
}

#[test]
fn cuts_small_changelog_by_hand() {
    let before = "\
# Changelog

## Unreleased

### Added feature \\ one

- **Added** First thing.

### Fixed bug two

- **Fixed** Second thing.

## 2026-12

- [v1.1.0](changelog/v1.1.0.md) · 2026-12-01 · Earlier
";
    let cut = ChangelogCut::cut(before, "v1.2.0", "2026-12-22").unwrap();
    assert_eq!(
        cut.changelog,
        "\
# Changelog

## 2026-12

- [v1.2.0](changelog/v1.2.0.md) · 2026-12-22 · Added feature \\ one; Fixed bug two
- [v1.1.0](changelog/v1.1.0.md) · 2026-12-01 · Earlier
"
    );
    assert_eq!(
        cut.release_file,
        "\
## v1.2.0 · 2026-12-22

### Added feature \\ one

- **Added** First thing.

### Fixed bug two

- **Fixed** Second thing.
"
    );
    assert_eq!(
        cut.notes,
        "\
### Added feature \\ one

- **Added** First thing.

### Fixed bug two

- **Fixed** Second thing.
"
    );
}

#[test]
fn rejects_double_space_unreleased_heading() {
    let before = "# Changelog\n\n##  Unreleased\n\n### Thing\n\n- **Added** X.\n";
    let err = ChangelogCut::cut(before, "v1.2.0", "2026-12-22").unwrap_err();
    assert_eq!(err, ReleaseCutError::MissingUnreleased);
    assert_eq!(
        err.to_string(),
        "CHANGELOG.md does not start with a \"## Unreleased\" section: add the changes there"
    );
}

#[test]
fn check_version_refuses_bad_existing_and_older_tags() {
    let bad = ChangelogCut::check_version("1.2.0", &["v1.0.0"], &["v1.0.0"]).unwrap_err();
    assert_eq!(bad, ReleaseCutError::BadVersion("1.2.0".to_string()));
    assert_eq!(bad.to_string(), "1.2.0: a release is named like v1.2.0");

    let empty = ChangelogCut::check_version("", &["v1.0.0"], &["v1.0.0"]).unwrap_err();
    assert_eq!(empty, ReleaseCutError::BadVersion("no version".to_string()));
    assert_eq!(
        empty.to_string(),
        "no version: a release is named like v1.2.0"
    );

    let exists_remote =
        ChangelogCut::check_version("v1.2.0", &["v1.2.0"], &["v1.1.0"]).unwrap_err();
    assert_eq!(
        exists_remote,
        ReleaseCutError::TagExists("v1.2.0".to_string())
    );
    assert_eq!(exists_remote.to_string(), "v1.2.0 exists already");

    let exists_merged =
        ChangelogCut::check_version("v1.2.0", &["v1.1.0"], &["v1.2.0"]).unwrap_err();
    assert_eq!(
        exists_merged,
        ReleaseCutError::TagExists("v1.2.0".to_string())
    );

    let older = ChangelogCut::check_version("v1.9.0", &["v1.10.0"], &["v1.8.0"]).unwrap_err();
    assert_eq!(
        older,
        ReleaseCutError::NotNewer {
            version: "v1.9.0".to_string(),
            newest: "v1.10.0".to_string(),
        }
    );
    assert_eq!(
        older.to_string(),
        "v1.9.0 is not newer than v1.10.0, the newest release"
    );
}

#[test]
fn check_version_passes_with_no_release_tags_yet() {
    let empty: [&str; 0] = [];
    assert_eq!(
        ChangelogCut::check_version("v0.1.0", &empty, &empty),
        Ok(())
    );
    assert_eq!(
        ChangelogCut::check_version("v0.1.0", &["draft-1"], &["not-a-tag"]),
        Ok(())
    );
    assert_eq!(
        ChangelogCut::check_version("v1.10.0", &["v1.9.0"], &["v1.8.0"]),
        Ok(())
    );
}

#[test]
fn notes_from_release_drops_heading_and_leading_blank_lines() {
    let text = "## v1.2.0 · 2026-12-22\n\n\n### Title\n\n- **Added** Something.\n";
    assert_eq!(
        ChangelogCut::notes_from_release(text),
        "### Title\n\n- **Added** Something.\n"
    );
}

#[test]
fn upload_files_with_all_thirty_and_twenty_eight() {
    let version = "v1.2.0";
    let dir30 = temp_dir("all-30");
    fill_expected(&dir30, version);
    fs::write(dir30.join("pr-watch-v1.2.0.dSYM.zip"), "sym1").unwrap();
    fs::write(dir30.join("ticket-workflow-v1.2.0.dSYM.zip"), "sym2").unwrap();

    let got30 = ChangelogCut::upload_files(&dir30, version).unwrap();
    let names30: Vec<String> = got30
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    let mut want30 = expected_assets(version);
    want30.push("pr-watch-v1.2.0.dSYM.zip".to_string());
    want30.push("ticket-workflow-v1.2.0.dSYM.zip".to_string());
    assert_eq!(names30, want30);
    assert_eq!(names30.len(), 30);

    let dir28 = temp_dir("only-28");
    fill_expected(&dir28, version);
    fs::write(dir28.join("pr-watch-v1.2.0.dSYM.zip"), "").unwrap();
    let got28 = ChangelogCut::upload_files(&dir28, version).unwrap();
    let names28: Vec<String> = got28
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names28, expected_assets(version));
    assert_eq!(names28.len(), 28);
}

#[test]
fn upload_files_refuses_missing_or_empty_required_file() {
    let version = "v1.2.0";
    for missing_name in [
        "PR-Watch-Plus-v1.2.0.zip",
        "PR-Watch-Plus-v1.2.0-linux-x86_64.tar.gz",
        "pr-watch-v1.2.0-windows-x86_64.exe",
    ] {
        let dir_missing = temp_dir(&format!("missing-{missing_name}"));
        fill_expected(&dir_missing, version);
        fs::remove_file(dir_missing.join(missing_name)).unwrap();

        let err = ChangelogCut::upload_files(&dir_missing, version).unwrap_err();
        assert_eq!(err, ReleaseCutError::MissingFile(missing_name.to_string()));
        assert_eq!(
            err.to_string(),
            format!("the build made no {missing_name}, which the updater looks for")
        );
    }

    let dir_empty = temp_dir("empty");
    fill_expected(&dir_empty, version);
    fs::write(
        dir_empty.join("ticket-workflow-v1.2.0-windows-x86_64.exe.sha256"),
        "",
    )
    .unwrap();

    let err = ChangelogCut::upload_files(&dir_empty, version).unwrap_err();
    assert_eq!(
        err,
        ReleaseCutError::MissingFile(
            "ticket-workflow-v1.2.0-windows-x86_64.exe.sha256".to_string()
        )
    );
}

#[test]
fn arg_parsing_rejects_bad_combinations_and_exits_2() {
    assert_eq!(CutArgs::parse(&args_vec(&["-h"])), Ok(CutArgOutcome::Help));
    assert_eq!(
        CutArgs::parse(&args_vec(&["--help"])),
        Ok(CutArgOutcome::Help)
    );
    for bad in [
        vec![],
        vec!["--unknown", "v1.0.1"],
        vec!["v1.0.1", "--prerelease", "--promote"],
        vec!["v1.0.1", "--promote", "--resume"],
        vec!["v1.0.1", "v1.0.2"],
    ] {
        let mut w = FakeWorld::new();
        let code = CutRunner::new(&mut w).run(&args_vec(&bad));
        assert_eq!(code, 2, "{bad:?}");
        assert!(!w.err.is_empty(), "{bad:?}");
    }
    let mut w = FakeWorld::new();
    assert_eq!(CutRunner::new(&mut w).run(&args_vec(&["--help"])), 0);
    assert!(w.out.join("\n").contains("usage:"));
}

#[test]
fn promote_dry_run_live_and_error_with_report() {
    let mut dry = FakeWorld::new();
    assert_eq!(
        CutRunner::new(&mut dry).run(&args_vec(&["--promote", "v1.0.1", "--dry-run"])),
        0
    );
    assert_eq!(dry.edited, []);
    assert!(dry
        .out
        .iter()
        .any(|l| l.contains("dry run: would make v1.0.1 a full release")));

    let mut live = FakeWorld::new();
    assert_eq!(
        CutRunner::new(&mut live).run(&args_vec(&["--promote", "v1.0.1"])),
        0
    );
    assert_eq!(
        live.edited,
        vec![(
            "v1.0.1".to_string(),
            EditRelease {
                draft: None,
                prerelease: Some(false),
                latest: true,
            }
        )]
    );

    let mut fail = FakeWorld::new();
    fail.edit_results = VecDeque::from([Err(ReleaseCutError::Failed("HTTP 500".to_string()))]);
    fail.reachable_answers = VecDeque::from([false]);
    assert_eq!(
        CutRunner::new(&mut fail).run(&args_vec(&["--promote", "v1.0.1"])),
        1
    );
    assert_eq!(fail.edited.len(), 1, "promote is never retried");
    assert_eq!(fail.reports.len(), 1);
    assert_eq!(fail.reports[0].1, "it is still a pre-release");

    let mut bad = FakeWorld::new();
    assert_eq!(
        CutRunner::new(&mut bad).run(&args_vec(&["--promote", "1.0.1"])),
        1
    );
}

#[test]
fn preflight_blocks_dirty_tree_missing_upstream_remote_in_sandbox_auth_and_missing_cargo() {
    let mut dirty = FakeWorld::new();
    dirty.status = Ok(" M README.md".to_string());
    assert_eq!(CutRunner::new(&mut dirty).run(&args_vec(&["v1.0.1"])), 1);
    assert!(dirty.err.join("\n").contains("working tree has changes"));

    let mut no_up = FakeWorld::new();
    no_up.upstream = Err(ReleaseCutError::Failed(
        "this branch has no upstream branch".to_string(),
    ));
    assert_eq!(CutRunner::new(&mut no_up).run(&args_vec(&["v1.0.1"])), 1);

    let mut sandbox = FakeWorld::new();
    sandbox.config.local_remotes_only = true;
    sandbox.remote_url = Ok("https://github.com/st4s1k/pr-watch.git".to_string());
    assert_eq!(CutRunner::new(&mut sandbox).run(&args_vec(&["v1.0.1"])), 1);
    assert!(sandbox.err.join("\n").contains("not a local folder"));

    let mut no_auth = FakeWorld::new();
    no_auth.auth_err = Some("no token".to_string());
    assert_eq!(CutRunner::new(&mut no_auth).run(&args_vec(&["v1.0.1"])), 1);
    assert!(no_auth.err.join("\n").contains("no working GitHub token"));

    let mut no_cargo = FakeWorld::new();
    no_cargo.has_cargo = false;
    assert_eq!(CutRunner::new(&mut no_cargo).run(&args_vec(&["v1.0.1"])), 1);
    assert!(no_cargo.err.join("\n").contains("no cargo"));

    let mut no_cargo_nodmg = FakeWorld::new();
    no_cargo_nodmg.has_cargo = false;
    assert_eq!(
        CutRunner::new(&mut no_cargo_nodmg).run(&args_vec(&["v1.0.1", "--no-dmg"])),
        0
    );
    assert_eq!(
        no_cargo_nodmg.upstream_env_set.as_deref(),
        Some("github.com/st4s1k/pr-watch")
    );
}

#[test]
fn level_check_and_notes_only_fast_forward_vs_shipped_move() {
    let mut behind = FakeWorld::new();
    behind.head_revs = VecDeque::from(["aaa111".to_string()]);
    behind.upstream_revs = VecDeque::from(["bbb222".to_string()]);
    assert_eq!(CutRunner::new(&mut behind).run(&args_vec(&["v1.0.1"])), 1);
    assert!(behind.err.join("\n").contains("not level with origin/main"));

    let mut at_head = FakeWorld::new();
    at_head.head_revs = VecDeque::from(["aaa111".to_string(), "aaa111".to_string()]);
    at_head.upstream_revs = VecDeque::from(["bbb222".to_string()]);
    at_head.is_ancestor_answers = VecDeque::from([true]);
    assert_eq!(
        CutRunner::new(&mut at_head).run(&args_vec(&["v1.0.1", "--at-head", "--no-dmg"])),
        0
    );

    let mut notes_ff = FakeWorld::new();
    notes_ff.head_revs = VecDeque::from([
        "aaa111".to_string(),
        "aaa111".to_string(),
        "bbb222".to_string(),
    ]);
    notes_ff.upstream_revs = VecDeque::from(["aaa111".to_string(), "bbb222".to_string()]);
    notes_ff.diff_names = vec!["WORK.md".to_string(), "dev/note.md".to_string()];
    notes_ff.is_ancestor_answers = VecDeque::from([true]);
    assert_eq!(
        CutRunner::new(&mut notes_ff).run(&args_vec(&["v1.0.1", "--no-dmg"])),
        0
    );
    assert!(notes_ff.calls.contains(&"merge-ff:origin/main".to_string()));
    assert!(notes_ff
        .out
        .iter()
        .any(|l| l.contains("origin/main moved by notes only (2 files)")));

    let mut code_moved = FakeWorld::new();
    code_moved.head_revs = VecDeque::from(["aaa111".to_string(), "aaa111".to_string()]);
    code_moved.upstream_revs = VecDeque::from(["aaa111".to_string(), "bbb222".to_string()]);
    code_moved.diff_names = vec!["crates/app/src/lib.rs".to_string()];
    code_moved.is_ancestor_answers = VecDeque::from([true]);
    assert_eq!(
        CutRunner::new(&mut code_moved).run(&args_vec(&["v1.0.1", "--no-dmg"])),
        1
    );
    assert!(code_moved
        .err
        .join("\n")
        .contains("origin/main moved while the tests ran"));
}

#[test]
fn dry_run_builds_locally_never_calls_release_build_and_changes_nothing() {
    let mut w = FakeWorld::new();
    assert_eq!(
        CutRunner::new(&mut w).run(&args_vec(&["v1.0.1", "--dry-run", "--prerelease"])),
        0
    );
    assert!(!w.calls.iter().any(|c| c.starts_with("release-build:")));
    assert_eq!(w.bundle_calls.len(), 2);
    assert_eq!(w.commits, []);
    assert_eq!(w.created, []);
    assert_eq!(w.uploaded, []);
    assert_eq!(w.edited, []);
    assert_eq!(w.removed_dists, vec![PathBuf::from("/fake/dist")]);
    let stdout = w.out.join("\n");
    assert!(stdout.contains("dry run, every check passed. A release would now:"));
    assert!(stdout.contains("as a pre-release (beta) as a draft with these notes:"));
    assert!(stdout.contains("    ### One fix"));
    assert!(stdout.contains("attach the DMGs (PR-Watch-v1.0.1.dmg, PR-Watch-Plus-v1.0.1.dmg)"));
}

#[test]
fn release_build_fetch_failed_and_stopped_outcomes() {
    let mut fetched = FakeWorld::new();
    fetched.release_build_result = BuildFetch::Fetched("28 files from GitHub".to_string());
    assert_eq!(CutRunner::new(&mut fetched).run(&args_vec(&["v1.0.1"])), 0);
    assert_eq!(fetched.bundle_calls, []);
    assert!(fetched
        .calls
        .contains(&"release-build:v1.0.1:others=true".to_string()));
    assert_eq!(fetched.uploaded[0].1.len(), 28);
    assert!(fetched
        .err
        .iter()
        .any(|l| l.contains("28 files from GitHub")));

    let mut failed = FakeWorld::new();
    failed.release_build_result = BuildFetch::Failed("run red".to_string());
    assert_eq!(CutRunner::new(&mut failed).run(&args_vec(&["v1.0.1"])), 0);
    assert_eq!(failed.bundle_calls.len(), 2);
    assert_eq!(failed.reports.len(), 1);
    assert_eq!(
        failed.reports[0].1,
        "GitHub did not build the files, so this Mac does"
    );

    let mut stopped = FakeWorld::new();
    stopped.release_build_result = BuildFetch::Stopped(15);
    assert_eq!(
        CutRunner::new(&mut stopped).run(&args_vec(&["v1.0.1"])),
        143
    );
    assert_eq!(stopped.bundle_calls, []);
    assert_eq!(stopped.reset_to, vec!["aaa111".to_string()]);
    assert!(stopped
        .removed_files
        .contains(&PathBuf::from("changelog/v1.0.1.md")));
}

#[test]
fn bundle_fail_missing_asset_and_scan_stop_take_back_commit() {
    let mut build_fail = FakeWorld::new();
    build_fail.bundle_results = VecDeque::from([Err(BundleFail::Failed {
        log: PathBuf::from("/fake/dist/build.log"),
        tail: "error: compile failed".to_string(),
    })]);
    assert_eq!(
        CutRunner::new(&mut build_fail).run(&args_vec(&["v1.0.1"])),
        1
    );
    assert_eq!(build_fail.reset_to, vec!["aaa111".to_string()]);
    assert_eq!(build_fail.reports.len(), 1);
    assert_eq!(build_fail.reports[0].1, "the desktop app did not build");

    let mut missing = FakeWorld::new();
    missing.upload_files_result = Some(Err(ReleaseCutError::MissingFile(
        "PR-Watch-v1.0.1.dmg".to_string(),
    )));
    assert_eq!(CutRunner::new(&mut missing).run(&args_vec(&["v1.0.1"])), 1);
    assert_eq!(missing.reset_to, vec!["aaa111".to_string()]);
    assert!(missing
        .err
        .iter()
        .any(|l| l.contains("the build made no PR-Watch-v1.0.1.dmg")));

    let mut scan = FakeWorld::new();
    scan.scan_result = ScanResult::Stopped("STOP: leaked secret".to_string());
    assert_eq!(CutRunner::new(&mut scan).run(&args_vec(&["v1.0.1"])), 3);
    assert_eq!(scan.reset_to, vec!["aaa111".to_string()]);
    assert!(scan.err.last().unwrap().ends_with("STOP: leaked secret"));
}

#[test]
fn checksum_signing_attaches_sigs_and_rolls_back_on_error() {
    let mut ok = FakeWorld::new();
    ok.sign_key = Some("secret-ed25519".to_string());
    ok.sha256_files = vec![
        PathBuf::from("/fake/dist/PR-Watch-v1.0.1.dmg.sha256"),
        PathBuf::from("/fake/dist/PR-Watch-Plus-v1.0.1.dmg.sha256"),
    ];
    assert_eq!(CutRunner::new(&mut ok).run(&args_vec(&["v1.0.1"])), 0);
    assert_eq!(ok.bundle_calls.len(), 3);
    assert_eq!(ok.bundle_calls[2].1, "sign.log");
    assert_eq!(ok.bundle_calls[2].2.as_deref(), Some("secret-ed25519"));
    assert_eq!(ok.uploaded[0].1.len(), 14);
    assert!(ok.out.iter().any(|l| l.contains("signed 2 checksum files")));

    let mut fail = FakeWorld::new();
    fail.sign_key = Some("bad-key".to_string());
    fail.sha256_files = vec![PathBuf::from("/fake/dist/PR-Watch-v1.0.1.dmg.sha256")];
    fail.bundle_results = VecDeque::from([
        Ok(()),
        Ok(()),
        Err(BundleFail::Failed {
            log: PathBuf::from("/fake/dist/sign.log"),
            tail: "invalid key".to_string(),
        }),
    ]);
    assert_eq!(CutRunner::new(&mut fail).run(&args_vec(&["v1.0.1"])), 1);
    assert_eq!(fail.reset_to, vec!["aaa111".to_string()]);
}

#[test]
fn push_retries_up_to_five_times_under_at_head_and_takes_back_on_exhaustion() {
    let mut ok = FakeWorld::new();
    ok.push_results = VecDeque::from([
        Err(ReleaseCutError::Failed("rejected".to_string())),
        Err(ReleaseCutError::Failed("rejected".to_string())),
        Ok(()),
    ]);
    ok.is_ancestor_answers = VecDeque::from([false, true, false, true]);
    assert_eq!(
        CutRunner::new(&mut ok).run(&args_vec(&["v1.0.1", "--at-head", "--no-dmg"])),
        0
    );
    assert_eq!(
        ok.calls.iter().filter(|c| c.starts_with("push:")).count(),
        3
    );
    assert_eq!(
        ok.calls
            .iter()
            .filter(|c| c.starts_with("merge:v1.0.1"))
            .count(),
        2
    );

    let mut exhausted = FakeWorld::new();
    exhausted.push_results = VecDeque::from([
        Err(ReleaseCutError::Failed("r1".to_string())),
        Err(ReleaseCutError::Failed("r2".to_string())),
        Err(ReleaseCutError::Failed("r3".to_string())),
        Err(ReleaseCutError::Failed("r4".to_string())),
        Err(ReleaseCutError::Failed("r5".to_string())),
        Err(ReleaseCutError::Failed("r6".to_string())),
    ]);
    exhausted.is_ancestor_answers = VecDeque::from([
        false, true, false, true, false, true, false, true, false, true,
    ]);
    assert_eq!(
        CutRunner::new(&mut exhausted).run(&args_vec(&["v1.0.1", "--at-head", "--no-dmg"])),
        1
    );
    assert_eq!(
        exhausted
            .calls
            .iter()
            .filter(|c| c.starts_with("push:"))
            .count(),
        6
    );
    assert_eq!(
        exhausted.reset_to.last().map(String::as_str),
        Some("aaa111")
    );
    assert!(exhausted.deleted_tags.contains(&"v1.0.1".to_string()));
}

#[test]
fn through_outage_retries_unreachable_and_avoids_duplicate_create_when_view_finds_it() {
    let mut w = FakeWorld::new();
    w.create_results = VecDeque::from([Err(ReleaseCutError::Failed("timeout".to_string()))]);
    w.reachable_answers = VecDeque::from([false, true]);
    w.view_results = VecDeque::from([Ok(Some(ReleaseView {
        tag: "v1.0.1".to_string(),
        draft: true,
        assets: vec![],
        missing: expected_assets("v1.0.1"),
    }))]);
    assert_eq!(
        CutRunner::new(&mut w).run(&args_vec(&["v1.0.1", "--no-dmg"])),
        0
    );
    assert_eq!(w.created.len(), 1);
    assert_eq!(w.sleeps, vec![60]);
    assert_eq!(
        w.out
            .iter()
            .filter(|l| l.contains("GitHub is not reachable"))
            .count(),
        1
    );

    let mut reachable_fail = FakeWorld::new();
    reachable_fail.create_results =
        VecDeque::from([Err(ReleaseCutError::Failed("HTTP 422".to_string()))]);
    reachable_fail.reachable_answers = VecDeque::from([true]);
    assert_eq!(
        CutRunner::new(&mut reachable_fail).run(&args_vec(&["v1.0.1", "--no-dmg"])),
        1
    );
    assert_eq!(reachable_fail.created.len(), 1);
    assert_eq!(reachable_fail.sleeps, Vec::<u64>::new());
    assert_eq!(reachable_fail.reports.len(), 1);
}

#[test]
fn resume_handles_published_draft_missing_view_error_dry_run_and_no_dmg() {
    let base_resume = || {
        let mut w = FakeWorld::new();
        w.remote_has_tag = true;
        w.head_revs = VecDeque::from(["tag111".to_string()]);
        w.tag_revs
            .insert("v1.0.0^{commit}".to_string(), "tag111".to_string());
        w.files.insert(
            PathBuf::from("changelog/v1.0.0.md"),
            "## v1.0.0 · 2026-12-20\n\n### Fix\n\n- **Fixed** Done.\n".to_string(),
        );
        w
    };

    let mut published = base_resume();
    published.view_results = VecDeque::from([Ok(Some(ReleaseView {
        tag: "v1.0.0".to_string(),
        draft: false,
        assets: expected_assets("v1.0.0"),
        missing: vec![],
    }))]);
    assert_eq!(
        CutRunner::new(&mut published).run(&args_vec(&["v1.0.0", "--resume"])),
        0
    );
    assert_eq!(published.created, []);
    assert_eq!(published.uploaded, []);
    assert_eq!(published.edited, []);

    let mut draft = base_resume();
    draft.view_results = VecDeque::from([Ok(Some(ReleaseView {
        tag: "v1.0.0".to_string(),
        draft: true,
        assets: vec![],
        missing: expected_assets("v1.0.0"),
    }))]);
    assert_eq!(
        CutRunner::new(&mut draft).run(&args_vec(&["v1.0.0", "--resume"])),
        0
    );
    assert_eq!(draft.created, []);
    assert_eq!(draft.uploaded.len(), 1);
    assert_eq!(draft.edited.len(), 1);
    assert_eq!(draft.edited[0].1.draft, Some(false));

    let mut missing = base_resume();
    missing.view_results = VecDeque::from([Ok(None)]);
    assert_eq!(
        CutRunner::new(&mut missing).run(&args_vec(&["v1.0.0", "--resume"])),
        0
    );
    assert_eq!(missing.created.len(), 1);
    assert_eq!(missing.created[0].notes, "### Fix\n\n- **Fixed** Done.\n");
    assert_eq!(missing.uploaded.len(), 1);
    assert_eq!(missing.edited.len(), 1);

    let mut view_err = base_resume();
    view_err.view_results = VecDeque::from([Err(ReleaseCutError::Failed("HTTP 502".to_string()))]);
    view_err.reachable_answers = VecDeque::from([true]);
    assert_eq!(
        CutRunner::new(&mut view_err).run(&args_vec(&["v1.0.0", "--resume"])),
        1
    );
    assert_eq!(view_err.created, []);
    assert_eq!(view_err.uploaded, []);
    assert_eq!(
        view_err.reset_to,
        Vec::<String>::new(),
        "resume never resets HEAD"
    );

    let mut dry = base_resume();
    dry.view_results = VecDeque::from([Ok(None)]);
    assert_eq!(
        CutRunner::new(&mut dry).run(&args_vec(&["v1.0.0", "--resume", "--dry-run"])),
        0
    );
    assert_eq!(dry.created, []);
    assert!(dry.out.join("\n").contains("Resuming v1.0.0 would now:"));

    let mut no_dmg = base_resume();
    no_dmg.view_results = VecDeque::from([Ok(Some(ReleaseView {
        tag: "v1.0.0".to_string(),
        draft: true,
        assets: vec![],
        missing: expected_assets("v1.0.0"),
    }))]);
    assert_eq!(
        CutRunner::new(&mut no_dmg).run(&args_vec(&["v1.0.0", "--resume", "--no-dmg"])),
        0
    );
    assert_eq!(no_dmg.uploaded, []);
    assert_eq!(no_dmg.edited.len(), 1);
    assert_eq!(no_dmg.edited[0].1.draft, Some(false));
}
