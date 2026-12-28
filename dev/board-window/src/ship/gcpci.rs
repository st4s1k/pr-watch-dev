use super::cargo::{Cargo, Checks};
use super::cicheck::{CiCheck, CiOutcome, RunCancelled};
use super::ciworld::RealCi;
use super::short;
use super::underway::{CiStart, CiUnderWay, NotStarted};
use super::world::Real;
use crate::cmds::devhome::DevHome;
use crate::control::start::STOPPED;
use crate::control::stop::StopAll;
use crate::gcp::auth::{SystemStore, TokenCache};
use crate::gcp::client::{
    stubs_setup_snippet, ComputeClient, GcpClient, ReqwestGceHttp, REMOTE_HEARTBEAT,
    REMOTE_REPO_APP, REMOTE_REPO_DEV, REMOTE_ROOT, REMOTE_STUBS_DIR, REMOTE_TARGET_DIR,
};
use crate::gcp::config::GcpVmConfig;
use crate::gcp::spend::SpendGuard;
use crate::gcp::ssh::{SshPaths, SshTransport, SystemSsh, SSH_USER};
use crate::gcp::state::{GcpVmState, VmStatus};
use crate::gcp::{GcpError, SystemClock};
use crate::githubrun::{COPY, DEV_COPY};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const START_POLL_TRIES: u32 = 36;
const START_POLL_SECS: u64 = 5;
const HOST_KEY_TRIES: u32 = 12;
pub const PROVISIONING_EXIT: i32 = 86;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoKind {
    App,
    Dev,
}

impl RepoKind {
    pub fn from_slug(slug: &str) -> Option<Self> {
        if slug == COPY {
            Some(Self::App)
        } else if slug == DEV_COPY {
            Some(Self::Dev)
        } else {
            None
        }
    }

    pub fn remote_repo(self) -> &'static str {
        match self {
            Self::App => REMOTE_REPO_APP,
            Self::Dev => REMOTE_REPO_DEV,
        }
    }
}

pub trait GcpCiEnv {
    fn state_dir(&self) -> &Path;
    fn log_path(&self, sha: &str) -> PathBuf;
    fn repo_kind(&self) -> Option<RepoKind>;
    fn tree_of(&self, sha: &str) -> Option<String>;
    fn changed_files(&self, sha: &str) -> Vec<String>;
    fn push_ssh(
        &self,
        ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), GcpError>;
    fn record_checked(&self, sha: &str, tree: &str) -> bool;
    fn say(&self, line: &str);
    fn sleep(&self, secs: u64);
    fn now(&self) -> i64;
    fn stopped(&self) -> bool;
}

pub struct GcpCi;

impl GcpCi {
    pub fn should_use(state_dir: &Path, now_secs: i64) -> bool {
        let Ok(cfg) = GcpVmConfig::load(state_dir) else {
            return false;
        };
        if !cfg.enabled || cfg.validate().is_err() {
            return false;
        }
        let Ok(state) = GcpVmState::load(state_dir) else {
            return false;
        };
        SpendGuard::check_budget(&state, &cfg, now_secs).is_ok()
    }

