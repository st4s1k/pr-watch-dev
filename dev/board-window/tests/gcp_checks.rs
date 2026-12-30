use prw_dev::cmds::remotecargo::{CargoOutcome, RemoteCargo, RemoteCargoWorld};
use prw_dev::gcp::client::{scrub_poisoned_static_libs_snippet, GcpClient, VmInfo};
use prw_dev::gcp::config::GcpVmConfig;
use prw_dev::gcp::ssh::{SshOutput, SshPaths, SshTransport};
use prw_dev::gcp::state::{GcpVmState, VmStatus};
use prw_dev::gcp::GcpError;
use prw_dev::ship::cicheck::CiOutcome;
use prw_dev::ship::gcpci::{GcpCi, GcpCiEnv, RepoKind};
use prw_dev::watchdog::gcpidle::{GcpIdle, GcpIdleWorld};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Mutex;

fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("gcp-checks-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct FakeGcpClient {
    vm: Mutex<Option<VmInfo>>,
    serial: String,
    starts: Mutex<usize>,
    stops: Mutex<usize>,
    fail_get: bool,
}

impl FakeGcpClient {
    fn running(ip: &str) -> Self {
        Self {
            vm: Mutex::new(Some(VmInfo {
                name: "prw-linux-check".to_string(),
                status: VmStatus::Running,
                external_ip: Some(ip.to_string()),
                preempted: false,
            })),
            serial: "PRW-HOST-KEY: ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHostPublicKeyPayload1234567890ABCDEF root@vm\n".to_string(),
            starts: Mutex::new(0),
            stops: Mutex::new(0),
            fail_get: false,
        }
    }
}

impl GcpClient for FakeGcpClient {
    fn create(&self, _cfg: &GcpVmConfig, _ssh_pub_key: &str) -> Result<(), GcpError> {
        Ok(())
    }

    fn get(&self, _cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError> {
        if self.fail_get {
            return Err(GcpError::Network("unreachable".to_string()));
        }
        Ok(self.vm.lock().unwrap().clone())
    }

    fn start(&self, _cfg: &GcpVmConfig) -> Result<(), GcpError> {
        *self.starts.lock().unwrap() += 1;
        *self.vm.lock().unwrap() = Some(VmInfo {
            name: "prw-linux-check".to_string(),
            status: VmStatus::Running,
            external_ip: Some("34.120.2.9".to_string()),
            preempted: false,
        });
        Ok(())
    }

    fn stop(&self, _cfg: &GcpVmConfig) -> Result<(), GcpError> {
        *self.stops.lock().unwrap() += 1;
        *self.vm.lock().unwrap() = Some(VmInfo {
            name: "prw-linux-check".to_string(),
            status: VmStatus::Stopped,
            external_ip: None,
            preempted: false,
        });
        Ok(())
    }

    fn delete(&self, _cfg: &GcpVmConfig) -> Result<(), GcpError> {
        Ok(())
    }

    fn serial_port_1(&self, _cfg: &GcpVmConfig) -> Result<String, GcpError> {
        Ok(self.serial.clone())
    }

    fn ensure_ssh_firewall(&self, _cfg: &GcpVmConfig) -> Result<(), GcpError> {
        Ok(())
    }
}

struct FakeSsh {
    result: Mutex<Result<SshOutput, String>>,
    probe_results: Mutex<VecDeque<Result<SshOutput, String>>>,
    commands: Mutex<Vec<String>>,
    stdin_seen: Mutex<Vec<Vec<u8>>>,
}

impl FakeSsh {
    fn ok(status: i32, stdout: &str, stderr: &str) -> Self {
        Self {
            result: Mutex::new(Ok(SshOutput {
                status,
                stdout: stdout.to_string(),
                stderr: stderr.to_string(),
            })),
            probe_results: Mutex::new(VecDeque::new()),
            commands: Mutex::new(Vec::new()),
            stdin_seen: Mutex::new(Vec::new()),
        }
    }

    fn err(why: &str) -> Self {
        Self {
            result: Mutex::new(Err(why.to_string())),
            probe_results: Mutex::new(VecDeque::new()),
            commands: Mutex::new(Vec::new()),
            stdin_seen: Mutex::new(Vec::new()),
        }
    }

    fn with_probes(self, probes: Vec<Result<SshOutput, String>>) -> Self {
        *self.probe_results.lock().unwrap() = probes.into();
        self
    }
}

impl SshTransport for FakeSsh {
    fn ensure_keypair(&self, _paths: &SshPaths) -> Result<String, GcpError> {
        Ok(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIClientKeyPayload1234567890ABCDEFGH prw"
                .to_string(),
        )
    }

    fn exec(
        &self,
        _paths: &SshPaths,
        _host: &str,
        remote_cmd: &str,
    ) -> Result<SshOutput, GcpError> {
        self.commands.lock().unwrap().push(remote_cmd.to_string());
        if remote_cmd == "true" {
            if let Some(next) = self.probe_results.lock().unwrap().pop_front() {
                return next.map_err(GcpError::Ssh);
            }
            return match &*self.result.lock().unwrap() {
                Ok(out) if out.status == 255 => Ok(out.clone()),
                Ok(_) => Ok(SshOutput {
                    status: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                }),
                Err(why) => Err(GcpError::Ssh(why.clone())),
            };
        }
        match &*self.result.lock().unwrap() {
            Ok(out) => Ok(out.clone()),
            Err(why) => Err(GcpError::Ssh(why.clone())),
        }
    }

