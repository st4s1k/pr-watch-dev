use super::runner::{
    BuildFetch, BuildOps, BundleFail, CreateRelease, CutConfig, CutEnv, EditRelease, GitRead,
    GitWrite, GithubOps, RepoTarget, ScanResult,
};
use super::{ChangelogCut, ReleaseCutError};
use crate::cmds::githubrelease::{upload_assets_with_sleep, GithubRelease, ReleaseView, Repo};
use crate::cmds::releasebuild::{self, Order, Outcome, Purpose};
use crate::cmds::tools_folder;
use crate::github::Github;
use crate::program::Program;
use crate::signals::Signals;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const POLL_INTERVAL: Duration = Duration::from_millis(25);
const DEFAULT_WAIT_SECS: u64 = 60;

pub struct RealCutWorld {
    cwd: PathBuf,
    gh: Github,
    config: CutConfig,
    upstream_env: Option<String>,
    dist_seq: u32,
}

impl RealCutWorld {
    pub fn from_env() -> Self {
        let start_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let cwd = Self::repo_toplevel(&start_dir).unwrap_or(start_dir);
        let local_remotes_only =
            std::env::var("PR_WATCH_LOCAL_REMOTES_ONLY").ok().as_deref() == Some("1");
        let github_host_override = std::env::var("PRW_GITHUB_HOST")
            .ok()
            .filter(|v| !v.is_empty());
        let cargo = Program::cargo_of_env();
        let release_tests = std::env::var("RELEASE_TESTS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "\"{}\" nextest run && \"{}\" test --doc",
                    cargo.display(),
                    cargo.display()
                )
            });
        let release_wait_secs = std::env::var("RELEASE_WAIT")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_WAIT_SECS);
        let prw_dev_display = std::env::var("PRW_DEV")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|p| p.display().to_string())
            })
            .unwrap_or_else(|| "prw-dev".to_string());
        Self {
            cwd,
            gh: Github::new(),
            config: CutConfig {
                local_remotes_only,
                github_host_override,
                release_tests,
                release_wait_secs,
                prw_dev_display,
            },
            upstream_env: None,
            dist_seq: 0,
        }
    }

    fn repo_toplevel(dir: &Path) -> Option<PathBuf> {
        let out = Command::new("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    fn git_output(&self, args: &[&str]) -> Result<Output, ReleaseCutError> {
        Command::new("git")
            .args(args)
            .current_dir(&self.cwd)
            .output()
            .map_err(|why| ReleaseCutError::Failed(format!("git {}: {why}", args.join(" "))))
    }

    fn git_stdout(&self, args: &[&str]) -> Result<String, ReleaseCutError> {
        let out = self.git_output(args)?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(ReleaseCutError::Failed(if stderr.is_empty() {
                format!("git {} failed", args.join(" "))
            } else {
                stderr
            }));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_string())
    }

    fn is_executable(path: &Path) -> bool {
        fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
    }

    fn find_on_path(name: &str) -> Option<PathBuf> {
        let path_var = std::env::var_os("PATH")?;
        std::env::split_paths(&path_var)
            .map(|dir| dir.join(name))
            .find(|candidate| Self::is_executable(candidate))
    }

    fn resolve_target(&self, target: &RepoTarget) -> Result<Repo, ReleaseCutError> {
        if let Some(slug) = &target.slug {
            return Ok(Repo {
                host: target.host.clone(),
                slug: slug.clone(),
            });
        }
        if let Ok(slug) = std::env::var("PRW_GITHUB_REPO") {
            let trimmed = slug.trim();
            if !trimmed.is_empty() {
                return Ok(Repo {
                    host: target.host.clone(),
                    slug: trimmed.to_string(),
                });
            }
        }
        if std::env::var("PRW_GITHUB_API").is_ok_and(|v| !v.trim().is_empty()) {
            return Ok(Repo {
                host: target.host.clone(),
                slug: "local/repo".to_string(),
            });
        }
        Repo::from_git(&self.cwd).map_err(|why| ReleaseCutError::Failed(why.to_string()))
    }

    fn wait_child(child: &mut Child) -> Result<std::process::ExitStatus, i32> {
        loop {
            if Signals::seen() != 0 {
                let sig = Signals::seen();
                if let Err(err) = child.kill() {
                    if err.kind() != std::io::ErrorKind::InvalidInput {
                        eprintln!("release-cut: could not kill child: {err}");
                    }
                }
                if let Err(err) = child.wait() {
                    eprintln!("release-cut: could not wait for killed child: {err}");
                }
                return Err(sig);
            }
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) => std::thread::sleep(POLL_INTERVAL),
                Err(_) => return Err(Signals::seen().max(1)),
            }
        }
    }

    fn last_lines(path: &Path, count: usize) -> String {
        let Ok(text) = fs::read_to_string(path) else {
            return String::new();
        };
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(count);
        lines[start..].join("\n")
    }

    fn resolve_prw_report(&self) -> Option<PathBuf> {
        let first = std::env::var_os("PRW")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || PathBuf::from("/Applications/PR Watch.app/Contents/Resources/pr-watch/bin/ticket-workflow"),
                PathBuf::from,
            );
        if Self::is_executable(&first) {
            return Some(first);
        }
        let local_tw = self.cwd.join("bin/ticket-workflow");
        if Self::is_executable(&local_tw) {
            return Some(local_tw);
        }
        let local_prw = self.cwd.join("bin/prw");
        Self::is_executable(&local_prw).then_some(local_prw)
    }
}