    pub fn check_script(kind: RepoKind, sha: &str, checks: &Checks) -> String {
        let short_sha = short(sha);
        let remote_repo = kind.remote_repo();
        let work_dir = format!("{REMOTE_ROOT}/work/{short_sha}");
        let mut steps: Vec<String> = vec![
            format!("touch {REMOTE_HEARTBEAT}"),
            format!("trap 'touch {REMOTE_HEARTBEAT}; rm -rf {work_dir}' EXIT"),
            format!("export PATH=\"$HOME/.cargo/bin:{REMOTE_STUBS_DIR}:$PATH\""),
            format!(
                "if ! cargo fmt --version >/dev/null 2>&1 || ! cargo clippy --version >/dev/null 2>&1 || ! cargo nextest --version >/dev/null 2>&1; then echo 'GCP VM toolchain still provisioning' >&2; exit {PROVISIONING_EXIT}; fi"
            ),
            stubs_setup_snippet(),
            format!("rm -rf {work_dir} && mkdir -p {work_dir}"),
            format!("git --git-dir={remote_repo} archive {sha} | tar -x -C {work_dir}"),
            format!("cd {work_dir}"),
            format!("export CARGO_TARGET_DIR={REMOTE_TARGET_DIR}"),
            "export CARGO_INCREMENTAL=0".to_string(),
            "export CARGO_BUILD_JOBS=8".to_string(),
            "export RUSTFLAGS=\"-C link-arg=-fuse-ld=lld\"".to_string(),
            "export TMPDIR=/dev/shm".to_string(),
            "export CC_x86_64_pc_windows_msvc=/usr/bin/true".to_string(),
            "export CXX_x86_64_pc_windows_msvc=/usr/bin/true".to_string(),
            format!("export AR_x86_64_pc_windows_msvc={REMOTE_STUBS_DIR}/ar"),
        ];
        match kind {
            RepoKind::App => {
                if checks.app {
                    steps.push("cargo fmt --check".to_string());
                    steps.push("cargo clippy --lib --bins -- -D warnings".to_string());
                    steps.push("cargo clippy --all-targets -- -D warnings -A clippy::unwrap_used -A clippy::expect_used".to_string());
                    steps.push(
                        "cargo clippy --target x86_64-pc-windows-msvc --lib --bins -- -D warnings"
                            .to_string(),
                    );
                    steps.push("cargo clippy --target x86_64-pc-windows-msvc --all-targets -- -D warnings -A clippy::unwrap_used -A clippy::expect_used".to_string());
                    steps.push(format!("touch {REMOTE_HEARTBEAT}"));
                    steps.push(
                        "cargo nextest run --profile ci --no-fail-fast -p codeguard".to_string(),
                    );
                    steps.push(format!("touch {REMOTE_HEARTBEAT}"));
                    steps.push("cargo nextest run --profile ci --no-fail-fast --workspace --exclude codeguard".to_string());
                } else {
                    steps.push(
                        "cargo nextest run --profile ci --no-fail-fast -p codeguard".to_string(),
                    );
                }
            }
            RepoKind::Dev => {
                steps.push(
                    "cargo fmt --manifest-path dev/board-window/Cargo.toml --check".to_string(),
                );
                steps.push("cargo clippy --manifest-path dev/board-window/Cargo.toml --all-targets -- -D warnings -A clippy::unwrap_used -A clippy::expect_used".to_string());
                steps.push(format!("touch {REMOTE_HEARTBEAT}"));
                steps.push(
                    "cargo nextest run --no-fail-fast --manifest-path dev/board-window/Cargo.toml"
                        .to_string(),
                );
                for dir in &checks.crates {
                    if *dir != "dev/board-window" {
                        steps.push(format!(
                            "cargo fmt --manifest-path {dir}/Cargo.toml --check"
                        ));
                        steps.push(format!("cargo clippy --manifest-path {dir}/Cargo.toml --all-targets -- -D warnings -A clippy::unwrap_used -A clippy::expect_used"));
                        steps.push(format!(
                            "cargo nextest run --no-fail-fast --manifest-path {dir}/Cargo.toml"
                        ));
                    }
                }
            }
        }
        format!("set -euo pipefail\n{}", steps.join("\n"))
    }