    fn exec_with_stdin(
        &self,
        paths: &SshPaths,
        host: &str,
        remote_cmd: &str,
        stdin_bytes: &[u8],
    ) -> Result<SshOutput, GcpError> {
        self.stdin_seen.lock().unwrap().push(stdin_bytes.to_vec());
        self.exec(paths, host, remote_cmd)
    }
}

struct FakeCiEnv {
    dir: PathBuf,
    kind: Option<RepoKind>,
    sibling_sha: String,
    files: Vec<String>,
    now: AtomicI64,
    sleeps: AtomicUsize,
    pushes: Mutex<Vec<(String, String, String)>>,
    recorded: Mutex<Vec<(String, String)>>,
    said: Mutex<Vec<String>>,
}

impl FakeCiEnv {
    fn new(dir: PathBuf, files: Vec<String>, now: i64) -> Self {
        Self {
            dir,
            kind: Some(RepoKind::App),
            sibling_sha: "cafebabe98765432".to_string(),
            files,
            now: AtomicI64::new(now),
            sleeps: AtomicUsize::new(0),
            pushes: Mutex::new(Vec::new()),
            recorded: Mutex::new(Vec::new()),
            said: Mutex::new(Vec::new()),
        }
    }
}

impl GcpCiEnv for FakeCiEnv {
    fn state_dir(&self) -> &Path {
        &self.dir
    }

    fn log_path(&self, sha: &str) -> PathBuf {
        self.dir
            .join(format!("ci-{}.log", &sha[..7.min(sha.len())]))
    }

    fn repo_kind(&self) -> Option<RepoKind> {
        self.kind
    }

    fn tree_of(&self, _sha: &str) -> Option<String> {
        Some("tree1234567890".to_string())
    }

    fn changed_files(&self, _sha: &str) -> Vec<String> {
        self.files.clone()
    }

    fn push_ssh(
        &self,
        _ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), GcpError> {
        self.pushes.lock().unwrap().push((
            remote_url.to_string(),
            sha.to_string(),
            branch.to_string(),
        ));
        Ok(())
    }

    fn app_sibling_sha(&self) -> Result<String, GcpError> {
        Ok(self.sibling_sha.clone())
    }

    fn push_app_sibling_ssh(
        &self,
        _ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), GcpError> {
        self.pushes.lock().unwrap().push((
            remote_url.to_string(),
            sha.to_string(),
            branch.to_string(),
        ));
        Ok(())
    }

    fn record_checked(&self, sha: &str, tree: &str) -> bool {
        self.recorded
            .lock()
            .unwrap()
            .push((sha.to_string(), tree.to_string()));
        true
    }

    fn say(&self, line: &str) {
        self.said.lock().unwrap().push(line.to_string());
    }

    fn sleep(&self, _secs: u64) {
        self.sleeps.fetch_add(1, Ordering::SeqCst);
    }

    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn stopped(&self) -> bool {
        false
    }
}

#[test]
fn gcp_ci_runs_linux_checks_records_checked_ref_on_green_and_reports_failures_on_red() {
    let dir = temp_dir("green-red");
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();

    let env = FakeCiEnv::new(
        dir.clone(),
        vec!["crates/core/src/lib.rs".to_string()],
        1_798_243_200,
    );
    let client = FakeGcpClient::running("34.120.2.9");
    let ssh_ok = FakeSsh::ok(0, "all green\n", "");

    let green = GcpCi::run_check(&env, &client, &ssh_ok, "abcdef1234567890", &|| false);
    assert_eq!(
        green,
        CiOutcome::Green {
            tree: "tree1234567890".to_string()
        }
    );
    let pushes = env.pushes.lock().unwrap().clone();
    assert_eq!(pushes.len(), 1);
    assert_eq!(
        pushes[0].0,
        "ssh://prw@34.120.2.9/var/lib/prw-check/pr-watch.git"
    );
    assert_eq!(pushes[0].1, "abcdef1234567890");
    assert_eq!(pushes[0].2, "check/abcdef1");
    assert_eq!(
        env.recorded.lock().unwrap().clone(),
        vec![("abcdef1234567890".to_string(), "tree1234567890".to_string())]
    );
    let ran_cmd = ssh_ok.commands.lock().unwrap().last().unwrap().clone();
    assert!(ran_cmd.contains("cargo fmt --check"));
    assert!(ran_cmd.contains("cargo clippy --target x86_64-pc-windows-msvc"));
    assert!(ran_cmd.contains("cargo nextest run --profile ci --no-fail-fast -p codeguard"));
    assert!(ran_cmd.contains("/var/lib/prw-check/heartbeat"));

    let ssh_red = FakeSsh::ok(
        1,
        "        FAIL [   0.123s] prw-core::suite test_broken_case\n",
        "",
    );
    let red = GcpCi::run_check(&env, &client, &ssh_red, "abcdef1234567890", &|| false);
    match red {
        CiOutcome::Red { bad, log } => {
            assert_eq!(bad, vec!["prw-core::suite test_broken_case".to_string()]);
            assert!(Path::new(&log).is_file());
        }
        other => panic!("expected Red, got {other:?}"),
    }
}

#[test]
fn gcp_ci_returns_unavailable_on_preemption_ssh_error_and_budget_reached() {
    let dir = temp_dir("fallback");
    let now = 1_798_243_200;
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();
    let env = FakeCiEnv::new(dir.clone(), vec!["crates/core/src/lib.rs".to_string()], now);

    let client = FakeGcpClient::running("34.120.2.9");
    let ssh_drop = FakeSsh::ok(255, "", "Connection closed by remote host");
    let preempted = GcpCi::run_check(&env, &client, &ssh_drop, "abcdef1234567890", &|| false);
    assert!(matches!(preempted, CiOutcome::Unavailable(_)));

    let ssh_err = FakeSsh::err("ssh refused");
    let err_out = GcpCi::run_check(&env, &client, &ssh_err, "abcdef1234567890", &|| false);
    assert!(matches!(err_out, CiOutcome::Unavailable(_)));

    let mut state = GcpVmState::load(&dir).unwrap();
    state.month = GcpVmState::month_key(now);
    state.estimated_usd = 85.0;
    state.save(&dir).unwrap();
    let ssh_ok = FakeSsh::ok(0, "ok", "");
    let budget = GcpCi::run_check(&env, &client, &ssh_ok, "abcdef1234567890", &|| false);
    assert!(
        matches!(budget, CiOutcome::Unavailable(ref why) if why.contains("budget")),
        "expected budget unavailable, got {budget:?}"
    );
}

struct FakeIdleWorld {
    now: AtomicI64,
    cfg: GcpVmConfig,
    state: Mutex<GcpVmState>,
    stopped_all: Mutex<bool>,
    vm: Mutex<Option<VmInfo>>,
    stop_calls: Mutex<usize>,
    said: Mutex<Vec<String>>,
}

impl GcpIdleWorld for FakeIdleWorld {
    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn load_config(&self) -> Option<GcpVmConfig> {
        Some(self.cfg.clone())
    }

