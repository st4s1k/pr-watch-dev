use crate::cmds::devhome::DevHome;
use crate::gcp::auth::{SystemStore, TokenCache};
use crate::gcp::client::{
    stubs_setup_snippet, ComputeClient, GcpClient, ReqwestGceHttp, REMOTE_HEARTBEAT,
    REMOTE_REPO_APP, REMOTE_ROOT, REMOTE_STUBS_DIR,
};
use crate::gcp::config::GcpVmConfig;
use crate::gcp::spend::SpendGuard;
use crate::gcp::ssh::{SshOutput, SshPaths, SshTransport, SystemSsh, SSH_USER};
use crate::gcp::state::{GcpVmState, VmStatus};
use crate::gcp::{GcpError, SystemClock};
use crate::program::Program;
use crate::ship::ciworld::RealCi;
use crate::ship::gcpci::{GcpCi, RepoKind, PROVISIONING_EXIT};
use crate::ship::short;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const ARGS: &str = "<cargo args...>";
pub const HELP: &str = "run cargo check, test, or nextest on the warm GCP Spot Linux VM over SSH, falling back transparently to local cargo when the VM is disabled, unreachable, preempted, or over budget.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoOutcome {
    pub code: i32,
    pub used_remote: bool,
    pub stdout: String,
    pub stderr: String,
}

pub trait RemoteCargoWorld {
    fn state_dir(&self) -> &Path;
    fn repo_kind(&self) -> Option<RepoKind>;
    fn head_sha(&self) -> Result<String, GcpError>;
    fn dirty_patch(&self) -> Result<Vec<u8>, GcpError>;
    fn push_head(&self, ssh_cmd: &str, remote_url: &str, sha: &str) -> Result<(), GcpError>;
    fn app_sibling_sha(&self) -> Result<String, GcpError>;
    fn push_app_sibling(&self, ssh_cmd: &str, remote_url: &str, sha: &str) -> Result<(), GcpError>;
    fn run_local_cargo(&self, args: &[String]) -> CargoOutcome;
    fn now(&self) -> i64;
    fn sleep(&self, secs: u64);
}

pub struct RemoteCargo;

impl RemoteCargo {
    pub fn remote_script(
        kind: RepoKind,
        sha: &str,
        app_sha: Option<&str>,
        args: &[String],
        has_patch: bool,
    ) -> String {
        let short_sha = short(sha);
        let run_dir = format!("{REMOTE_ROOT}/work/rc-{short_sha}");
        let quoted_args = args
            .iter()
            .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        let apply_patch = if has_patch {
            "git apply --allow-empty -"
        } else {
            "true"
        };
        let stubs = stubs_setup_snippet();
        let toolchain_ready = GcpCi::toolchain_ready_snippet(kind);
        let checkout = GcpCi::checkout_workspace(kind, &run_dir, sha, app_sha).join("\n");
        let release_dir = GcpCi::release_dir(kind, &run_dir);
        format!(
            "set -euo pipefail\n\
             touch {REMOTE_HEARTBEAT}\n\
             trap 'touch {REMOTE_HEARTBEAT}; rm -rf {run_dir}' EXIT\n\
             export PATH=\"$HOME/.cargo/bin:$PATH:{REMOTE_STUBS_DIR}\"\n\
             {toolchain_ready}\n\
             {stubs}\n\
             {checkout}\n\
             {apply_patch}\n\
             export PRW_RELEASE_DIR={release_dir}\n\
             export CARGO_INCREMENTAL=0\n\
             export RUSTFLAGS=\"-C link-arg=-fuse-ld=lld\"\n\
             export TMPDIR=/dev/shm\n\
             export CC_x86_64_pc_windows_msvc=/usr/bin/true\n\
             export CXX_x86_64_pc_windows_msvc=/usr/bin/true\n\
             export AR_x86_64_pc_windows_msvc={REMOTE_STUBS_DIR}/win-ar\n\
             cargo {quoted_args}"
        )
    }

    pub fn run(
        world: &dyn RemoteCargoWorld,
        client: &dyn GcpClient,
        ssh: &dyn SshTransport,
        args: &[String],
    ) -> CargoOutcome {
        match Self::try_remote(world, client, ssh, args) {
            Ok(out) => out,
            Err(_) => world.run_local_cargo(args),
        }
    }