    pub fn ensure_ready(
        env: &dyn GcpCiEnv,
        client: &dyn GcpClient,
        ssh: &dyn SshTransport,
        stop: &dyn Fn() -> bool,
    ) -> Result<(GcpVmConfig, String), GcpError> {
        let cfg = GcpVmConfig::load(env.state_dir())?;
        if !cfg.enabled {
            return Err(GcpError::NotConfigured("GCP VM is disabled".to_string()));
        }
        cfg.validate()?;
        let mut state = GcpVmState::load(env.state_dir())?;
        let now = env.now();
        state.rollover_if_needed(now);
        if let Err(err) = SpendGuard::check_budget(&state, &cfg, now) {
            state.budget_reached = true;
            let _ = state.save(env.state_dir());
            return Err(err);
        }
        let paths = SshPaths::in_state(env.state_dir());
        let _ = ssh.ensure_keypair(&paths)?;

        let Some(mut info) = client.get(&cfg)? else {
            state.status = VmStatus::NotCreated;
            state.external_ip = None;
            let _ = state.save(env.state_dir());
            return Err(GcpError::NotConfigured("GCP VM is not created".to_string()));
        };
        if matches!(info.status, VmStatus::Stopped | VmStatus::Preempted) {
            client.start(&cfg)?;
            state.status = VmStatus::Starting;
            state.started_at_ts = Some(now);
            state.last_billed_ts = Some(now);
            state.last_active_ts = Some(now);
            let _ = state.save(env.state_dir());
            info.status = VmStatus::Starting;
            info.external_ip = None;
        }
        for _ in 0..START_POLL_TRIES {
            if info.status == VmStatus::Running {
                if let Some(ip) = info.external_ip.clone() {
                    pin_host_key(env, client, &cfg, &paths, &ip, &mut state)?;
                    state.status = VmStatus::Running;
                    state.external_ip = Some(ip.clone());
                    if state.started_at_ts.is_none() {
                        state.started_at_ts = Some(env.now());
                    }
                    if state.last_billed_ts.is_none() {
                        state.last_billed_ts = Some(env.now());
                    }
                    state.last_active_ts = Some(env.now());
                    state.last_error = None;
                    let _ = state.save(env.state_dir());
                    return Ok((cfg, ip));
                }
            }
            if stop() || env.stopped() {
                return Err(GcpError::Preempted(
                    "check cancelled while starting VM".to_string(),
                ));
            }
            env.sleep(START_POLL_SECS);
            info = client
                .get(&cfg)?
                .ok_or_else(|| GcpError::NotConfigured("GCP VM disappeared".to_string()))?;
            if info.status == VmStatus::Preempted {
                state.status = VmStatus::Preempted;
                state.external_ip = None;
                let _ = state.save(env.state_dir());
                return Err(GcpError::Preempted("GCP Spot VM was preempted".to_string()));
            }
        }
        Err(GcpError::Network(
            "GCP VM did not reach Running state with an IP in time".to_string(),
        ))
    }

    pub fn run_check(
        env: &dyn GcpCiEnv,
        client: &dyn GcpClient,
        ssh: &dyn SshTransport,
        sha: &str,
        stop: &dyn Fn() -> bool,
    ) -> CiOutcome {
        let Some(kind) = env.repo_kind() else {
            return CiOutcome::Unavailable("GCP VM only checks pr-watch commits".to_string());
        };
        let Some(tree) = env.tree_of(sha) else {
            return CiOutcome::Unavailable(format!("cannot read tree for {}", short(sha)));
        };
        let (cfg, ip) = match Self::ensure_ready(env, client, ssh, stop) {
            Ok(pair) => pair,
            Err(err) => return CiOutcome::Unavailable(err.to_string()),
        };
        let short_sha = short(sha);
        env.say(&format!("  {short_sha} runs Linux checks on GCP VM ({ip})"));
        let paths = SshPaths::in_state(env.state_dir());
        let ssh_cmd = SystemSsh::git_ssh_command(&paths);
        let remote_url = format!("ssh://{SSH_USER}@{ip}{}", kind.remote_repo());
        let branch = format!("check/{short_sha}");
        if let Err(err) = env.push_ssh(&ssh_cmd, &remote_url, sha, &branch) {
            return CiOutcome::Unavailable(format!("GCP VM git push failed: {err}"));
        }

        let files = env.changed_files(sha);
        let checks = Checks::of(&files);
        let script = Self::check_script(kind, sha, &checks);
        let start_ts = env.now();
        let output = match ssh.exec(&paths, &ip, &script) {
            Ok(out) => out,
            Err(err) => {
                record_elapsed_and_status(env, client, &cfg, start_ts, true);
                return CiOutcome::Unavailable(err.to_string());
            }
        };
        let end_ts = env.now();
        let preempted = output.status == 255
            || (output.status != 0
                && client.get(&cfg).ok().flatten().is_some_and(|info| {
                    matches!(info.status, VmStatus::Preempted | VmStatus::Stopped)
                }));
        record_elapsed_and_status(env, client, &cfg, end_ts.max(start_ts), preempted);
        if preempted {
            return CiOutcome::Unavailable(
                "GCP Spot VM was preempted or disconnected mid-check".to_string(),
            );
        }
        if output.status == PROVISIONING_EXIT {
            return CiOutcome::Unavailable("GCP VM toolchain is still provisioning".to_string());
        }

        let mut combined = String::new();
        combined.push_str(&output.stdout);
        if !output.stderr.is_empty() {
            if !combined.is_empty() && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(&output.stderr);
        }
        let log_path = env.log_path(sha);
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&log_path, &combined);