impl GitRead for RealCutWorld {
    fn status_porcelain(&mut self) -> Result<String, ReleaseCutError> {
        self.git_stdout(&["status", "--porcelain"])
    }

    fn upstream(&mut self) -> Result<String, ReleaseCutError> {
        self.git_stdout(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
            .map_err(|_| {
                ReleaseCutError::Failed(
                    "this branch has no upstream branch (git branch -u origin/main)".to_string(),
                )
            })
    }

    fn remote_url(&mut self, remote: &str) -> Result<String, ReleaseCutError> {
        self.git_stdout(&["remote", "get-url", remote])
    }

    fn rev_parse(&mut self, rev: &str) -> Result<String, ReleaseCutError> {
        self.git_stdout(&["rev-parse", rev])
    }

    fn is_ancestor(&mut self, ancestor: &str, descendant: &str) -> Result<bool, ReleaseCutError> {
        let out = self.git_output(&["merge-base", "--is-ancestor", ancestor, descendant])?;
        Ok(out.status.success())
    }

    fn remote_tags(&mut self, remote: &str) -> Vec<String> {
        let Ok(out) = self.git_output(&["ls-remote", "--tags", "--refs", remote, "refs/tags/v*"])
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| line.split_whitespace().nth(1))
            .filter_map(|refname| refname.strip_prefix("refs/tags/"))
            .map(String::from)
            .collect()
    }

    fn merged_tags(&mut self, upstream: &str) -> Vec<String> {
        let Ok(out) = self.git_output(&["tag", "--merged", upstream, "-l", "v*"]) else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect()
    }

    fn remote_has_tag(&mut self, remote: &str, tag: &str) -> bool {
        let refspec = format!("refs/tags/{tag}");
        self.git_output(&["ls-remote", "--exit-code", "--tags", remote, &refspec])
            .is_ok_and(|out| out.status.success())
    }

    fn diff_names(&mut self, from: &str, to: &str) -> Result<Vec<String>, ReleaseCutError> {
        let out = self.git_stdout(&["diff", "--name-only", from, to])?;
        Ok(out
            .lines()
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect())
    }
}

impl GitWrite for RealCutWorld {
    fn fetch_upstream_and_tags(
        &mut self,
        remote: &str,
        branch: &str,
        upstream: &str,
    ) -> Result<(), ReleaseCutError> {
        let branch_ref = format!("+refs/heads/{branch}:refs/remotes/{upstream}");
        let out = self.git_output(&[
            "fetch",
            "--quiet",
            "--no-tags",
            remote,
            &branch_ref,
            "+refs/tags/v*:refs/tags/v*",
        ])?;
        if out.status.success() {
            Ok(())
        } else {
            Err(ReleaseCutError::Failed(format!(
                "could not fetch {upstream}"
            )))
        }
    }

