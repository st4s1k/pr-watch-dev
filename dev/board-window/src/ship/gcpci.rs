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
    checkout_snippet, stubs_setup_snippet, ComputeClient, GcpClient, ReqwestGceHttp,
    REMOTE_HEARTBEAT, REMOTE_REPO_APP, REMOTE_REPO_DEV, REMOTE_ROOT, REMOTE_STUBS_DIR,
    REMOTE_TARGET_APP, REMOTE_TARGET_DEV, REMOTE_TARGET_SLOT, REMOTE_TARGET_TB,
};
use crate::gcp::config::GcpVmConfig;
use crate::gcp::spend::SpendGuard;
use crate::gcp::ssh::{SshPaths, SshTransport, SystemSsh, SSH_USER};
use crate::gcp::state::{GcpVmState, VmStatus};
use crate::gcp::{GcpError, SystemClock};
use crate::githubrun::{COPY, DEV_COPY};
use crate::program::Program;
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
    fn app_sibling_sha(&self) -> Result<String, GcpError>;
    fn push_app_sibling_ssh(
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

    pub fn sibling_app_repo(tools: &Path) -> Result<PathBuf, GcpError> {
        Program::shared_app_repo(tools)
            .ok_or_else(|| GcpError::NotConfigured("sibling pr-watch repo not found".to_string()))
    }

    pub fn resolve_app_sha(repo: &Path) -> Result<String, GcpError> {
        for rev in ["origin/main", "HEAD"] {
            let out = Command::new("git")
                .current_dir(repo)
                .args(["rev-parse", "--verify", "--quiet", rev])
                .output()?;
            if out.status.success() {
                let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !sha.is_empty() {
                    return Ok(sha);
                }
            }
        }
        Err(GcpError::Ssh(format!(
            "cannot resolve origin/main or HEAD in {}",
            repo.display()
        )))
    }

    pub fn checkout_workspace(
        kind: RepoKind,
        run_dir: &str,
        sha: &str,
        app_sha: Option<&str>,
    ) -> Vec<String> {
        match kind {
            RepoKind::App => vec![
                format!("rm -rf {run_dir} && mkdir -p {REMOTE_ROOT}/work {REMOTE_TARGET_APP}"),
                checkout_snippet(REMOTE_REPO_APP, run_dir, sha),
                format!("cd {run_dir}"),
                format!("ln -sfn {REMOTE_TARGET_APP} target"),
            ],
            RepoKind::Dev => {
                let sibling_sha = app_sha.unwrap_or("HEAD");
                let dev_dir = format!("{run_dir}/pr-watch-dev");
                let app_dir = format!("{run_dir}/pr-watch");
                vec![
                    format!(
                        "rm -rf {run_dir} && mkdir -p {run_dir} {REMOTE_TARGET_APP} {REMOTE_TARGET_DEV} {REMOTE_TARGET_SLOT} {REMOTE_TARGET_TB}"
                    ),
                    checkout_snippet(REMOTE_REPO_DEV, &dev_dir, sha),
                    checkout_snippet(REMOTE_REPO_APP, &app_dir, sibling_sha),
                    format!("cd {dev_dir}"),
                    format!("ln -sfn {REMOTE_TARGET_APP} ../pr-watch/target"),
                    format!("ln -sfn {REMOTE_TARGET_DEV} dev/board-window/target"),
                    format!("ln -sfn {REMOTE_TARGET_SLOT} dev/cargo-slot/target"),
                    format!("ln -sfn {REMOTE_TARGET_TB} dev/ticketboard/crates/ticketboard/target"),
                ]
            }
        }
    }

    pub fn release_dir(kind: RepoKind, run_dir: &str) -> String {
        match kind {
            RepoKind::App => run_dir.to_string(),
            RepoKind::Dev => format!("{run_dir}/pr-watch"),
        }
    }

    pub fn toolchain_ready_snippet(kind: RepoKind) -> String {
        let windows_target = if kind == RepoKind::App {
            " || ! rustup target list --installed 2>/dev/null | grep -qx x86_64-pc-windows-msvc"
        } else {
            ""
        };
        format!(
            "if ! cargo fmt --version >/dev/null 2>&1 || ! cargo clippy --version >/dev/null 2>&1 || ! cargo nextest --version >/dev/null 2>&1 || ! command -v lld >/dev/null 2>&1{windows_target}; then echo 'GCP VM toolchain still provisioning' >&2; exit {PROVISIONING_EXIT}; fi"
        )
    }

    pub fn is_toolchain_error(output: &str) -> bool {
        output.contains("is not installed for the toolchain")
            || output.contains("linker `lld` not found")
            || output.contains("can't find crate for `core`")
    }

    pub fn check_script(
        kind: RepoKind,
        sha: &str,
        app_sha: Option<&str>,
        checks: &Checks,
    ) -> String {
        let short_sha = short(sha);
        let run_dir = format!("{REMOTE_ROOT}/work/{short_sha}");
        let release_dir = Self::release_dir(kind, &run_dir);
        let mut steps: Vec<String> = vec![
            format!("touch {REMOTE_HEARTBEAT}"),
            format!("trap 'touch {REMOTE_HEARTBEAT}; rm -rf {run_dir}' EXIT"),
            format!("export PATH=\"$HOME/.cargo/bin:$PATH:{REMOTE_STUBS_DIR}\""),
            Self::toolchain_ready_snippet(kind),
            format!(
                "if ! command -v gdb >/dev/null 2>&1 && ! command -v eu-stack >/dev/null 2>&1; then \
                 if sudo -n true >/dev/null 2>&1; then \
                 (sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get update -o Acquire::Retries=3 && sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get install -y --no-install-recommends gdb) || true; \
                 fi; \
                 if ! command -v gdb >/dev/null 2>&1 && ! command -v eu-stack >/dev/null 2>&1; then echo 'GCP VM missing gdb/eu-stack' >&2; exit {PROVISIONING_EXIT}; fi; \
                 fi"
            ),
            format!(
                "if command -v dpkg >/dev/null 2>&1 && dpkg --compare-versions \"$(git --version | awk '{{print $3}}')\" lt 2.44; then \
                 if sudo -n true >/dev/null 2>&1; then \
                 (sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get update -o Acquire::Retries=3 && sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get install -y --no-install-recommends software-properties-common && sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 add-apt-repository -y ppa:git-core/ppa && sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get update -o Acquire::Retries=3 && sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get install -y --no-install-recommends git) || true; \
                 fi; \
                 if dpkg --compare-versions \"$(git --version | awk '{{print $3}}')\" lt 2.44; then echo 'GCP VM git older than 2.44' >&2; exit {PROVISIONING_EXIT}; fi; \
                 fi"
            ),
            stubs_setup_snippet(),
        ];
        steps.extend(Self::checkout_workspace(kind, &run_dir, sha, app_sha));
        steps.extend([
            format!("export PRW_RELEASE_DIR={release_dir}"),
            "export CARGO_INCREMENTAL=0".to_string(),
            "export CARGO_BUILD_JOBS=8".to_string(),
            "export RUSTFLAGS=\"-C link-arg=-fuse-ld=lld\"".to_string(),
            "export TMPDIR=/dev/shm".to_string(),
            "export CC_x86_64_pc_windows_msvc=/usr/bin/true".to_string(),
            "export CXX_x86_64_pc_windows_msvc=/usr/bin/true".to_string(),
            format!("export AR_x86_64_pc_windows_msvc={REMOTE_STUBS_DIR}/win-ar"),
        ]);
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
                    "cargo fmt --manifest-path dev/board-window/Cargo.toml --all --check"
                        .to_string(),
                );
                steps.push(
                    "cargo clippy --manifest-path dev/board-window/Cargo.toml --lib --bins -- -D warnings"
                        .to_string(),
                );
                steps.push("cargo clippy --manifest-path dev/board-window/Cargo.toml --all-targets -- -D warnings -A clippy::unwrap_used -A clippy::expect_used".to_string());
                steps.push(format!("touch {REMOTE_HEARTBEAT}"));
                steps.push(
                    "cargo build --manifest-path ../pr-watch/Cargo.toml -p prw-host --bin pr-watch-session"
                        .to_string(),
                );
                steps.push("mkdir -p \"$HOME/.pr-watch-dev/bin\"".to_string());
                steps.push(
                    "install -m 755 ../pr-watch/target/debug/pr-watch-session \"$HOME/.pr-watch-dev/bin/pr-watch-session\""
                        .to_string(),
                );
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
                        steps.push(format!(
                            "cargo clippy --manifest-path {dir}/Cargo.toml --lib --bins -- -D warnings"
                        ));
                        steps.push(format!("cargo clippy --manifest-path {dir}/Cargo.toml --all-targets -- -D warnings -A clippy::unwrap_used -A clippy::expect_used"));
                        let prefix = if *dir == "dev/ticketboard/crates/ticketboard" {
                            "TZ=Etc/GMT-3 "
                        } else {
                            ""
                        };
                        steps.push(format!(
                            "{prefix}cargo nextest run --no-fail-fast --manifest-path {dir}/Cargo.toml"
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
            if let Err(save_err) = state.save(env.state_dir()) {
                eprintln!("gcpci: could not save state: {save_err}");
            }
            return Err(err);
        }
        let paths = SshPaths::in_state(env.state_dir());
        ssh.ensure_keypair(&paths)?;

        let Some(mut info) = client.get(&cfg)? else {
            state.status = VmStatus::NotCreated;
            state.external_ip = None;
            if let Err(save_err) = state.save(env.state_dir()) {
                eprintln!("gcpci: could not save state: {save_err}");
            }
            return Err(GcpError::NotConfigured("GCP VM is not created".to_string()));
        };
        if matches!(info.status, VmStatus::Stopped | VmStatus::Preempted) {
            client.start(&cfg)?;
            state.status = VmStatus::Starting;
            state.started_at_ts = Some(now);
            state.last_billed_ts = Some(now);
            state.last_active_ts = Some(now);
            if let Err(save_err) = state.save(env.state_dir()) {
                eprintln!("gcpci: could not save state: {save_err}");
            }
            info.status = VmStatus::Starting;
            info.external_ip = None;
        }
        for _ in 0..START_POLL_TRIES {
            if info.status == VmStatus::Running {
                if let Some(ip) = info.external_ip.clone() {
                    pin_host_key(env, client, &cfg, &paths, &ip, &mut state)?;
                    SystemSsh::wait_ready(ssh, &paths, &ip, &|secs| env.sleep(secs), &|| {
                        stop() || env.stopped()
                    })?;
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
                    if let Err(save_err) = state.save(env.state_dir()) {
                        eprintln!("gcpci: could not save state: {save_err}");
                    }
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
                if let Err(save_err) = state.save(env.state_dir()) {
                    eprintln!("gcpci: could not save state: {save_err}");
                }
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
        let app_sha = if kind == RepoKind::Dev {
            let sibling_sha = match env.app_sibling_sha() {
                Ok(sibling_sha) => sibling_sha,
                Err(err) => {
                    return CiOutcome::Unavailable(format!(
                        "GCP VM sibling pr-watch sha unavailable: {err}"
                    ));
                }
            };
            let app_remote_url = format!("ssh://{SSH_USER}@{ip}{REMOTE_REPO_APP}");
            let app_branch = format!("check/{}", short(&sibling_sha));
            if let Err(err) =
                env.push_app_sibling_ssh(&ssh_cmd, &app_remote_url, &sibling_sha, &app_branch)
            {
                return CiOutcome::Unavailable(format!(
                    "GCP VM sibling pr-watch push failed: {err}"
                ));
            }
            Some(sibling_sha)
        } else {
            None
        };

        let files = env.changed_files(sha);
        let checks = Checks::of(&files);
        let script = Self::check_script(kind, sha, app_sha.as_deref(), &checks);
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
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("gcpci: could not create {}: {err}", parent.display());
            }
        }
        if let Err(err) = fs::write(&log_path, &combined) {
            eprintln!("gcpci: could not write {}: {err}", log_path.display());
        }

        if output.status == 0 {
            if !env.record_checked(sha, &tree) {
                eprintln!("gcpci: could not record checked ref for {}", short(sha));
            }
            return CiOutcome::Green { tree };
        }
        if Self::is_toolchain_error(&combined) {
            return CiOutcome::Unavailable("GCP VM toolchain is incomplete".to_string());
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
        if let Err(err) = state.save(env.state_dir()) {
            eprintln!("gcpci: could not save state: {err}");
        }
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
        SystemSsh::push_git_ref(&self.real.q.branch.repo, ssh_cmd, remote_url, sha, branch)
    }

    fn app_sibling_sha(&self) -> Result<String, GcpError> {
        let repo = GcpCi::sibling_app_repo(&self.real.q.tools)?;
        GcpCi::resolve_app_sha(&repo)
    }

    fn push_app_sibling_ssh(
        &self,
        ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), GcpError> {
        let repo = GcpCi::sibling_app_repo(&self.real.q.tools)?;
        SystemSsh::push_git_ref(&repo, ssh_cmd, remote_url, sha, branch)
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