        if output.status == 0 {
            let _ = env.record_checked(sha, &tree);
            return CiOutcome::Green { tree };
        }
        let mut bad = Cargo::failed_tests(&combined);
        if bad.is_empty() {
            bad.push("linux-check".to_string());
        }
        CiOutcome::Red {
            bad,
            log: log_path.display().to_string(),
        }
    }

    pub fn start_on_real<'a>(
        real: &'a Real,
        sha: &str,
        stop: &dyn Fn() -> bool,
    ) -> Option<CiStart<'a>> {
        let state_dir = DevHome::of(&real.q.tools).join("state");
        let now = jiff::Timestamp::now().as_second();
        if !Self::should_use(&state_dir, now) {
            return None;
        }
        let url = real.out(&["remote", "get-url", "origin"]);
        let slug = RealCi::repo_slug(&url)?;
        let kind = RepoKind::from_slug(&slug)?;
        if stop() {
            return Some(Err(NotStarted::Cancelled));
        }
        Some(Ok(Box::new(GcpUnderWay {
            real,
            state_dir,
            kind,
            sha: sha.to_string(),
        })))
    }
}

fn pin_host_key(
    env: &dyn GcpCiEnv,
    client: &dyn GcpClient,
    cfg: &GcpVmConfig,
    paths: &SshPaths,
    ip: &str,
    state: &mut GcpVmState,
) -> Result<(), GcpError> {
    if let Some(existing) = state.host_key.as_deref() {
        let needs_write = fs::read_to_string(&paths.known_hosts)
            .map_or(true, |body| !body.contains(ip) || !body.contains(existing));
        if needs_write {
            SystemSsh::write_known_hosts(&paths.known_hosts, ip, existing)?;
        }
        return Ok(());
    }
    for _ in 0..HOST_KEY_TRIES {
        if let Ok(serial) = client.serial_port_1(cfg) {
            if let Some(key) = SystemSsh::parse_ed25519_host_key(&serial) {
                SystemSsh::write_known_hosts(&paths.known_hosts, ip, &key)?;
                state.host_key = Some(key);
                return Ok(());
            }
        }
        env.sleep(START_POLL_SECS);
    }
    Err(GcpError::Ssh(
        "could not read VM Ed25519 host key from serial port 1".to_string(),
    ))
}

fn record_elapsed_and_status(
    env: &dyn GcpCiEnv,
    client: &dyn GcpClient,
    cfg: &GcpVmConfig,
    now: i64,
    disconnected: bool,
) {
    if let Ok(mut state) = GcpVmState::load(env.state_dir()) {
        if let Some(billed) = state.last_billed_ts.or(state.started_at_ts) {
            if now > billed {
                let delta = u64::try_from(now - billed).unwrap_or(0);
                SpendGuard::add_elapsed(&mut state, delta, cfg, now);
            }
        }
        state.last_billed_ts = Some(now);
        state.touch_active(now);
        if disconnected {
            if let Ok(Some(info)) = client.get(cfg) {
                state.status = info.status;
                if info.status != VmStatus::Running {
                    state.external_ip = None;
                    state.started_at_ts = None;
                    state.last_billed_ts = None;
                }
            }
        }
        let _ = state.save(env.state_dir());
    }
}