    fn fetch_branch(
        &mut self,
        remote: &str,
        branch: &str,
        upstream: &str,
    ) -> Result<(), ReleaseCutError> {
        let branch_ref = format!("+refs/heads/{branch}:refs/remotes/{upstream}");
        let out = self.git_output(&["fetch", "--quiet", "--no-tags", remote, &branch_ref])?;
        if out.status.success() {
            Ok(())
        } else {
            Err(ReleaseCutError::Failed(format!(
                "could not fetch {upstream}"
            )))
        }
    }

    fn merge_ff_only(&mut self, upstream: &str) -> Result<(), ReleaseCutError> {
        let out = self.git_output(&["merge", "--quiet", "--ff-only", upstream])?;
        if out.status.success() {
            Ok(())
        } else {
            Err(ReleaseCutError::Failed(format!(
                "could not fast-forward to {upstream}"
            )))
        }
    }

    fn add_and_commit(&mut self, paths: &[&str], message: &str) -> Result<(), ReleaseCutError> {
        let mut add_args = vec!["add", "--"];
        add_args.extend_from_slice(paths);
        let add = self.git_output(&add_args)?;
        if !add.status.success() {
            let stderr = String::from_utf8_lossy(&add.stderr).trim().to_string();
            return Err(ReleaseCutError::Failed(format!("git add failed: {stderr}")));
        }
        let commit = self.git_output(&["commit", "--quiet", "-m", message])?;
        if commit.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&commit.stderr).trim().to_string();
            Err(ReleaseCutError::Failed(format!(
                "git commit failed: {stderr}"
            )))
        }
    }

    fn delete_local_tag(&mut self, tag: &str) {
        if let Err(err) = self.git_output(&["tag", "-d", tag]) {
            eprintln!("release-cut: git tag -d {tag}: {err}");
        }
    }

    fn create_annotated_tag(&mut self, tag: &str, message: &str) -> Result<(), ReleaseCutError> {
        let out = self.git_output(&["tag", "-a", tag, "-m", message])?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(ReleaseCutError::Failed(format!("git tag failed: {stderr}")))
        }
    }

    fn push_atomic(
        &mut self,
        remote: &str,
        branch: &str,
        tag: &str,
    ) -> Result<(), ReleaseCutError> {
        let branch_ref = format!("HEAD:refs/heads/{branch}");
        let tag_ref = format!("refs/tags/{tag}");
        let out =
            self.git_output(&["push", "--quiet", "--atomic", remote, &branch_ref, &tag_ref])?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(ReleaseCutError::Failed(format!(
                "git push failed: {stderr}"
            )))
        }
    }

    fn reset_hard(&mut self, rev: &str) -> Result<(), ReleaseCutError> {
        let out = self.git_output(&["reset", "--quiet", "--hard", rev])?;
        if out.status.success() {
            Ok(())
        } else {
            Err(ReleaseCutError::Failed(format!(
                "git reset --hard {rev} failed"
            )))
        }
    }

    fn merge_no_edit(&mut self, rev: &str, message: &str) -> Result<(), ReleaseCutError> {
        let out = self.git_output(&["merge", "--quiet", "--no-edit", "-m", message, rev])?;
        if out.status.success() {
            Ok(())
        } else {
            Err(ReleaseCutError::Failed(format!("git merge {rev} failed")))
        }
    }

    fn abort_merge(&mut self) {
        if let Err(err) = self.git_output(&["merge", "--abort"]) {
            eprintln!("release-cut: git merge --abort: {err}");
        }
    }
}

impl GithubOps for RealCutWorld {
    fn auth(&mut self, host: &str) -> Result<(), ReleaseCutError> {
        GithubRelease::check_auth(&self.gh, host)
            .map_err(|why| ReleaseCutError::Failed(why.to_string()))
    }