    fn load_state(&self) -> GcpVmState {
        self.state.lock().unwrap().clone()
    }

    fn save_state(&self, state: &GcpVmState) {
        *self.state.lock().unwrap() = state.clone();
    }

    fn stopped_all(&self) -> bool {
        *self.stopped_all.lock().unwrap()
    }

    fn vm_status(&self, _cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError> {
        Ok(self.vm.lock().unwrap().clone())
    }

    fn stop_vm(&self, _cfg: &GcpVmConfig) -> Result<(), GcpError> {
        *self.stop_calls.lock().unwrap() += 1;
        *self.vm.lock().unwrap() = Some(VmInfo {
            name: "prw-linux-check".to_string(),
            status: VmStatus::Stopped,
            external_ip: None,
            preempted: false,
        });
        Ok(())
    }

    fn say(&self, line: &str) {
        self.said.lock().unwrap().push(line.to_string());
    }
}

#[test]
fn watchdog_idle_tick_stops_after_idle_minutes_or_stop_all_and_updates_spend() {
    let start = 1_798_243_200;
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        idle_minutes: 10,
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    let initial = GcpVmState {
        month: GcpVmState::month_key(start),
        status: VmStatus::Running,
        started_at_ts: Some(start),
        last_billed_ts: Some(start),
        last_active_ts: Some(start),
        external_ip: Some("34.120.2.9".to_string()),
        ..GcpVmState::default()
    };
    let world = FakeIdleWorld {
        now: AtomicI64::new(start + 300),
        cfg: cfg.clone(),
        state: Mutex::new(initial.clone()),
        stopped_all: Mutex::new(false),
        vm: Mutex::new(Some(VmInfo {
            name: "prw-linux-check".to_string(),
            status: VmStatus::Running,
            external_ip: Some("34.120.2.9".to_string()),
            preempted: false,
        })),
        stop_calls: Mutex::new(0),
        said: Mutex::new(Vec::new()),
    };

    GcpIdle::tick(&world);
    assert_eq!(*world.stop_calls.lock().unwrap(), 0);
    let mid = world.load_state();
    assert_eq!(mid.active_seconds, 300);
    assert!(mid.estimated_usd > 0.0);
    assert_eq!(mid.status, VmStatus::Running);

    world.now.store(start + 660, Ordering::SeqCst);
    GcpIdle::tick(&world);
    assert_eq!(*world.stop_calls.lock().unwrap(), 1);
    let after = world.load_state();
    assert_eq!(after.active_seconds, 660);
    assert_eq!(after.status, VmStatus::Stopped);

    let stop_all_world = FakeIdleWorld {
        now: AtomicI64::new(start + 60),
        cfg,
        state: Mutex::new(initial),
        stopped_all: Mutex::new(true),
        vm: Mutex::new(Some(VmInfo {
            name: "prw-linux-check".to_string(),
            status: VmStatus::Running,
            external_ip: Some("34.120.2.9".to_string()),
            preempted: false,
        })),
        stop_calls: Mutex::new(0),
        said: Mutex::new(Vec::new()),
    };
    GcpIdle::tick(&stop_all_world);
    assert_eq!(*stop_all_world.stop_calls.lock().unwrap(), 1);
    assert_eq!(stop_all_world.load_state().status, VmStatus::Stopped);

    let cleared_world = FakeIdleWorld {
        now: AtomicI64::new(start + 900),
        cfg: GcpVmConfig {
            enabled: false,
            project: "prw-test".to_string(),
            idle_minutes: 10,
            ..GcpVmConfig::default()
        },
        state: Mutex::new(GcpVmState {
            month: GcpVmState::month_key(start),
            status: VmStatus::Running,
            started_at_ts: Some(start),
            last_active_ts: Some(start),
            last_billed_ts: Some(start + 840),
            external_ip: Some("34.120.2.9".to_string()),
            last_error: Some("GCP API HTTP 411: Length Required".to_string()),
            ..GcpVmState::default()
        }),
        stopped_all: Mutex::new(false),
        vm: Mutex::new(Some(VmInfo {
            name: "prw-linux-check".to_string(),
            status: VmStatus::Stopped,
            external_ip: None,
            preempted: false,
        })),
        stop_calls: Mutex::new(0),
        said: Mutex::new(Vec::new()),
    };
    GcpIdle::tick(&cleared_world);
    let after = cleared_world.load_state();
    assert_eq!(after.status, VmStatus::Stopped);
    assert_eq!(after.last_error, None);
}

struct FakeRemoteWorld {
    dir: PathBuf,
    kind: RepoKind,
    sibling_sha: String,
    now: i64,
    pushes: Mutex<Vec<(String, String)>>,
    local_calls: Mutex<Vec<Vec<String>>>,
}

impl RemoteCargoWorld for FakeRemoteWorld {
    fn state_dir(&self) -> &Path {
        &self.dir
    }

    fn repo_kind(&self) -> Option<RepoKind> {
        Some(self.kind)
    }

    fn head_sha(&self) -> Result<String, GcpError> {
        Ok("1234567890abcdef".to_string())
    }