    fn try_remote(
        world: &dyn RemoteCargoWorld,
        client: &dyn GcpClient,
        ssh: &dyn SshTransport,
        args: &[String],
    ) -> Result<CargoOutcome, GcpError> {
        let kind = world
            .repo_kind()
            .ok_or_else(|| GcpError::NotConfigured("not pr-watch repo".to_string()))?;
        let cfg = GcpVmConfig::load(world.state_dir())?;
        if !cfg.enabled {
            return Err(GcpError::NotConfigured("GCP VM disabled".to_string()));
        }
        cfg.validate()?;
        let mut state = GcpVmState::load(world.state_dir())?;
        let now = world.now();
        state.rollover_if_needed(now);
        if let Err(err) = SpendGuard::check_budget(&state, &cfg, now) {
            state.budget_reached = true;
            if let Err(save_err) = state.save(world.state_dir()) {
                eprintln!("remote-cargo: could not save state: {save_err}");
            }
            return Err(err);
        }

        let paths = SshPaths::in_state(world.state_dir());
        ssh.ensure_keypair(&paths)?;

        let ip = ensure_running_ip(world, client, ssh, &cfg, &paths, &mut state)?;
        let sha = world.head_sha()?;
        let patch = world.dirty_patch()?;
        let ssh_cmd = SystemSsh::git_ssh_command(&paths);
        let remote_url = format!("ssh://{SSH_USER}@{ip}{}", kind.remote_repo());
        world.push_head(&ssh_cmd, &remote_url, &sha)?;
        let app_sha = if kind == RepoKind::Dev {
            let sibling_sha = world.app_sibling_sha()?;
            let app_remote_url = format!("ssh://{SSH_USER}@{ip}{REMOTE_REPO_APP}");
            world.push_app_sibling(&ssh_cmd, &app_remote_url, &sibling_sha)?;
            Some(sibling_sha)
        } else {
            None
        };

        let script = Self::remote_script(kind, &sha, app_sha.as_deref(), args, !patch.is_empty());
        let output: SshOutput = if patch.is_empty() {
            ssh.exec(&paths, &ip, &script)?
        } else {
            ssh.exec_with_stdin(&paths, &ip, &script, &patch)?
        };
        let end_ts = world.now();
        if let Some(billed) = state.last_billed_ts.or(state.started_at_ts) {
            if end_ts > billed {
                SpendGuard::add_elapsed(
                    &mut state,
                    u64::try_from(end_ts - billed).unwrap_or(0),
                    &cfg,
                    end_ts,
                );
            }
        }
        state.last_billed_ts = Some(end_ts);
        state.touch_active(end_ts);
        if let Err(err) = state.save(world.state_dir()) {
            eprintln!("remote-cargo: could not save state: {err}");
        }

        if output.status == 255 {
            return Err(GcpError::Ssh("SSH transport dropped".to_string()));
        }
        if output.status == PROVISIONING_EXIT {
            return Err(GcpError::Network(
                "GCP VM toolchain is still provisioning".to_string(),
            ));
        }
        if output.status != 0 {
            if let Ok(Some(info)) = client.get(&cfg) {
                if matches!(info.status, VmStatus::Preempted | VmStatus::Stopped) {
                    state.status = info.status;
                    state.external_ip = None;
                    if let Err(err) = state.save(world.state_dir()) {
                        eprintln!("remote-cargo: could not save state: {err}");
                    }
                    return Err(GcpError::Preempted("VM preempted mid-cargo".to_string()));
                }
            }
        }
        Ok(CargoOutcome {
            code: output.status,
            used_remote: true,
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

fn ensure_running_ip(
    world: &dyn RemoteCargoWorld,
    client: &dyn GcpClient,
    ssh: &dyn SshTransport,
    cfg: &GcpVmConfig,
    paths: &SshPaths,
    state: &mut GcpVmState,
) -> Result<String, GcpError> {
    let Some(mut info) = client.get(cfg)? else {
        return Err(GcpError::NotConfigured("VM not created".to_string()));
    };
    if matches!(info.status, VmStatus::Stopped | VmStatus::Preempted) {
        client.start(cfg)?;
        state.status = VmStatus::Starting;
        state.started_at_ts = Some(world.now());
        state.last_billed_ts = Some(world.now());
        if let Err(err) = state.save(world.state_dir()) {
            eprintln!("remote-cargo: could not save state: {err}");
        }
        info.status = VmStatus::Starting;
        info.external_ip = None;
    }
    for _ in 0..24 {
        if info.status == VmStatus::Running {
            if let Some(ip) = info.external_ip.clone() {
                if state.host_key.is_none() {
                    if let Ok(serial) = client.serial_port_1(cfg) {
                        if let Some(key) = SystemSsh::parse_ed25519_host_key(&serial) {
                            SystemSsh::write_known_hosts(&paths.known_hosts, &ip, &key)?;
                            state.host_key = Some(key);
                        }
                    }
                } else if let Some(key) = state.host_key.as_deref() {
                    let needs = fs::read_to_string(&paths.known_hosts)
                        .map_or(true, |body| !body.contains(&ip));
                    if needs {
                        SystemSsh::write_known_hosts(&paths.known_hosts, &ip, key)?;
                    }
                }
                SystemSsh::wait_ready(ssh, paths, &ip, &|secs| world.sleep(secs), &|| false)?;
                state.status = VmStatus::Running;
                state.external_ip = Some(ip.clone());
                if let Err(err) = state.save(world.state_dir()) {
                    eprintln!("remote-cargo: could not save state: {err}");
                }
                return Ok(ip);
            }
        }
        world.sleep(5);
        info = client
            .get(cfg)?
            .ok_or_else(|| GcpError::NotConfigured("VM gone".to_string()))?;
    }
    Err(GcpError::Network("VM did not reach Running".to_string()))
}

struct RealRemoteCargoWorld {
    tools: PathBuf,
    state_dir: PathBuf,
    cwd: PathBuf,
}

impl RemoteCargoWorld for RealRemoteCargoWorld {
    fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    fn repo_kind(&self) -> Option<RepoKind> {
        let out = Command::new("git")
            .current_dir(&self.cwd)
            .args(["remote", "get-url", "origin"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let url = String::from_utf8_lossy(&out.stdout);
        let slug = RealCi::repo_slug(&url)?;
        RepoKind::from_slug(&slug)
    }

    fn head_sha(&self) -> Result<String, GcpError> {
        let out = Command::new("git")
            .current_dir(&self.cwd)
            .args(["rev-parse", "HEAD"])
            .output()?;
        if !out.status.success() {
            return Err(GcpError::Ssh("git rev-parse HEAD failed".to_string()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn dirty_patch(&self) -> Result<Vec<u8>, GcpError> {
        let out = Command::new("git")
            .current_dir(&self.cwd)
            .args(["diff", "HEAD"])
            .output()?;
        if !out.status.success() {
            return Err(GcpError::Ssh("git diff HEAD failed".to_string()));
        }
        Ok(out.stdout)
    }

    fn push_head(&self, ssh_cmd: &str, remote_url: &str, sha: &str) -> Result<(), GcpError> {
        let branch = format!("remote-cargo/{}", short(sha));
        SystemSsh::push_git_ref(&self.cwd, ssh_cmd, remote_url, sha, &branch)
    }

    fn app_sibling_sha(&self) -> Result<String, GcpError> {
        let repo = GcpCi::sibling_app_repo(&self.tools)?;
        GcpCi::resolve_app_sha(&repo)
    }

    fn push_app_sibling(&self, ssh_cmd: &str, remote_url: &str, sha: &str) -> Result<(), GcpError> {
        let repo = GcpCi::sibling_app_repo(&self.tools)?;
        let branch = format!("remote-cargo/{}", short(sha));
        SystemSsh::push_git_ref(&repo, ssh_cmd, remote_url, sha, &branch)
    }

    fn run_local_cargo(&self, args: &[String]) -> CargoOutcome {
        let status = Command::new(Program::cargo())
            .current_dir(&self.cwd)
            .args(args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status();
        let code = status.ok().and_then(|s| s.code()).unwrap_or(1);
        CargoOutcome {
            code,
            used_remote: false,
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    fn now(&self) -> i64 {
        jiff::Timestamp::now().as_second()
    }

    fn sleep(&self, secs: u64) {
        std::thread::sleep(std::time::Duration::from_secs(secs));
    }
}

pub fn main(tools: &Path, args: &[String]) -> i32 {
    if args.is_empty() {
        eprintln!("usage: prw-dev run remote-cargo {ARGS}");
        return 2;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| tools.to_path_buf());
    let world = RealRemoteCargoWorld {
        tools: tools.to_path_buf(),
        state_dir: DevHome::of(tools).join("state"),
        cwd,
    };
    let outcome = match (ReqwestGceHttp::new(), ReqwestGceHttp::new()) {
        (Ok(auth_http), Ok(gce_http)) => {
            let tokens = TokenCache::new(SystemStore, auth_http, SystemClock);
            let client = ComputeClient::new(gce_http, tokens);
            RemoteCargo::run(&world, &client, &SystemSsh, args)
        }
        _ => world.run_local_cargo(args),
    };
    if outcome.used_remote {
        if !outcome.stdout.is_empty() {
            print!("{}", outcome.stdout);
        }
        if !outcome.stderr.is_empty() {
            eprint!("{}", outcome.stderr);
        }
    }
    outcome.code
}