    fn view(
        &mut self,
        target: &RepoTarget,
        tag: &str,
    ) -> Result<Option<ReleaseView>, ReleaseCutError> {
        let repo = self.resolve_target(target)?;
        GithubRelease::inspect_optional(&self.gh, &repo, tag)
            .map_err(|why| ReleaseCutError::Failed(why.to_string()))
    }

    fn create(&mut self, target: &RepoTarget, req: &CreateRelease) -> Result<(), ReleaseCutError> {
        let repo = self.resolve_target(target)?;
        GithubRelease::create_release(
            &self.gh,
            &repo,
            &req.tag,
            &req.title,
            &req.notes,
            req.draft,
            req.prerelease,
        )
        .map(|_| ())
        .map_err(|why| ReleaseCutError::Failed(why.to_string()))
    }

    fn upload(
        &mut self,
        target: &RepoTarget,
        tag: &str,
        files: &[PathBuf],
    ) -> Result<(), ReleaseCutError> {
        let repo = self.resolve_target(target)?;
        let paths: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        upload_assets_with_sleep(&self.gh, &repo, tag, true, &paths, std::thread::sleep)
            .map_err(|why| ReleaseCutError::Failed(why.to_string()))
    }

    fn edit(
        &mut self,
        target: &RepoTarget,
        tag: &str,
        patch: &EditRelease,
    ) -> Result<(), ReleaseCutError> {
        let repo = self.resolve_target(target)?;
        GithubRelease::edit_release(
            &self.gh,
            &repo,
            tag,
            patch.draft,
            patch.prerelease,
            patch.latest,
        )
        .map_err(|why| ReleaseCutError::Failed(why.to_string()))
    }

    fn reachable(&mut self, remote: &str) -> bool {
        if let Ok(probe) = std::env::var("RELEASE_REACH") {
            if !probe.is_empty() {
                return Command::new("bash")
                    .args(["-c", &probe, remote])
                    .current_dir(&self.cwd)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
            }
        }
        self.git_output(&["ls-remote", "--quiet", remote, "HEAD"])
            .is_ok_and(|out| out.status.success())
    }
}

impl BuildOps for RealCutWorld {
    fn has_cargo(&mut self) -> bool {
        if let Some(cargo_env) = std::env::var_os("CARGO").filter(|v| !v.is_empty()) {
            if Self::is_executable(Path::new(&cargo_env)) {
                return true;
            }
        }
        Self::find_on_path("cargo").is_some() || Self::is_executable(&Program::cargo())
    }

    fn run_tests(&mut self, cmd: &str) -> Result<(), ReleaseCutError> {
        let mut child = Command::new("bash")
            .args(["-c", cmd])
            .current_dir(&self.cwd)
            .spawn()
            .map_err(|why| ReleaseCutError::Failed(format!("could not run tests: {why}")))?;
        match Self::wait_child(&mut child) {
            Ok(status) if status.success() => Ok(()),
            Ok(_) => Err(ReleaseCutError::Failed(
                "the tests failed: no release".to_string(),
            )),
            Err(sig) => Err(ReleaseCutError::Signalled(sig)),
        }
    }

    fn release_build(&mut self, version: &str, dist: &Path, others: bool) -> BuildFetch {
        let has_mock_api = std::env::var("PRW_GITHUB_API").is_ok_and(|v| !v.trim().is_empty());
        if self.config.local_remotes_only && !has_mock_api {
            return BuildFetch::Unsent(String::new());
        }
        let Some(tools) = tools_folder() else {
            return BuildFetch::Unsent(String::new());
        };
        let order = Order {
            version: version.to_string(),
            checkout: self.cwd.clone(),
            folder: dist.to_path_buf(),
            purpose: Purpose::Cut,
            others,
        };
        let outcome = releasebuild::run_order(&tools, &order);
        let sig = Signals::seen();
        if sig != 0 {
            return BuildFetch::Stopped(sig);
        }
        match outcome {
            Outcome::Fetched(line) => BuildFetch::Fetched(line),
            Outcome::Unsent(line) => BuildFetch::Unsent(line),
            Outcome::Failed(line) => BuildFetch::Failed(line),
        }
    }