    fn dirty_patch(&self) -> Result<Vec<u8>, GcpError> {
        Ok(b"diff --git a/a b/a\n".to_vec())
    }

    fn push_head(&self, _ssh_cmd: &str, remote_url: &str, sha: &str) -> Result<(), GcpError> {
        self.pushes
            .lock()
            .unwrap()
            .push((remote_url.to_string(), sha.to_string()));
        Ok(())
    }

    fn app_sibling_sha(&self) -> Result<String, GcpError> {
        Ok(self.sibling_sha.clone())
    }

    fn push_app_sibling(
        &self,
        _ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
    ) -> Result<(), GcpError> {
        self.pushes
            .lock()
            .unwrap()
            .push((remote_url.to_string(), sha.to_string()));
        Ok(())
    }

    fn run_local_cargo(&self, args: &[String]) -> CargoOutcome {
        self.local_calls.lock().unwrap().push(args.to_vec());
        CargoOutcome {
            code: 0,
            used_remote: false,
            stdout: "local ok".to_string(),
            stderr: String::new(),
        }
    }

    fn now(&self) -> i64 {
        self.now
    }

    fn sleep(&self, _secs: u64) {}
}

#[test]
fn remote_cargo_uses_vm_when_enabled_and_falls_back_to_local_when_disabled_unreachable_or_capped() {
    let dir = temp_dir("remote-cargo");
    let now = 1_798_243_200;
    let args = vec![
        "check".to_string(),
        "-p".to_string(),
        "prw-core".to_string(),
    ];

    let world = FakeRemoteWorld {
        dir: dir.clone(),
        kind: RepoKind::App,
        sibling_sha: "cafebabe98765432".to_string(),
        now,
        pushes: Mutex::new(Vec::new()),
        local_calls: Mutex::new(Vec::new()),
    };
    let client = FakeGcpClient::running("34.120.2.9");
    let ssh = FakeSsh::ok(0, "remote ok\n", "");

    let disabled = RemoteCargo::run(&world, &client, &ssh, &args);
    assert!(!disabled.used_remote);
    assert_eq!(world.local_calls.lock().unwrap().len(), 1);

    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();
    let remote = RemoteCargo::run(&world, &client, &ssh, &args);
    assert!(remote.used_remote);
    assert_eq!(remote.code, 0);
    assert_eq!(remote.stdout, "remote ok\n");
    assert_eq!(ssh.stdin_seen.lock().unwrap().len(), 1);

    let mut down = FakeGcpClient::running("34.120.2.9");
    down.fail_get = true;
    let unreachable = RemoteCargo::run(&world, &down, &ssh, &args);
    assert!(!unreachable.used_remote);
    assert_eq!(world.local_calls.lock().unwrap().len(), 2);

    let mut capped_state = GcpVmState::load(&dir).unwrap();
    capped_state.month = GcpVmState::month_key(now);
    capped_state.estimated_usd = 80.0;
    capped_state.save(&dir).unwrap();
    let capped = RemoteCargo::run(&world, &client, &ssh, &args);
    assert!(!capped.used_remote);
    assert_eq!(world.local_calls.lock().unwrap().len(), 3);
}

#[test]
fn gcp_check_and_remote_cargo_scripts_set_stubs_shipped_clippy_and_exit_trap() {
    use prw_dev::ship::cargo::Checks;
    use prw_dev::ship::gcpci::PROVISIONING_EXIT;

    let checks = Checks::of(&["crates/core/src/lib.rs".to_string()]);
    let script = GcpCi::check_script(RepoKind::App, "1234567890abcdef", None, &checks);
    assert!(script.contains(
        "trap 'touch /var/lib/prw-check/heartbeat; rm -rf /var/lib/prw-check/work/1234567' EXIT"
    ));
    assert!(script.contains("rm -f /var/lib/prw-check/stubs/ar"));
    assert!(script.contains("if [ -d /var/lib/prw-check/target ]; then if [ ! -e /var/lib/prw-check/target-dev ]; then mv /var/lib/prw-check/target /var/lib/prw-check/target-dev; else rm -rf /var/lib/prw-check/target; fi; fi"));
    assert!(script.contains("mkdir -p /var/lib/prw-check/target-app /var/lib/prw-check/target-dev /var/lib/prw-check/target-slot /var/lib/prw-check/target-tb"));
    assert!(script.contains("for d in \"$t\"/debug/build/*;"));
    assert!(script.contains("cargo:rustc-link-lib=static=*|cargo::rustc-link-lib=static=*|cargo:rustc-link-lib=static:*=*|cargo::rustc-link-lib=static:*=*"));
    assert!(script.contains("[ ! -s \"$d/out/lib${lib}.a\" ]"));
    assert!(!script.contains("libsqlite3-sys-*"));
    assert!(!script.contains("aws-lc-sys-*"));
    assert!(script.contains("ln -sfn /var/lib/prw-check/target-app target"));
    assert!(script.contains("export PRW_RELEASE_DIR=/var/lib/prw-check/work/1234567"));
    assert!(script.contains("command -v gdb"));
    assert!(script.contains("command -v eu-stack"));
    assert!(script.contains("ppa:git-core/ppa"));
    assert!(!script.contains("CARGO_TARGET_DIR"));
    let syntax = std::process::Command::new("bash")
        .args(["-n", "-c", &script])
        .output()
        .unwrap();
    assert!(
        syntax.status.success(),
        "check_script bash syntax error: {}",
        String::from_utf8_lossy(&syntax.stderr)
    );
    assert!(script.contains("/var/lib/prw-check/stubs/win-ar"));
    assert!(script.contains("/var/lib/prw-check/stubs/claude"));
    assert!(script.contains("/var/lib/prw-check/stubs/agy"));
    assert!(script.contains("export PATH=\"$HOME/.cargo/bin:$PATH:/var/lib/prw-check/stubs\""));
    assert!(!script.contains(":/var/lib/prw-check/stubs:$PATH"));
    assert!(script.contains("CC_x86_64_pc_windows_msvc=/usr/bin/true"));
    assert!(script.contains("CXX_x86_64_pc_windows_msvc=/usr/bin/true"));
    assert!(script.contains("AR_x86_64_pc_windows_msvc=/var/lib/prw-check/stubs/win-ar"));
    assert!(!script.contains("AR_x86_64_pc_windows_msvc=/var/lib/prw-check/stubs/ar\n"));
    assert!(script.contains("cargo clippy --lib --bins -- -D warnings"));
    assert!(
        script.contains("cargo clippy --target x86_64-pc-windows-msvc --lib --bins -- -D warnings")
    );
    assert!(script.contains(&format!("exit {PROVISIONING_EXIT}")));
    assert!(!script.contains("archive"));
    assert!(script.contains(
        "git clone -q --shared --no-checkout /var/lib/prw-check/pr-watch.git /var/lib/prw-check/work/1234567"
    ));
    assert!(script
        .contains("git -C /var/lib/prw-check/work/1234567 checkout -q --detach 1234567890abcdef"));

    let remote_script = RemoteCargo::remote_script(
        RepoKind::App,
        "1234567890abcdef",
        None,
        &["check".to_string()],
        true,
    );
    assert!(remote_script.contains(
        "trap 'touch /var/lib/prw-check/heartbeat; rm -rf /var/lib/prw-check/work/rc-1234567' EXIT"
    ));
    assert!(remote_script.contains("rm -f /var/lib/prw-check/stubs/ar"));
    assert!(remote_script.contains("for d in \"$t\"/debug/build/*;"));
    assert!(remote_script.contains("cargo:rustc-link-lib=static=*|cargo::rustc-link-lib=static=*|cargo:rustc-link-lib=static:*=*|cargo::rustc-link-lib=static:*=*"));
    assert!(!remote_script.contains("libsqlite3-sys-*"));
    assert!(!remote_script.contains("aws-lc-sys-*"));
    assert!(remote_script.contains("ln -sfn /var/lib/prw-check/target-app target"));
    assert!(remote_script.contains("export PRW_RELEASE_DIR=/var/lib/prw-check/work/rc-1234567"));
    assert!(!remote_script.contains("CARGO_TARGET_DIR"));
    assert!(remote_script.contains("/var/lib/prw-check/stubs/win-ar"));
    assert!(
        remote_script.contains("export PATH=\"$HOME/.cargo/bin:$PATH:/var/lib/prw-check/stubs\"")
    );
    assert!(!remote_script.contains(":/var/lib/prw-check/stubs:$PATH"));
    assert!(remote_script.contains("CC_x86_64_pc_windows_msvc=/usr/bin/true"));
    assert!(remote_script.contains("AR_x86_64_pc_windows_msvc=/var/lib/prw-check/stubs/win-ar"));
    assert!(remote_script.contains("/var/lib/prw-check/stubs"));
    assert!(!remote_script.contains("archive"));
    assert!(remote_script.contains(
        "git clone -q --shared --no-checkout /var/lib/prw-check/pr-watch.git /var/lib/prw-check/work/rc-1234567"
    ));
    assert!(remote_script.contains(
        "git -C /var/lib/prw-check/work/rc-1234567 checkout -q --detach 1234567890abcdef"
    ));
    assert!(remote_script.contains("git apply --allow-empty -"));

    let dir = temp_dir("provisioning-exit");
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();
    let env = FakeCiEnv::new(
        dir,
        vec!["crates/core/src/lib.rs".to_string()],
        1_798_243_200,
    );
    let client = FakeGcpClient::running("34.120.2.9");
    let ssh = FakeSsh::ok(
        PROVISIONING_EXIT,
        "",
        "GCP VM toolchain still provisioning\n",
    );
    let outcome = GcpCi::run_check(&env, &client, &ssh, "1234567890abcdef", &|| false);
    assert!(
        matches!(outcome, CiOutcome::Unavailable(ref why) if why.contains("provisioning")),
        "expected CiOutcome::Unavailable while VM provisions, saw {outcome:?}"
    );
}

#[test]
fn gcp_ci_and_remote_cargo_for_dev_push_sibling_pr_watch_and_build_session_host() {
    use prw_dev::ship::cargo::Checks;

    let dir = temp_dir("dev-sibling");
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();

    let mut env = FakeCiEnv::new(
        dir.clone(),
        vec!["dev/board-window/src/lib.rs".to_string()],
        1_798_243_200,
    );
    env.kind = Some(RepoKind::Dev);
    let client = FakeGcpClient::running("34.120.2.9");
    let ssh = FakeSsh::ok(0, "all green\n", "");

    let outcome = GcpCi::run_check(&env, &client, &ssh, "deadbeef12345678", &|| false);
    assert_eq!(
        outcome,
        CiOutcome::Green {
            tree: "tree1234567890".to_string()
        }
    );

    let pushes = env.pushes.lock().unwrap().clone();
    assert_eq!(pushes.len(), 2);
    assert_eq!(
        pushes[0],
        (
            "ssh://prw@34.120.2.9/var/lib/prw-check/pr-watch-dev.git".to_string(),
            "deadbeef12345678".to_string(),
            "check/deadbee".to_string(),
        )
    );
    assert_eq!(
        pushes[1],
        (
            "ssh://prw@34.120.2.9/var/lib/prw-check/pr-watch.git".to_string(),
            "cafebabe98765432".to_string(),
            "check/cafebab".to_string(),
        )
    );

    let checks = Checks::of(&["dev/board-window/src/lib.rs".to_string()]);
    let script = GcpCi::check_script(
        RepoKind::Dev,
        "deadbeef12345678",
        Some("cafebabe98765432"),
        &checks,
    );
    assert!(!script.contains("archive"));
    assert!(script.contains(
        "trap 'touch /var/lib/prw-check/heartbeat; rm -rf /var/lib/prw-check/work/deadbee' EXIT"
    ));
    assert!(script.contains(
        "git clone -q --shared --no-checkout /var/lib/prw-check/pr-watch-dev.git /var/lib/prw-check/work/deadbee/pr-watch-dev && git -C /var/lib/prw-check/work/deadbee/pr-watch-dev checkout -q --detach deadbeef12345678"
    ));
    assert!(script.contains(
        "git clone -q --shared --no-checkout /var/lib/prw-check/pr-watch.git /var/lib/prw-check/work/deadbee/pr-watch && git -C /var/lib/prw-check/work/deadbee/pr-watch checkout -q --detach cafebabe98765432"
    ));
    assert!(script.contains("cd /var/lib/prw-check/work/deadbee/pr-watch-dev"));
    assert!(script.contains("ln -sfn /var/lib/prw-check/target-app ../pr-watch/target"));
    assert!(script.contains("ln -sfn /var/lib/prw-check/target-dev dev/board-window/target"));
    assert!(script.contains("ln -sfn /var/lib/prw-check/target-slot dev/cargo-slot/target"));
    assert!(script.contains(
        "ln -sfn /var/lib/prw-check/target-tb dev/ticketboard/crates/ticketboard/target"
    ));
    assert!(script.contains("export PRW_RELEASE_DIR=/var/lib/prw-check/work/deadbee/pr-watch"));
    assert!(!script.contains("CARGO_TARGET_DIR"));
    assert!(script.contains(
        "cargo clippy --manifest-path dev/board-window/Cargo.toml --lib --bins -- -D warnings"
    ));
    let build_pos = script
        .find(
            "cargo build --manifest-path ../pr-watch/Cargo.toml -p prw-host --bin pr-watch-session",
        )
        .expect("builds pr-watch-session from sibling pr-watch");
    let install_pos = script
        .find("install -m 755 ../pr-watch/target/debug/pr-watch-session \"$HOME/.pr-watch-dev/bin/pr-watch-session\"")
        .expect("installs pr-watch-session from ../pr-watch/target/debug");
    let nextest_pos = script
        .find("cargo nextest run --no-fail-fast --manifest-path dev/board-window/Cargo.toml")
        .expect("runs board nextest");
    assert!(build_pos < install_pos);
    assert!(install_pos < nextest_pos);

    let extra_checks = Checks::of(&[
        "dev/ticketboard/crates/ticketboard/src/lib.rs".to_string(),
        "dev/cargo-slot/src/lib.rs".to_string(),
    ]);
    let extra_script = GcpCi::check_script(
        RepoKind::Dev,
        "deadbeef12345678",
        Some("cafebabe98765432"),
        &extra_checks,
    );
    assert!(extra_script.contains(
        "TZ=Etc/GMT-3 cargo nextest run --no-fail-fast --manifest-path dev/ticketboard/crates/ticketboard/Cargo.toml"
    ));
    assert!(extra_script
        .contains("\ncargo nextest run --no-fail-fast --manifest-path dev/cargo-slot/Cargo.toml"));

    let remote_world = FakeRemoteWorld {
        dir,
        kind: RepoKind::Dev,
        sibling_sha: "cafebabe98765432".to_string(),
        now: 1_798_243_200,
        pushes: Mutex::new(Vec::new()),
        local_calls: Mutex::new(Vec::new()),
    };
    let remote_ssh = FakeSsh::ok(0, "ok\n", "");
    let remote_out = RemoteCargo::run(
        &remote_world,
        &client,
        &remote_ssh,
        &[
            "check".to_string(),
            "--manifest-path".to_string(),
            "dev/board-window/Cargo.toml".to_string(),
        ],
    );
    assert!(remote_out.used_remote);
    assert_eq!(
        remote_world.pushes.lock().unwrap().clone(),
        vec![
            (
                "ssh://prw@34.120.2.9/var/lib/prw-check/pr-watch-dev.git".to_string(),
                "1234567890abcdef".to_string(),
            ),
            (
                "ssh://prw@34.120.2.9/var/lib/prw-check/pr-watch.git".to_string(),
                "cafebabe98765432".to_string(),
            ),
        ]
    );
    let remote_script = remote_ssh.commands.lock().unwrap().last().unwrap().clone();
    assert!(!remote_script.contains("archive"));
    assert!(remote_script.contains(
        "trap 'touch /var/lib/prw-check/heartbeat; rm -rf /var/lib/prw-check/work/rc-1234567' EXIT"
    ));
    assert!(remote_script.contains(
        "git clone -q --shared --no-checkout /var/lib/prw-check/pr-watch-dev.git /var/lib/prw-check/work/rc-1234567/pr-watch-dev && git -C /var/lib/prw-check/work/rc-1234567/pr-watch-dev checkout -q --detach 1234567890abcdef"
    ));
    assert!(remote_script.contains(
        "git clone -q --shared --no-checkout /var/lib/prw-check/pr-watch.git /var/lib/prw-check/work/rc-1234567/pr-watch && git -C /var/lib/prw-check/work/rc-1234567/pr-watch checkout -q --detach cafebabe98765432"
    ));
    assert!(remote_script.contains("cd /var/lib/prw-check/work/rc-1234567/pr-watch-dev"));
    assert!(remote_script.contains("ln -sfn /var/lib/prw-check/target-app ../pr-watch/target"));
    assert!(remote_script.contains("ln -sfn /var/lib/prw-check/target-dev dev/board-window/target"));
    assert!(remote_script.contains("ln -sfn /var/lib/prw-check/target-slot dev/cargo-slot/target"));
    assert!(remote_script.contains(
        "ln -sfn /var/lib/prw-check/target-tb dev/ticketboard/crates/ticketboard/target"
    ));
    assert!(remote_script
        .contains("export PRW_RELEASE_DIR=/var/lib/prw-check/work/rc-1234567/pr-watch"));
    assert!(!remote_script.contains("CARGO_TARGET_DIR"));
    assert!(remote_script.contains("git apply --allow-empty -"));
}

#[test]
fn resolve_app_sha_prefers_origin_main_and_falls_back_to_head() {
    use std::process::Command;

    let dir = temp_dir("resolve-app-sha");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run_git(&["init", "-q", "-b", "main"]);
    run_git(&["config", "user.name", "Test"]);
    run_git(&["config", "user.email", "test@example.invalid"]);
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-q", "-m", "first"]);
    let first = run_git(&["rev-parse", "HEAD"]);
    assert_eq!(GcpCi::resolve_app_sha(&dir).unwrap(), first);

    fs::write(dir.join("a.txt"), "two\n").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-q", "-m", "second"]);
    let second = run_git(&["rev-parse", "HEAD"]);
    run_git(&["update-ref", "refs/remotes/origin/main", &first]);
    assert_ne!(first, second);
    assert_eq!(GcpCi::resolve_app_sha(&dir).unwrap(), first);
}

#[test]
fn gcp_ci_and_remote_cargo_wait_for_ssh_readiness_and_respect_stop() {
    let dir = temp_dir("ssh-ready");
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();

    let env = FakeCiEnv::new(
        dir.clone(),
        vec!["crates/core/src/lib.rs".to_string()],
        1_798_243_200,
    );
    let client = FakeGcpClient::running("34.120.2.9");
    let refused = || {
        Ok(SshOutput {
            status: 255,
            stdout: String::new(),
            stderr: "ssh: connect to host 34.120.2.9 port 22: Connection refused\n".to_string(),
        })
    };
    let ready = || {
        Ok(SshOutput {
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    };
    let ssh = FakeSsh::ok(0, "ok\n", "").with_probes(vec![refused(), refused(), ready()]);
    let (_, ip) = GcpCi::ensure_ready(&env, &client, &ssh, &|| false).unwrap();
    assert_eq!(ip, "34.120.2.9");
    assert_eq!(*ssh.commands.lock().unwrap(), vec!["true", "true", "true"]);
    assert_eq!(env.sleeps.load(Ordering::SeqCst), 2);

    let stop_env = FakeCiEnv::new(
        dir.clone(),
        vec!["crates/core/src/lib.rs".to_string()],
        1_798_243_200,
    );
    let stop_ssh = FakeSsh::ok(255, "", "port 22: Connection refused\n");
    let stop_checks = AtomicUsize::new(0);
    let cancelled = GcpCi::ensure_ready(&stop_env, &client, &stop_ssh, &|| {
        stop_checks.fetch_add(1, Ordering::SeqCst) >= 1
    });
    assert!(matches!(cancelled, Err(GcpError::Preempted(_))));
    assert_eq!(stop_ssh.commands.lock().unwrap().len(), 1);

    let exhaust_env = FakeCiEnv::new(
        dir.clone(),
        vec!["crates/core/src/lib.rs".to_string()],
        1_798_243_200,
    );
    let exhaust_ssh = FakeSsh::ok(255, "", "port 22: Connection refused\n");
    let timed_out = GcpCi::ensure_ready(&exhaust_env, &client, &exhaust_ssh, &|| false);
    assert!(
        matches!(timed_out, Err(GcpError::Ssh(ref msg)) if msg.contains("Connection refused")),
        "expected SSH readiness timeout, got {timed_out:?}"
    );
    assert!(exhaust_ssh.commands.lock().unwrap().len() > 1);

    let remote_world = FakeRemoteWorld {
        dir,
        kind: RepoKind::App,
        sibling_sha: "cafebabe98765432".to_string(),
        now: 1_798_243_200,
        pushes: Mutex::new(Vec::new()),
        local_calls: Mutex::new(Vec::new()),
    };
    let remote_ssh =
        FakeSsh::ok(0, "remote ok\n", "").with_probes(vec![refused(), refused(), ready()]);
    let out = RemoteCargo::run(&remote_world, &client, &remote_ssh, &["check".to_string()]);
    assert!(out.used_remote);
    assert_eq!(out.code, 0);
    let cmds = remote_ssh.commands.lock().unwrap().clone();
    assert_eq!(cmds.len(), 4);
    assert_eq!(&cmds[..3], &["true", "true", "true"]);
    assert!(cmds[3].contains("cargo 'check'"));
}

#[test]
fn scrub_poisoned_static_libs_removes_missing_or_empty_archives_and_keeps_healthy_and_windows_dirs()
{
    use std::process::Command;

    let root = temp_dir("scrub-static-libs");
    let target = root.join("target-dev");
    let empty_target = root.join("target-empty");
    let build = target.join("debug/build");
    let win_build = target.join("x86_64-pc-windows-msvc/debug/build");
    fs::create_dir_all(&build).unwrap();
    fs::create_dir_all(&win_build).unwrap();
    fs::create_dir_all(&empty_target).unwrap();

    let make_dir = |base: &Path, name: &str, output: Option<&str>, files: &[(&str, &[u8])]| {
        let dir = base.join(name);
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        if let Some(body) = output {
            fs::write(dir.join("output"), body).unwrap();
        }
        for (file, bytes) in files {
            fs::write(out.join(file), bytes).unwrap();
        }
        dir
    };

    let missing_aws = make_dir(
        &build,
        "aws-lc-sys-deadbeef",
        Some("cargo:rustc-link-lib=static=aws_lc_0_48_0_crypto\n"),
        &[],
    );
    let empty_second_ring = make_dir(
        &build,
        "ring-cafebabe",
        Some(
            "cargo::rustc-link-lib=static=ring_core_0_17_14_\n\
             cargo::rustc-link-lib=static=ring_core_0_17_14__test\n",
        ),
        &[
            ("libring_core_0_17_14_.a", b"!<arch>\n"),
            ("libring_core_0_17_14__test.a", b""),
        ],
    );
    let missing_bundle = make_dir(
        &build,
        "bundled-sys-faceb00c",
        Some("cargo:rustc-link-lib=static:+bundle,-whole-archive=custom_mod\n"),
        &[],
    );
    let empty_noverbatim = make_dir(
        &build,
        "noverb-sys-baadf00d",
        Some("cargo::rustc-link-lib=static:-verbatim=custom_nv"),
        &[("libcustom_nv.a", b"")],
    );
    let healthy_sqlite = make_dir(
        &build,
        "libsqlite3-sys-feedface",
        Some("cargo:rustc-link-lib=static=sqlite3\n"),
        &[("libsqlite3.a", b"!<arch>\n")],
    );
    let healthy_renamed = make_dir(
        &build,
        "renamed-sys-c0ffee00",
        Some("cargo::rustc-link-lib=static:+bundle=real_name:alias_name\n"),
        &[("libreal_name.a", b"!<arch>\n")],
    );
    let healthy_dylib = make_dir(
        &build,
        "openssl-sys-decafbad",
        Some("cargo:rustc-link-lib=dylib=ssl\n"),
        &[],
    );
    let no_output = make_dir(&build, "plain-build-badc0ffe", None, &[]);
    let win_sqlite = make_dir(
        &win_build,
        "libsqlite3-sys-win",
        Some("cargo:rustc-link-lib=static=sqlite3\n"),
        &[("sqlite3.lib", b"")],
    );

    let t1 = target.to_string_lossy().into_owned();
    let t2 = empty_target.to_string_lossy().into_owned();
    let snippet = scrub_poisoned_static_libs_snippet(&[&t1, &t2]);
    let status = Command::new("bash")
        .args(["-euo", "pipefail", "-c", &snippet])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "scrub script failed: stdout={} stderr={}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );

    assert!(!missing_aws.exists(), "missing aws-lc-sys archive removed");
    assert!(
        !empty_second_ring.exists(),
        "ring dir with 0-byte archive removed"
    );
    assert!(
        !missing_bundle.exists(),
        "missing static:+bundle archive removed"
    );
    assert!(
        !empty_noverbatim.exists(),
        "0-byte static:-verbatim archive (no trailing newline) removed"
    );
    assert!(healthy_sqlite.exists(), "healthy static archive kept");
    assert!(
        healthy_renamed.exists(),
        "healthy static:+bundle renamed archive kept"
    );
    assert!(healthy_dylib.exists(), "dylib build dir kept");
    assert!(no_output.exists(), "build dir without output kept");
    assert!(
        win_sqlite.exists(),
        "x86_64-pc-windows-msvc stub build dir kept untouched"
    );
}

#[test]
fn gcp_ci_falls_back_on_toolchain_errors_and_remote_cargo_falls_back_on_provisioning_exit() {
    use prw_dev::ship::cargo::Checks;
    use prw_dev::ship::gcpci::PROVISIONING_EXIT;

    let app_checks = Checks::of(&["crates/core/src/lib.rs".to_string()]);
    let app_script = GcpCi::check_script(RepoKind::App, "1234567890abcdef", None, &app_checks);
    assert!(app_script.contains("command -v lld"));
    assert!(app_script.contains("rustup target list --installed"));
    assert!(app_script.contains("x86_64-pc-windows-msvc"));

    let dev_checks = Checks::of(&["dev/board-window/src/lib.rs".to_string()]);
    let dev_script = GcpCi::check_script(
        RepoKind::Dev,
        "1234567890abcdef",
        Some("abcdef1234567890"),
        &dev_checks,
    );
    assert!(dev_script.contains("command -v lld"));
    assert!(!dev_script.contains("rustup target list --installed"));

    let remote_script = RemoteCargo::remote_script(
        RepoKind::App,
        "1234567890abcdef",
        None,
        &["check".to_string()],
        false,
    );
    assert!(remote_script.contains(&format!("exit {PROVISIONING_EXIT}")));
    let syntax = std::process::Command::new("bash")
        .args(["-n", "-c", &remote_script])
        .output()
        .unwrap();
    assert!(
        syntax.status.success(),
        "remote_script bash syntax error: {}",
        String::from_utf8_lossy(&syntax.stderr)
    );

    let dir = temp_dir("toolchain-fallback");
    let now = 1_798_243_200;
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();

    let env = FakeCiEnv::new(dir.clone(), vec!["crates/core/src/lib.rs".to_string()], now);
    let client = FakeGcpClient::running("34.120.2.9");
    let missing_fmt = FakeSsh::ok(
        1,
        "",
        "error: 'cargo-fmt' is not installed for the toolchain `stable-x86_64-unknown-linux-gnu`\n",
    );
    let outcome = GcpCi::run_check(&env, &client, &missing_fmt, "1234567890abcdef", &|| false);
    assert!(
        matches!(outcome, CiOutcome::Unavailable(ref why) if why.contains("toolchain")),
        "expected CiOutcome::Unavailable on missing cargo-fmt, got {outcome:?}"
    );

    let remote_world = FakeRemoteWorld {
        dir,
        kind: RepoKind::App,
        sibling_sha: "cafebabe98765432".to_string(),
        now,
        pushes: Mutex::new(Vec::new()),
        local_calls: Mutex::new(Vec::new()),
    };
    let provisioning = FakeSsh::ok(
        PROVISIONING_EXIT,
        "",
        "GCP VM toolchain still provisioning\n",
    );
    let args = vec!["check".to_string()];
    let ran = RemoteCargo::run(&remote_world, &client, &provisioning, &args);
    assert!(!ran.used_remote);
    assert_eq!(remote_world.local_calls.lock().unwrap().len(), 1);
}
