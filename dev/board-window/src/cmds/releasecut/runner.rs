use super::{ChangelogCut, CutArgOutcome, CutArgs, CutMode, ReleaseCutError, HELP, USAGE};
use crate::cmds::githubrelease::{ReleaseView, Repo};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoTarget {
    pub host: String,
    pub slug: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateRelease {
    pub tag: String,
    pub title: String,
    pub notes: String,
    pub draft: bool,
    pub prerelease: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditRelease {
    pub draft: Option<bool>,
    pub prerelease: Option<bool>,
    pub latest: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildFetch {
    Fetched(String),
    Unsent(String),
    Failed(String),
    Stopped(i32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleFail {
    Failed { log: PathBuf, tail: String },
    Signalled(i32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanResult {
    Absent,
    Clean(String),
    Stopped(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamRef {
    pub full: String,
    pub remote: String,
    pub branch: String,
}

impl UpstreamRef {
    pub fn parse(upstream: &str) -> Result<Self, ReleaseCutError> {
        let Some((remote, branch)) = upstream.split_once('/') else {
            return Err(ReleaseCutError::Failed(format!(
                "invalid upstream branch {upstream}"
            )));
        };
        if remote.is_empty() || branch.is_empty() {
            return Err(ReleaseCutError::Failed(format!(
                "invalid upstream branch {upstream}"
            )));
        }
        Ok(Self {
            full: upstream.to_string(),
            remote: remote.to_string(),
            branch: branch.to_string(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutConfig {
    pub local_remotes_only: bool,
    pub github_host_override: Option<String>,
    pub release_tests: String,
    pub release_wait_secs: u64,
    pub prw_dev_display: String,
}

pub trait GitRead {
    fn status_porcelain(&mut self) -> Result<String, ReleaseCutError>;
    fn upstream(&mut self) -> Result<String, ReleaseCutError>;
    fn remote_url(&mut self, remote: &str) -> Result<String, ReleaseCutError>;
    fn rev_parse(&mut self, rev: &str) -> Result<String, ReleaseCutError>;
    fn is_ancestor(&mut self, ancestor: &str, descendant: &str) -> Result<bool, ReleaseCutError>;
    fn remote_tags(&mut self, remote: &str) -> Vec<String>;
    fn merged_tags(&mut self, upstream: &str) -> Vec<String>;
    fn remote_has_tag(&mut self, remote: &str, tag: &str) -> bool;
    fn diff_names(&mut self, from: &str, to: &str) -> Result<Vec<String>, ReleaseCutError>;
}

pub trait GitWrite {
    fn fetch_upstream_and_tags(
        &mut self,
        remote: &str,
        branch: &str,
        upstream: &str,
    ) -> Result<(), ReleaseCutError>;
    fn fetch_branch(
        &mut self,
        remote: &str,
        branch: &str,
        upstream: &str,
    ) -> Result<(), ReleaseCutError>;
    fn merge_ff_only(&mut self, upstream: &str) -> Result<(), ReleaseCutError>;
    fn add_and_commit(&mut self, paths: &[&str], message: &str) -> Result<(), ReleaseCutError>;
    fn delete_local_tag(&mut self, tag: &str);
    fn create_annotated_tag(&mut self, tag: &str, message: &str) -> Result<(), ReleaseCutError>;
    fn push_atomic(&mut self, remote: &str, branch: &str, tag: &str)
        -> Result<(), ReleaseCutError>;
    fn reset_hard(&mut self, rev: &str) -> Result<(), ReleaseCutError>;
    fn merge_no_edit(&mut self, rev: &str, message: &str) -> Result<(), ReleaseCutError>;
    fn abort_merge(&mut self);
}

pub trait GithubOps {
    fn auth(&mut self, host: &str) -> Result<(), ReleaseCutError>;
    fn view(
        &mut self,
        target: &RepoTarget,
        tag: &str,
    ) -> Result<Option<ReleaseView>, ReleaseCutError>;
    fn create(&mut self, target: &RepoTarget, req: &CreateRelease) -> Result<(), ReleaseCutError>;
    fn upload(
        &mut self,
        target: &RepoTarget,
        tag: &str,
        files: &[PathBuf],
    ) -> Result<(), ReleaseCutError>;
    fn edit(
        &mut self,
        target: &RepoTarget,
        tag: &str,
        patch: &EditRelease,
    ) -> Result<(), ReleaseCutError>;
    fn reachable(&mut self, remote: &str) -> bool;
}

pub trait BuildOps {
    fn has_cargo(&mut self) -> bool;
    fn run_tests(&mut self, cmd: &str) -> Result<(), ReleaseCutError>;
    fn release_build(&mut self, version: &str, dist: &Path, others: bool) -> BuildFetch;
    fn run_bundle(
        &mut self,
        dist: &Path,
        args: &[&str],
        log_name: &str,
        sign_key: Option<&str>,
    ) -> Result<(), BundleFail>;
    fn sign_key(&mut self) -> Option<String>;
    fn scan(&mut self, dist: &Path, version: &str) -> ScanResult;
    fn report(&mut self, version: &str, what: &str, detail: &str, log: Option<&Path>);
}

pub trait CutEnv {
    fn today(&self) -> String;
    fn signal_seen(&self) -> i32;
    fn sleep(&mut self, secs: u64);
    fn out(&mut self, line: &str);
    fn err(&mut self, line: &str);
    fn read_file(&self, path: &Path) -> Result<String, ReleaseCutError>;
    fn write_file(&mut self, path: &Path, text: &str) -> Result<(), ReleaseCutError>;
    fn remove_file(&mut self, path: &Path);
    fn file_exists(&self, path: &Path) -> bool;
    fn non_empty_file(&self, path: &Path) -> bool;
    fn make_dist(&mut self) -> Result<PathBuf, ReleaseCutError>;
    fn remove_dist(&mut self, dir: &Path);
    fn upload_files(
        &self,
        dist: &Path,
        version: &str,
        others: bool,
    ) -> Result<Vec<PathBuf>, ReleaseCutError>;
    fn sha256_files(&self, dist: &Path, version: &str) -> Vec<PathBuf>;
    fn config(&self) -> &CutConfig;
    fn set_upstream_env(&mut self, upstream: &str);
}

pub trait CutWorld: GitRead + GitWrite + GithubOps + BuildOps + CutEnv {}

impl<T: GitRead + GitWrite + GithubOps + BuildOps + CutEnv> CutWorld for T {}

#[derive(Default)]
struct RollbackState {
    base: Option<String>,
    tagged: bool,
    pushed: bool,
    dist: Option<PathBuf>,
}

struct BuiltArtifacts {
    files: Vec<PathBuf>,
}

enum ResumeView {
    Found(ReleaseView),
    Missing,
}

pub struct CutRunner<'a, W: CutWorld + ?Sized> {
    world: &'a mut W,
}

impl<'a, W: CutWorld + ?Sized> CutRunner<'a, W> {
    pub fn new(world: &'a mut W) -> Self {
        Self { world }
    }

    pub fn run(&mut self, raw_args: &[String]) -> i32 {
        match CutArgs::parse(raw_args) {
            Ok(CutArgOutcome::Help) => {
                self.world.out(&format!("{USAGE}\n\n{HELP}"));
                0
            }
            Ok(CutArgOutcome::Run(args)) => match self.execute(&args) {
                Ok(()) => 0,
                Err(ReleaseCutError::Usage(msg)) => {
                    self.world.err(&msg);
                    2
                }
                Err(ReleaseCutError::Signalled(sig)) => 128 + sig,
                Err(err) => {
                    self.world.err(&format!("✗ {err}"));
                    err.exit_code()
                }
            },
            Err(ReleaseCutError::Usage(msg)) => {
                self.world.err(&msg);
                2
            }
            Err(err) => {
                self.world.err(&format!("✗ {err}"));
                err.exit_code()
            }
        }
    }

    pub fn execute(&mut self, args: &CutArgs) -> Result<(), ReleaseCutError> {
        if args.mode == CutMode::Promote {
            return self.run_promote(args);
        }
        let mut state = RollbackState::default();
        let outcome = self.execute_with_state(args, &mut state);
        if let Some(dist) = state.dist.take() {
            self.world.remove_dist(&dist);
        }
        if outcome.is_err() {
            if let Some(base) = state.base.take() {
                if !state.pushed {
                    self.rollback(&base, &args.version, state.tagged);
                }
            }
        }
        outcome
    }

    fn execute_with_state(
        &mut self,
        args: &CutArgs,
        state: &mut RollbackState,
    ) -> Result<(), ReleaseCutError> {
        let changes = self.world.status_porcelain()?;
        if !changes.trim().is_empty() {
            return Err(ReleaseCutError::Failed(format!(
                "the working tree has changes; commit or remove them first:\n{changes}"
            )));
        }
        let upstream_raw = self.world.upstream()?;
        let upstream = UpstreamRef::parse(upstream_raw.trim())?;
        let url = self.world.remote_url(&upstream.remote)?;
        let is_local = url.starts_with('/') || url.starts_with("file://");
        if self.world.config().local_remotes_only && !is_local {
            return Err(ReleaseCutError::Failed(format!(
                "{} is not a local folder (test sandbox)",
                upstream.remote
            )));
        }
        if args.mode == CutMode::Resume {
            self.run_resume(args, &upstream, &url, is_local, state)
        } else {
            self.run_normal(args, &upstream, &url, is_local, state)
        }
    }

    fn run_promote(&mut self, args: &CutArgs) -> Result<(), ReleaseCutError> {
        ChangelogCut::validate_version_format(&args.version)?;
        let prw_dev = self.world.config().prw_dev_display.clone();
        let promote_cmd = format!(
            "{prw_dev} run github-release edit {} --prerelease=false --latest",
            args.version
        );
        if args.dry_run {
            self.say(&format!(
                "dry run: would make {} a full release: {promote_cmd}",
                args.version
            ));
            return Ok(());
        }
        let target = self.promote_target()?;
        let patch = EditRelease {
            draft: None,
            prerelease: Some(false),
            latest: true,
        };
        if self.world.edit(&target, &args.version, &patch).is_err() {
            self.world.report(
                &args.version,
                "it is still a pre-release",
                &format!(
                    "Only installs with Beta updates on take it. Make it a full release by hand: {promote_cmd}"
                ),
                None,
            );
            return Err(ReleaseCutError::Failed(format!(
                "{} is still a pre-release; make it a full release by hand: {promote_cmd}",
                args.version
            )));
        }
        self.say(&format!(
            "{} is a full release now: every install takes it",
            args.version
        ));
        Ok(())
    }

    fn promote_target(&mut self) -> Result<RepoTarget, ReleaseCutError> {
        let host_override = self.world.config().github_host_override.clone();
        let Ok(upstream_raw) = self.world.upstream() else {
            return Ok(RepoTarget {
                host: host_override.unwrap_or_else(|| "github.com".to_string()),
                slug: None,
            });
        };
        let Ok(upstream) = UpstreamRef::parse(upstream_raw.trim()) else {
            return Ok(RepoTarget {
                host: host_override.unwrap_or_else(|| "github.com".to_string()),
                slug: None,
            });
        };
        let Ok(url) = self.world.remote_url(&upstream.remote) else {
            return Ok(RepoTarget {
                host: host_override.unwrap_or_else(|| "github.com".to_string()),
                slug: None,
            });
        };
        if url.starts_with('/') || url.starts_with("file://") {
            return Ok(RepoTarget {
                host: host_override.unwrap_or_else(|| "github.com".to_string()),
                slug: None,
            });
        }
        let repo = Repo::from_url(&url).ok_or_else(|| {
            ReleaseCutError::Failed(format!(
                "cannot tell the GitHub host and repo of {} ({url})",
                upstream.remote
            ))
        })?;
        Ok(RepoTarget {
            host: repo.host,
            slug: Some(repo.slug),
        })
    }

    fn run_resume(
        &mut self,
        args: &CutArgs,
        upstream: &UpstreamRef,
        url: &str,
        is_local: bool,
        state: &mut RollbackState,
    ) -> Result<(), ReleaseCutError> {
        ChangelogCut::validate_version_format(&args.version)?;
        self.world
            .fetch_upstream_and_tags(&upstream.remote, &upstream.branch, &upstream.full)?;
        if !self.world.remote_has_tag(&upstream.remote, &args.version) {
            return Err(ReleaseCutError::Failed(format!(
                "{} is not a tag on {}",
                args.version, upstream.remote
            )));
        }
        let head = self.world.rev_parse("HEAD")?;
        let tag_commit = self
            .world
            .rev_parse(&format!("{}^{{commit}}", args.version))?;
        if head != tag_commit {
            return Err(ReleaseCutError::Failed(format!(
                "HEAD is not at tag {}",
                args.version
            )));
        }
        state.pushed = true;
        let target = self.setup_github_and_dist(args, upstream, url, is_local, state)?;
        let view_res = self.through_outage(&upstream.remote, |this| {
            match this.world.view(&target, &args.version) {
                Ok(Some(view)) => Ok(ResumeView::Found(view)),
                Ok(None) => Ok(ResumeView::Missing),
                Err(err) => Err(err),
            }
        });
        let view_state = view_res.map_err(|err| {
            if matches!(err, ReleaseCutError::Signalled(_)) {
                err
            } else {
                ReleaseCutError::Failed(format!(
                    "github-release view failed for {}: {err}",
                    args.version
                ))
            }
        })?;
        if let ResumeView::Found(view) = &view_state {
            if !view.draft && view.missing.is_empty() {
                self.say(&format!(
                    "{} is already published: {} published ({} files)",
                    args.version,
                    view.tag,
                    view.assets.len()
                ));
                return Ok(());
            }
        }
        let notes = if matches!(view_state, ResumeView::Missing) {
            let rel_path = PathBuf::from(format!("changelog/{}.md", args.version));
            if !self.world.file_exists(&rel_path) {
                return Err(ReleaseCutError::Failed(format!(
                    "changelog/{}.md is missing for {}",
                    args.version, args.version
                )));
            }
            let text = self.world.read_file(&rel_path)?;
            ChangelogCut::notes_from_release(&text)
        } else {
            String::new()
        };
        if args.dry_run {
            let dist = state.dist.clone().ok_or_else(|| {
                ReleaseCutError::Failed("internal error: missing dist folder".to_string())
            })?;
            if !args.no_dmg() {
                self.build_artifacts(args, &dist, true)?;
                self.say(&format!(
                    "the desktop apps build: PR-Watch-{}.dmg and PR-Watch-Plus-{}.dmg",
                    args.version, args.version
                ));
            }
            self.say(&format!(
                "dry run, every check passed. Resuming {} would now:",
                args.version
            ));
            if matches!(view_state, ResumeView::Missing) {
                let pre = if args.prerelease() {
                    " as a pre-release (beta)"
                } else {
                    ""
                };
                let draft = if args.no_dmg() { "" } else { " as a draft" };
                self.world.out(&format!(
                    "  run prw-dev run github-release create {}{pre}{draft} with notes from changelog/{}.md",
                    args.version, args.version
                ));
            }
            if args.no_dmg() {
                self.world.out(&format!(
                    "  publish {} (prw-dev run github-release edit --draft=false)",
                    args.version
                ));
            } else {
                self.world.out(&format!(
                    "  attach the DMGs (PR-Watch-{0}.dmg, PR-Watch-Plus-{0}.dmg), zips, pr-watch-{0}, ticket-workflow-{0} and their .sha256 (prw-dev run github-release upload --clobber), then publish it (prw-dev run github-release edit --draft=false)",
                    args.version
                ));
            }
            return Ok(());
        }
        if matches!(view_state, ResumeView::Missing) {
            self.ensure_release_created(args, &upstream.remote, &target, &notes)?;
        }
        if args.no_dmg() {
            self.publish_draft(args, &upstream.remote, &target)?;
        } else {
            let dist = state.dist.clone().ok_or_else(|| {
                ReleaseCutError::Failed("internal error: missing dist folder".to_string())
            })?;
            let built = self.build_and_scan(args, &dist, state)?;
            self.upload_and_publish(args, &upstream.remote, &target, &built.files)?;
        }
        self.say_released(args);
        Ok(())
    }

    fn run_normal(
        &mut self,
        args: &CutArgs,
        upstream: &UpstreamRef,
        url: &str,
        is_local: bool,
        state: &mut RollbackState,
    ) -> Result<(), ReleaseCutError> {
        let is_level = self.fetch_and_check_level(upstream)?;
        if !is_level && (!args.at_head || !self.world.is_ancestor("HEAD", &upstream.full)?) {
            return Err(ReleaseCutError::Failed(format!(
                "this copy is not level with {}: a release is cut from what is pushed (push, or git pull --ff-only)",
                upstream.full
            )));
        }
        let remote_tags = self.world.remote_tags(&upstream.remote);
        let merged_tags = self.world.merged_tags(&upstream.full);
        ChangelogCut::check_version(&args.version, &remote_tags, &merged_tags)?;
        let today = self.world.today();
        let initial_changelog = self.world.read_file(Path::new("CHANGELOG.md"))?;
        let preview = ChangelogCut::cut(&initial_changelog, &args.version, &today)?;
        self.say(&format!(
            "{}: new, and CHANGELOG.md has its section",
            args.version
        ));
        let target = self.setup_github_and_dist(args, upstream, url, is_local, state)?;
        let tests_cmd = self.world.config().release_tests.clone();
        self.say(&format!("running the tests: {tests_cmd}"));
        self.world.run_tests(&tests_cmd).map_err(|err| {
            if matches!(err, ReleaseCutError::Signalled(_)) {
                err
            } else {
                ReleaseCutError::Failed("the tests failed: no release".to_string())
            }
        })?;
        self.check_signal()?;
        if !args.at_head && !self.fetch_and_check_level(upstream)? {
            self.fast_forward_notes_only(upstream)?;
        }
        if args.dry_run {
            let dist = state.dist.clone().ok_or_else(|| {
                ReleaseCutError::Failed("internal error: missing dist folder".to_string())
            })?;
            if !args.no_dmg() {
                self.build_artifacts(args, &dist, true)?;
                self.say(&format!(
                    "the desktop apps build: PR-Watch-{}.dmg and PR-Watch-Plus-{}.dmg",
                    args.version, args.version
                ));
            }
            self.print_normal_dry_run(args, upstream, &today, &preview.notes);
            return Ok(());
        }
        let base = self.world.rev_parse("HEAD")?;
        state.base = Some(base.clone());
        let fresh_changelog = self.world.read_file(Path::new("CHANGELOG.md"))?;
        let cut = ChangelogCut::cut(&fresh_changelog, &args.version, &today)?;
        let release_file_path = format!("changelog/{}.md", args.version);
        self.world
            .write_file(Path::new(&release_file_path), &cut.release_file)?;
        self.world
            .write_file(Path::new("CHANGELOG.md"), &cut.changelog)?;
        self.world.add_and_commit(
            &["CHANGELOG.md", &release_file_path],
            &format!("Release {}", args.version),
        )?;
        self.check_signal()?;
        let built = if args.no_dmg() {
            None
        } else {
            let dist = state.dist.clone().ok_or_else(|| {
                ReleaseCutError::Failed("internal error: missing dist folder".to_string())
            })?;
            Some(self.build_and_scan(args, &dist, state)?)
        };
        self.check_signal()?;
        self.world.delete_local_tag(&args.version);
        state.tagged = true;
        self.world
            .create_annotated_tag(&args.version, &format!("Release {}", args.version))?;
        if self.push_release(args, upstream, &base).is_err() {
            return Err(self.stop_cut(
                args,
                state,
                "the push failed",
                &format!(
                    "If {} moved meanwhile: git pull --ff-only, then run it again",
                    upstream.full
                ),
                false,
            ));
        }
        state.pushed = true;
        self.say(&format!("pushed {} to {}", args.version, upstream.full));
        self.ensure_release_created(args, &upstream.remote, &target, &cut.notes)?;
        if let Some(built) = built {
            self.upload_and_publish(args, &upstream.remote, &target, &built.files)?;
        }
        self.say_released(args);
        self.say("with the repo variable RELEASE_BUILDS set to on, GitHub builds the files (.github/workflows/release-build.yml) and this Mac fetches, scans and publishes them");
        Ok(())
    }

    fn fetch_and_check_level(&mut self, upstream: &UpstreamRef) -> Result<bool, ReleaseCutError> {
        self.world
            .fetch_upstream_and_tags(&upstream.remote, &upstream.branch, &upstream.full)?;
        let head = self.world.rev_parse("HEAD")?;
        let up = self.world.rev_parse(&upstream.full)?;
        Ok(head == up)
    }

    fn fast_forward_notes_only(&mut self, upstream: &UpstreamRef) -> Result<(), ReleaseCutError> {
        let moved = self.world.diff_names("HEAD", &upstream.full)?;
        let ancestor = self.world.is_ancestor("HEAD", &upstream.full)?;
        let notes_only = !moved.is_empty() && moved.iter().all(|path| Self::is_note_path(path));
        if ancestor && notes_only && self.world.merge_ff_only(&upstream.full).is_ok() {
            self.say(&format!(
                "{} moved by notes only ({} files): the release goes on top of it",
                upstream.full,
                moved.len()
            ));
            Ok(())
        } else {
            Err(ReleaseCutError::Failed(format!(
                "{} moved while the tests ran: git pull --ff-only, then run it again",
                upstream.full
            )))
        }
    }

    fn is_note_path(path: &str) -> bool {
        path == "WORK.md" || path == "DECISIONS.md" || path.starts_with("dev/")
    }

    fn setup_github_and_dist(
        &mut self,
        args: &CutArgs,
        upstream: &UpstreamRef,
        url: &str,
        is_local: bool,
        state: &mut RollbackState,
    ) -> Result<RepoTarget, ReleaseCutError> {
        let target = if is_local {
            let host = self
                .world
                .config()
                .github_host_override
                .clone()
                .unwrap_or_else(|| "github.com".to_string());
            RepoTarget { host, slug: None }
        } else {
            let repo = Repo::from_url(url).ok_or_else(|| {
                ReleaseCutError::Failed(format!(
                    "cannot tell the GitHub host and repo of {} ({url})",
                    upstream.remote
                ))
            })?;
            self.world
                .set_upstream_env(&format!("{}/{}", repo.host, repo.slug));
            RepoTarget {
                host: repo.host,
                slug: Some(repo.slug),
            }
        };
        if self.world.auth(&target.host).is_err() {
            return Err(ReleaseCutError::Failed(format!(
                "no working GitHub token for {} in the Keychain (pr-watch-github), so it cannot publish the release",
                target.host
            )));
        }
        self.say(&format!("GitHub token for {} is valid", target.host));
        if !args.no_dmg() && !self.world.has_cargo() {
            return Err(ReleaseCutError::Failed(
                "no cargo to build the desktop app's binaries: install Rust from https://rustup.rs (or --no-dmg)"
                    .to_string(),
            ));
        }
        let dist = self.world.make_dist()?;
        state.dist = Some(dist);
        Ok(target)
    }

    fn build_artifacts(
        &mut self,
        args: &CutArgs,
        dist: &Path,
        dry_run: bool,
    ) -> Result<Vec<PathBuf>, ReleaseCutError> {
        let need_local = if dry_run {
            true
        } else {
            match self.world.release_build(&args.version, dist, true) {
                BuildFetch::Fetched(line) => {
                    if !line.is_empty() {
                        self.say_err(&line);
                    }
                    false
                }
                BuildFetch::Unsent(line) => {
                    if !line.is_empty() {
                        self.say_err(&line);
                    }
                    true
                }
                BuildFetch::Stopped(sig) => return Err(ReleaseCutError::Signalled(sig)),
                BuildFetch::Failed(line) => {
                    if !line.is_empty() {
                        self.say_err(&line);
                    }
                    self.say_err("GitHub did not build the files, so this Mac does");
                    let detail = if line.is_empty() {
                        "release-build failed and said nothing"
                    } else {
                        line.as_str()
                    };
                    self.world.report(
                        &args.version,
                        "GitHub did not build the files, so this Mac does",
                        detail,
                        None,
                    );
                    true
                }
            }
        };
        if need_local {
            self.build_here(args, dist)?;
        }
        self.check_signal()?;
        self.world.upload_files(dist, &args.version, !need_local)
    }

    fn build_here(&mut self, args: &CutArgs, dist: &Path) -> Result<(), ReleaseCutError> {
        let dist_str = dist.to_string_lossy().into_owned();
        let plain_args = ["--version", args.version.as_str(), "--out", &dist_str];
        if let Err(fail) = self.world.run_bundle(dist, &plain_args, "build.log", None) {
            return Err(self.handle_bundle_fail(
                &args.version,
                "the desktop app did not build",
                fail,
            ));
        }
        self.check_signal()?;
        let plus_args = [
            "--plus",
            "--version",
            args.version.as_str(),
            "--out",
            &dist_str,
        ];
        if let Err(fail) = self
            .world
            .run_bundle(dist, &plus_args, "build-plus.log", None)
        {
            return Err(self.handle_bundle_fail(
                &args.version,
                "the Plus edition did not build",
                fail,
            ));
        }
        Ok(())
    }

    fn handle_bundle_fail(
        &mut self,
        version: &str,
        what: &str,
        fail: BundleFail,
    ) -> ReleaseCutError {
        match fail {
            BundleFail::Signalled(sig) => ReleaseCutError::Signalled(sig),
            BundleFail::Failed { log, tail } => {
                if !tail.is_empty() {
                    self.world.err(&tail);
                }
                self.world.report(
                    version,
                    what,
                    "Nothing is released. Fix what the build says (its log is the detail), then run prw-dev run release-cut again; or release with --no-dmg.",
                    Some(&log),
                );
                ReleaseCutError::Failed(what.to_string())
            }
        }
    }

    fn build_and_scan(
        &mut self,
        args: &CutArgs,
        dist: &Path,
        state: &mut RollbackState,
    ) -> Result<BuiltArtifacts, ReleaseCutError> {
        let mut files = match self.build_artifacts(args, dist, false) {
            Ok(files) => files,
            Err(ReleaseCutError::Signalled(sig)) => return Err(ReleaseCutError::Signalled(sig)),
            Err(err) => {
                if matches!(err, ReleaseCutError::MissingFile(_)) {
                    self.world.err(&err.to_string());
                }
                return Err(self.stop_cut(
                    args,
                    state,
                    "the desktop app did not build (the lines above)",
                    "Fix it, or release with --no-dmg",
                    false,
                ));
            }
        };
        self.say(&format!(
            "built PR-Watch-{0}.dmg, PR-Watch-Plus-{0}.dmg, pr-watch-{0} and ticket-workflow-{0}",
            args.version
        ));
        let sigs = self.sign_checksums(args, dist, state)?;
        files.extend(sigs);
        match self.world.scan(dist, &args.version) {
            ScanResult::Absent => {}
            ScanResult::Clean(said) => self.say(&format!("the built files are clean: {said}")),
            ScanResult::Stopped(said) => {
                let detail = if said.trim().is_empty() {
                    "it said nothing"
                } else {
                    said.as_str()
                };
                return Err(self.stop_cut(
                    args,
                    state,
                    "the scan of the built files stopped it",
                    detail,
                    true,
                ));
            }
        }
        Ok(BuiltArtifacts { files })
    }

    fn sign_checksums(
        &mut self,
        args: &CutArgs,
        dist: &Path,
        state: &mut RollbackState,
    ) -> Result<Vec<PathBuf>, ReleaseCutError> {
        let Some(key) = self.world.sign_key().filter(|k| !k.is_empty()) else {
            return Ok(Vec::new());
        };
        let sha_files = self.world.sha256_files(dist, &args.version);
        if sha_files.is_empty() {
            return Ok(Vec::new());
        }
        let path_strings: Vec<String> = sha_files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let mut bundle_args = Vec::with_capacity(path_strings.len() + 1);
        bundle_args.push("--sign");
        for path in &path_strings {
            bundle_args.push(path.as_str());
        }
        if let Err(fail) = self
            .world
            .run_bundle(dist, &bundle_args, "sign.log", Some(&key))
        {
            match fail {
                BundleFail::Signalled(sig) => return Err(ReleaseCutError::Signalled(sig)),
                BundleFail::Failed { tail, .. } => {
                    if !tail.is_empty() {
                        self.world.err(&tail);
                    }
                    return Err(self.stop_cut(
                        args,
                        state,
                        "the checksums were not signed",
                        "Fix PR_WATCH_UPDATE_SIGN_KEY or the Keychain entry, then run prw-dev run release-cut again",
                        false,
                    ));
                }
            }
        }
        let mut sigs = Vec::with_capacity(sha_files.len());
        for sha in &sha_files {
            let sig = PathBuf::from(format!("{}.sig", sha.display()));
            if !self.world.non_empty_file(&sig) {
                return Err(self.stop_cut(
                    args,
                    state,
                    "the checksums were not signed",
                    &format!("missing {} after signing", sig.display()),
                    false,
                ));
            }
            sigs.push(sig);
        }
        self.say(&format!("signed {} checksum files", sigs.len()));
        Ok(sigs)
    }

    fn push_release(
        &mut self,
        args: &CutArgs,
        upstream: &UpstreamRef,
        base: &str,
    ) -> Result<(), ReleaseCutError> {
        let mut tries = 0;
        loop {
            if self
                .world
                .push_atomic(&upstream.remote, &upstream.branch, &args.version)
                .is_ok()
            {
                return Ok(());
            }
            if !args.at_head || tries >= 5 {
                return Err(ReleaseCutError::Failed("push failed".to_string()));
            }
            tries += 1;
            self.world
                .fetch_branch(&upstream.remote, &upstream.branch, &upstream.full)?;
            if self.world.is_ancestor(&upstream.full, "HEAD")?
                || !self.world.is_ancestor(base, &upstream.full)?
            {
                return Err(ReleaseCutError::Failed("upstream diverged".to_string()));
            }
            self.world.reset_hard(&upstream.full)?;
            self.world.merge_no_edit(
                &format!("{}^{{commit}}", args.version),
                &format!("Merge release {} into {}", args.version, upstream.full),
            )?;
        }
    }

    fn ensure_release_created(
        &mut self,
        args: &CutArgs,
        remote: &str,
        target: &RepoTarget,
        notes: &str,
    ) -> Result<(), ReleaseCutError> {
        let req = CreateRelease {
            tag: args.version.clone(),
            title: args.version.clone(),
            notes: notes.to_string(),
            draft: !args.no_dmg(),
            prerelease: args.prerelease(),
        };
        let mut asked = false;
        let res = self.through_outage(remote, |this| {
            if asked && matches!(this.world.view(target, &args.version), Ok(Some(_))) {
                return Ok(());
            }
            asked = true;
            this.world.create(target, &req)
        });
        if let Err(err) = res {
            if matches!(err, ReleaseCutError::Signalled(_)) {
                return Err(err);
            }
            let prw_dev = self.world.config().prw_dev_display.clone();
            let pre = if args.prerelease() {
                " --prerelease"
            } else {
                ""
            };
            let resume_hint = if args.no_dmg() {
                format!(
                    "{prw_dev} run github-release create {} --notes-file changelog/{}.md{pre}",
                    args.version, args.version
                )
            } else {
                format!("{prw_dev} run release-cut {} --resume{pre}", args.version)
            };
            let dmg_note = if args.no_dmg() { "" } else { " and its DMG" };
            self.world.report(
                &args.version,
                "github-release create failed",
                &format!(
                    "The tag is pushed; app installs wait for the release{dmg_note}, and so do git checkouts that read the release list. Make it by hand: {resume_hint}"
                ),
                None,
            );
            return Err(ReleaseCutError::Failed(format!(
                "github-release create failed. The tag is pushed; finish by hand:\n  {resume_hint}"
            )));
        }
        Ok(())
    }

    fn upload_and_publish(
        &mut self,
        args: &CutArgs,
        remote: &str,
        target: &RepoTarget,
        files: &[PathBuf],
    ) -> Result<(), ReleaseCutError> {
        let upload_res = self.through_outage(remote, |this| {
            this.world.upload(target, &args.version, files)
        });
        if let Err(err) = upload_res {
            if matches!(err, ReleaseCutError::Signalled(_)) {
                return Err(err);
            }
            let prw_dev = self.world.config().prw_dev_display.clone();
            let hint = format!("{prw_dev} run release-cut {} --resume", args.version);
            self.world.report(
                &args.version,
                "the DMG was not attached, so it is still a draft",
                &format!("Attach it and publish it by hand: {hint}"),
                None,
            );
            return Err(ReleaseCutError::Failed(format!(
                "the DMG was not attached, so {} is still a draft; resume by hand:\n  {hint}",
                args.version
            )));
        }
        self.say(&format!(
            "attached PR-Watch-{0}.dmg, PR-Watch-{0}.zip, PR-Watch-Plus-{0}.dmg, PR-Watch-Plus-{0}.zip, pr-watch-{0}, ticket-workflow-{0} and their .sha256",
            args.version
        ));
        self.publish_draft(args, remote, target)
    }

    fn publish_draft(
        &mut self,
        args: &CutArgs,
        remote: &str,
        target: &RepoTarget,
    ) -> Result<(), ReleaseCutError> {
        let patch = EditRelease {
            draft: Some(false),
            prerelease: None,
            latest: false,
        };
        let res = self.through_outage(remote, |this| {
            this.world.edit(target, &args.version, &patch)
        });
        if let Err(err) = res {
            if matches!(err, ReleaseCutError::Signalled(_)) {
                return Err(err);
            }
            let prw_dev = self.world.config().prw_dev_display.clone();
            let hint = format!(
                "{prw_dev} run github-release edit {} --draft=false",
                args.version
            );
            self.world.report(
                &args.version,
                "it is still a draft",
                &format!("Publish it by hand: {hint}"),
                None,
            );
            return Err(ReleaseCutError::Failed(format!(
                "{} is still a draft; publish it by hand: {hint}",
                args.version
            )));
        }
        Ok(())
    }

    fn through_outage<T>(
        &mut self,
        remote: &str,
        mut op: impl FnMut(&mut Self) -> Result<T, ReleaseCutError>,
    ) -> Result<T, ReleaseCutError> {
        let mut told = false;
        loop {
            self.check_signal()?;
            match op(self) {
                Ok(val) => return Ok(val),
                Err(err) => {
                    if matches!(err, ReleaseCutError::Signalled(_)) {
                        return Err(err);
                    }
                    self.check_signal()?;
                    if self.world.reachable(remote) {
                        return Err(err);
                    }
                    if !told {
                        self.say("GitHub is not reachable: trying again every 1 min");
                        told = true;
                    }
                    let wait = self.world.config().release_wait_secs;
                    self.world.sleep(wait);
                }
            }
        }
    }

    fn print_normal_dry_run(
        &mut self,
        args: &CutArgs,
        upstream: &UpstreamRef,
        today: &str,
        notes: &str,
    ) {
        self.say("dry run, every check passed. A release would now:");
        self.world.out(&format!(
            "  move \"## Unreleased\" of CHANGELOG.md to changelog/{0}.md as \"## {0} · {today}\", and add the release's line to CHANGELOG.md",
            args.version
        ));
        let dmg_clause = if args.no_dmg() {
            ""
        } else {
            ", build the DMGs from it"
        };
        self.world.out(&format!(
            "  commit that as \"Release {0}\", tag it {0}{dmg_clause}, push the commit and the tag to {1}",
            args.version, upstream.full
        ));
        let pre_clause = if args.prerelease() {
            " as a pre-release (beta)"
        } else {
            ""
        };
        let draft_clause = if args.no_dmg() { "" } else { " as a draft" };
        self.world.out(&format!(
            "  run prw-dev run github-release create {}{pre_clause}{draft_clause} with these notes:",
            args.version
        ));
        for line in notes.lines() {
            self.world.out(&format!("    {line}"));
        }
        if !args.no_dmg() {
            self.world.out(&format!(
                "  attach the DMGs (PR-Watch-{0}.dmg, PR-Watch-Plus-{0}.dmg), zips, pr-watch-{0}, ticket-workflow-{0} and their .sha256 (prw-dev run github-release upload), then publish it (prw-dev run github-release edit)",
                args.version
            ));
        }
    }

    fn say_released(&mut self, args: &CutArgs) {
        let suffix = if args.prerelease() {
            format!(
                " as a pre-release (beta): prw-dev run release-cut --promote {} once its tests pass",
                args.version
            )
        } else {
            String::new()
        };
        self.say(&format!("released {}{suffix}", args.version));
    }

    fn stop_cut(
        &mut self,
        args: &CutArgs,
        state: &mut RollbackState,
        what: &str,
        detail: &str,
        scan_stop: bool,
    ) -> ReleaseCutError {
        let msg = if let Some(base) = state.base.take() {
            if state.pushed {
                format!("{what}\n{detail}")
            } else {
                self.rollback(&base, &args.version, state.tagged);
                format!(
                    "{what}, so nothing is released; the commit and the tag {} are taken back here.\n{detail}",
                    args.version
                )
            }
        } else {
            format!("{what}\n{detail}")
        };
        if scan_stop {
            ReleaseCutError::ScanStopped(msg)
        } else {
            ReleaseCutError::Failed(msg)
        }
    }

    fn rollback(&mut self, base: &str, version: &str, tagged: bool) {
        self.world.abort_merge();
        if tagged {
            self.world.delete_local_tag(version);
        }
        if let Err(err) = self.world.reset_hard(base) {
            self.world
                .err(&format!("release-cut: reset to {base} failed: {err}"));
        }
        self.world
            .remove_file(Path::new(&format!("changelog/{version}.md")));
    }

    fn check_signal(&self) -> Result<(), ReleaseCutError> {
        let sig = self.world.signal_seen();
        if sig == 0 {
            Ok(())
        } else {
            Err(ReleaseCutError::Signalled(sig))
        }
    }

    fn say(&mut self, line: &str) {
        self.world.out(&format!("• {line}"));
    }

    fn say_err(&mut self, line: &str) {
        self.world.err(&format!("• {line}"));
    }
}