    fn run_bundle(
        &mut self,
        dist: &Path,
        args: &[&str],
        log_name: &str,
        sign_key: Option<&str>,
    ) -> Result<(), BundleFail> {
        let log = dist.join(log_name);
        let log_file = File::create(&log).map_err(|why| BundleFail::Failed {
            log: log.clone(),
            tail: format!("could not create {}: {why}", log.display()),
        })?;
        let stderr_file = log_file.try_clone().map_err(|why| BundleFail::Failed {
            log: log.clone(),
            tail: format!("could not clone {}: {why}", log.display()),
        })?;
        let mut cmd = if let Some(bundle) = std::env::var_os("PRW_BUNDLE").filter(|v| !v.is_empty())
        {
            let mut c = Command::new(bundle);
            c.args(args);
            c
        } else {
            let cargo = Program::cargo_of_env();
            let mut c = Command::new(cargo);
            c.args(["run", "--release", "--locked", "-p", "prw-bundle", "--"])
                .args(args);
            c
        };
        cmd.current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(stderr_file));
        if let Some(upstream) = &self.upstream_env {
            cmd.env("PR_WATCH_UPSTREAM", upstream);
        }
        if let Some(key) = sign_key {
            cmd.env("PR_WATCH_UPDATE_SIGN_KEY", key);
        }
        let mut child = cmd.spawn().map_err(|why| BundleFail::Failed {
            log: log.clone(),
            tail: format!("could not start prw-bundle: {why}"),
        })?;
        match Self::wait_child(&mut child) {
            Ok(status) if status.success() => Ok(()),
            Ok(_) => Err(BundleFail::Failed {
                tail: Self::last_lines(&log, 5),
                log,
            }),
            Err(sig) => Err(BundleFail::Signalled(sig)),
        }
    }

    fn sign_key(&mut self) -> Option<String> {
        if let Ok(key) = std::env::var("PR_WATCH_UPDATE_SIGN_KEY") {
            if !key.is_empty() {
                return Some(key);
            }
        }
        let allow_keychain = !self.config.local_remotes_only
            || std::env::var("PR_WATCH_UPDATE_SIGN_KEYCHAIN")
                .ok()
                .as_deref()
                == Some("1");
        if !allow_keychain {
            return None;
        }
        let security = std::env::var("PRW_SECURITY_COMMAND")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "security".to_string());
        let service = std::env::var("PR_WATCH_UPDATE_SIGN_SERVICE")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "pr-watch-update-sign-key".to_string());
        let account = std::env::var("PR_WATCH_UPDATE_SIGN_ACCOUNT")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "release".to_string());
        let out = Command::new(security)
            .args([
                "find-generic-password",
                "-s",
                &service,
                "-a",
                &account,
                "-w",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let trimmed = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    fn scan(&mut self, dist: &Path, version: &str) -> ScanResult {
        let scan_path = std::env::var_os("RELEASE_SCAN")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                        .join(".pr-watch-dev/release-scan")
                },
                PathBuf::from,
            );
        if !Self::is_executable(&scan_path) {
            return ScanResult::Absent;
        }
        let mut files: Vec<PathBuf> = fs::read_dir(dist)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.contains(version))
            })
            .collect();
        files.sort();
        let out_file = dist.join(".scan.out");
        let Ok(stdout_file) = File::create(&out_file) else {
            return ScanResult::Stopped("could not create scan output file".to_string());
        };
        let Ok(stderr_file) = stdout_file.try_clone() else {
            return ScanResult::Stopped("could not clone scan output file".to_string());
        };
        let status = Command::new(&scan_path)
            .args(&files)
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file))
            .status();
        let last = Self::last_lines(&out_file, 1);
        if let Err(err) = fs::remove_file(&out_file) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "release-cut: could not remove {}: {err}",
                    out_file.display()
                );
            }
        }
        match status {
            Ok(s) if s.success() => ScanResult::Clean(last),
            Ok(_) => ScanResult::Stopped(last),
            Err(why) => ScanResult::Stopped(format!("could not run scan: {why}")),
        }
    }

    fn report(&mut self, version: &str, what: &str, detail: &str, log: Option<&Path>) {
        let Some(prw) = self.resolve_prw_report() else {
            return;
        };
        let full_detail = match log {
            Some(path) => format!("{detail} (log: {})", path.display()),
            None => detail.to_string(),
        };
        if let Err(err) = Command::new(&prw)
            .args([
                "report",
                &format!("Release {version}: {what}"),
                "--detail",
                &full_detail,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            eprintln!("release-cut: could not run {}: {err}", prw.display());
        }
    }
}

