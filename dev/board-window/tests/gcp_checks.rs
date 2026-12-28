use crate::common;
use crate::paneswidth::draw_card;
use prw_dev::cmds::remotecargo::{CargoOutcome, RemoteCargo, RemoteCargoWorld};
use prw_dev::gcp::client::{GcpClient, VmInfo};
use prw_dev::gcp::config::GcpVmConfig;
use prw_dev::gcp::ssh::{SshOutput, SshPaths, SshTransport};
use prw_dev::gcp::state::{GcpVmSnap, GcpVmState, VmStatus};
use prw_dev::gcp::GcpError;
use prw_dev::panes::DevCard;
use prw_dev::ship::cicheck::CiOutcome;
use prw_dev::ship::gcpci::{GcpCi, GcpCiEnv, RepoKind};
use prw_dev::watchdog::gcpidle::{GcpIdle, GcpIdleWorld};
use prw_dev::Board;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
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
            commands: Mutex::new(Vec::new()),
            stdin_seen: Mutex::new(Vec::new()),
        }
    }

    fn err(why: &str) -> Self {
        Self {
            result: Mutex::new(Err(why.to_string())),
            commands: Mutex::new(Vec::new()),
            stdin_seen: Mutex::new(Vec::new()),
        }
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
    files: Vec<String>,
    now: AtomicI64,
    pushes: Mutex<Vec<(String, String, String)>>,
    recorded: Mutex<Vec<(String, String)>>,
    said: Mutex<Vec<String>>,
}

impl FakeCiEnv {
    fn new(dir: PathBuf, files: Vec<String>, now: i64) -> Self {
        Self {
            dir,
            kind: Some(RepoKind::App),
            files,
            now: AtomicI64::new(now),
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

    fn sleep(&self, _secs: u64) {}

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
    let ran_cmd = ssh_ok.commands.lock().unwrap()[0].clone();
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

#[test]
fn monthly_spend_cap_surfaces_build_alerts_notice() {
    let mut read = common::saved();
    read["gcp_vm"] = json!(GcpVmSnap {
        config: GcpVmConfig {
            enabled: true,
            project: "prw-test".to_string(),
            monthly_cap_usd: 80.0,
            ..GcpVmConfig::default()
        },
        state: GcpVmState {
            month: "2026-12".to_string(),
            estimated_usd: 80.5,
            budget_reached: true,
            ..GcpVmState::default()
        },
        has_key: true,
    });
    let mut board = Board::new(read);
    board.folded.clear();
    let h = draw_card(DevCard::BuildAlerts, 520.0, board);
    let texts = common::texts_and_dots(&h).0;
    assert!(
        texts
            .iter()
            .any(|t| t.words.contains("GCP VM monthly spend cap reached")),
        "expected GCP budget notice in Build alerts, saw: {:?}",
        texts.iter().map(|t| &t.words).collect::<Vec<_>>()
    );
}

struct FakeRemoteWorld {
    dir: PathBuf,
    now: i64,
    local_calls: Mutex<Vec<Vec<String>>>,
}

impl RemoteCargoWorld for FakeRemoteWorld {
    fn state_dir(&self) -> &Path {
        &self.dir
    }

    fn repo_kind(&self) -> Option<RepoKind> {
        Some(RepoKind::App)
    }

    fn head_sha(&self) -> Result<String, GcpError> {
        Ok("1234567890abcdef".to_string())
    }

    fn dirty_patch(&self) -> Result<Vec<u8>, GcpError> {
        Ok(b"diff --git a/a b/a\n".to_vec())
    }

    fn push_head(&self, _ssh_cmd: &str, _remote_url: &str, _sha: &str) -> Result<(), GcpError> {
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
        now,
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
    let script = GcpCi::check_script(RepoKind::App, "1234567890abcdef", &checks);
    assert!(script.contains(
        "trap 'touch /var/lib/prw-check/heartbeat; rm -rf /var/lib/prw-check/work/1234567' EXIT"
    ));
    assert!(script.contains("/var/lib/prw-check/stubs/ar"));
    assert!(script.contains("/var/lib/prw-check/stubs/claude"));
    assert!(script.contains("/var/lib/prw-check/stubs/agy"));
    assert!(script.contains("CC_x86_64_pc_windows_msvc=/usr/bin/true"));
    assert!(script.contains("CXX_x86_64_pc_windows_msvc=/usr/bin/true"));
    assert!(script.contains("AR_x86_64_pc_windows_msvc=/var/lib/prw-check/stubs/ar"));
    assert!(script.contains("cargo clippy --lib --bins -- -D warnings"));
    assert!(
        script.contains("cargo clippy --target x86_64-pc-windows-msvc --lib --bins -- -D warnings")
    );
    assert!(script.contains(&format!("exit {PROVISIONING_EXIT}")));

    let remote_script = RemoteCargo::remote_script(
        RepoKind::App,
        "1234567890abcdef",
        &["check".to_string()],
        true,
    );
    assert!(remote_script.contains(
        "trap 'touch /var/lib/prw-check/heartbeat; rm -rf /var/lib/prw-check/work/rc-1234567' EXIT"
    ));
    assert!(remote_script.contains("CC_x86_64_pc_windows_msvc=/usr/bin/true"));
    assert!(remote_script.contains("/var/lib/prw-check/stubs"));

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