struct RealGcpCiEnv<'a> {
    real: &'a Real,
    state_dir: PathBuf,
    kind: RepoKind,
}

impl GcpCiEnv for RealGcpCiEnv<'_> {
    fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    fn log_path(&self, sha: &str) -> PathBuf {
        DevHome::of(&self.real.q.tools)
            .join("sessions")
            .join(format!("ci-{}.log", short(sha)))
    }

    fn repo_kind(&self) -> Option<RepoKind> {
        Some(self.kind)
    }

    fn tree_of(&self, sha: &str) -> Option<String> {
        let tree = self.real.out(&["rev-parse", &format!("{sha}^{{tree}}")]);
        (!tree.is_empty()).then_some(tree)
    }

    fn changed_files(&self, sha: &str) -> Vec<String> {
        let out = self.real.out(&["diff", "--name-only", "origin/main", sha]);
        out.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect()
    }

    fn push_ssh(
        &self,
        ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), GcpError> {
        let refspec = format!("{sha}:refs/heads/{branch}");
        let out = Command::new("git")
            .current_dir(&self.real.q.branch.repo)
            .env("GIT_SSH_COMMAND", ssh_cmd)
            .args(["push", "-q", "--force", remote_url, &refspec])
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(GcpError::Ssh(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ))
        }
    }

    fn record_checked(&self, sha: &str, tree: &str) -> bool {
        use super::cicheck::CiWorld as _;
        RealCi::from(self.real, sha).record_checked(sha, tree)
    }

    fn say(&self, line: &str) {
        use super::release::ShipRelease as _;
        self.real.say(line);
    }

    fn sleep(&self, secs: u64) {
        std::thread::sleep(Duration::from_secs(secs));
    }

    fn now(&self) -> i64 {
        jiff::Timestamp::now().as_second()
    }

    fn stopped(&self) -> bool {
        StopAll::stops_now(&fs::read_to_string(self.real.state(STOPPED)).unwrap_or_default())
    }
}

struct GcpUnderWay<'a> {
    real: &'a Real,
    state_dir: PathBuf,
    kind: RepoKind,
    sha: String,
}

impl CiUnderWay for GcpUnderWay<'_> {
    fn finish(self: Box<Self>, stop: &dyn Fn() -> bool) -> Result<CiOutcome, RunCancelled> {
        if stop() {
            return Err(RunCancelled);
        }
        let env = RealGcpCiEnv {
            real: self.real,
            state_dir: self.state_dir.clone(),
            kind: self.kind,
        };
        let outcome = match (ReqwestGceHttp::new(), ReqwestGceHttp::new()) {
            (Ok(auth_http), Ok(gce_http)) => {
                let tokens = TokenCache::new(SystemStore, auth_http, SystemClock);
                let client = ComputeClient::new(gce_http, tokens);
                GcpCi::run_check(&env, &client, &SystemSsh, &self.sha, stop)
            }
            (Err(err), _) | (_, Err(err)) => CiOutcome::Unavailable(err.to_string()),
        };
        if let CiOutcome::Unavailable(why) = outcome {
            env.say(&format!(
                "  GCP VM unavailable ({why}); falling back to GitHub Linux CI"
            ));
            if RealCi::has_github_origin(self.real) {
                let fallback = CiCheck::start(
                    Box::new(RealCi::from(self.real, &self.sha)),
                    &self.sha,
                    stop,
                );
                return CiCheck::finished(fallback, stop);
            }
            return Ok(CiOutcome::Unavailable(why));
        }
        Ok(outcome)
    }

    fn cancel(self: Box<Self>) {}
}