impl CutEnv for RealCutWorld {
    fn today(&self) -> String {
        jiff::Zoned::now().strftime("%Y-%m-%d").to_string()
    }

    fn signal_seen(&self) -> i32 {
        Signals::seen()
    }

    fn sleep(&mut self, secs: u64) {
        std::thread::sleep(Duration::from_secs(secs));
    }

    fn out(&mut self, line: &str) {
        if let Err(err) = writeln!(std::io::stdout(), "{line}") {
            if err.kind() != std::io::ErrorKind::BrokenPipe {
                eprintln!("release-cut: stdout write failed: {err}");
            }
        }
    }

    fn err(&mut self, line: &str) {
        if let Err(err) = writeln!(std::io::stderr(), "{line}") {
            if err.kind() != std::io::ErrorKind::BrokenPipe {
                eprintln!("release-cut: stderr write failed: {err}");
            }
        }
    }

    fn read_file(&self, path: &Path) -> Result<String, ReleaseCutError> {
        let full = self.cwd.join(path);
        fs::read_to_string(&full).map_err(|why| {
            ReleaseCutError::Failed(format!("could not read {}: {why}", path.display()))
        })
    }

    fn write_file(&mut self, path: &Path, text: &str) -> Result<(), ReleaseCutError> {
        let full = self.cwd.join(path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).map_err(|why| {
                ReleaseCutError::Failed(format!("could not create {}: {why}", parent.display()))
            })?;
        }
        fs::write(&full, text).map_err(|why| {
            ReleaseCutError::Failed(format!("could not write {}: {why}", path.display()))
        })
    }

    fn remove_file(&mut self, path: &Path) {
        let full = self.cwd.join(path);
        if let Err(err) = fs::remove_file(&full) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("release-cut: could not remove {}: {err}", full.display());
            }
        }
    }

    fn file_exists(&self, path: &Path) -> bool {
        self.cwd.join(path).is_file()
    }

    fn non_empty_file(&self, path: &Path) -> bool {
        ChangelogCut::non_empty_file(path)
    }

    fn make_dist(&mut self) -> Result<PathBuf, ReleaseCutError> {
        self.dist_seq += 1;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "pr-watch-dist-{}-{}-{nanos}",
            std::process::id(),
            self.dist_seq
        ));
        fs::create_dir_all(&dir).map_err(|why| {
            ReleaseCutError::Failed(format!("could not create {}: {why}", dir.display()))
        })?;
        Ok(dir)
    }

    fn remove_dist(&mut self, dir: &Path) {
        if let Err(err) = fs::remove_dir_all(dir) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("release-cut: could not remove {}: {err}", dir.display());
            }
        }
    }

    fn upload_files(
        &self,
        dist: &Path,
        version: &str,
        others: bool,
    ) -> Result<Vec<PathBuf>, ReleaseCutError> {
        if others {
            ChangelogCut::upload_files(dist, version)
        } else {
            ChangelogCut::upload_macos_files(dist, version)
        }
    }

    fn sha256_files(&self, dist: &Path, version: &str) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(dist)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.contains(version) && name.ends_with(".sha256"))
                    && ChangelogCut::non_empty_file(path)
            })
            .collect();
        files.sort();
        files
    }

    fn config(&self) -> &CutConfig {
        &self.config
    }

    fn set_upstream_env(&mut self, upstream: &str) {
        self.upstream_env = Some(upstream.to_string());
    }
}
