use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, UnparsedPublicKey, RSA_PKCS1_2048_8192_SHA256};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use prw_dev::cmds::gcp::GcpCmd;
use prw_dev::gcp::auth::{
    sign_rs256_jwt, AuthHttp, HttpResponse, KeyStore, SecretStore, ServiceAccountKey, TokenCache,
    TokenProvider, ACCOUNT_GCP_SA, COMPUTE_SCOPE, OAUTH_TOKEN_URL, SERVICE_GCP_SA,
};
use prw_dev::gcp::client::{ComputeClient, GceHttp, GcpClient, VmInfo, FIREWALL_RULE_NAME};
use prw_dev::gcp::config::GcpVmConfig;
use prw_dev::gcp::spend::SpendGuard;
use prw_dev::gcp::ssh::{SshOutput, SshPaths, SshTransport, SystemSsh};
use prw_dev::gcp::state::{GcpVmState, VmStatus};
use prw_dev::gcp::{Clock, GcpError};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct FakeClock {
    now: Arc<AtomicI64>,
}

impl FakeClock {
    fn at(secs: i64) -> Self {
        Self {
            now: Arc::new(AtomicI64::new(secs)),
        }
    }

    fn advance(&self, delta: i64) {
        self.now.fetch_add(delta, Ordering::SeqCst);
    }

    fn handle(&self) -> Self {
        Self {
            now: Arc::clone(&self.now),
        }
    }
}

impl Clock for FakeClock {
    fn now_secs(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Default)]
struct FakeSecretStore {
    entries: Arc<Mutex<HashMap<(String, String), String>>>,
}

impl SecretStore for FakeSecretStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, GcpError> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .get(&(service.to_string(), account.to_string()))
            .cloned())
    }

    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), GcpError> {
        self.entries.lock().unwrap().insert(
            (service.to_string(), account.to_string()),
            value.to_string(),
        );
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), GcpError> {
        self.entries
            .lock()
            .unwrap()
            .remove(&(service.to_string(), account.to_string()));
        Ok(())
    }
}

struct FakeAuthHttp {
    calls: Arc<AtomicUsize>,
    token_prefix: String,
    expires_in: i64,
}

impl AuthHttp for FakeAuthHttp {
    fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<HttpResponse, GcpError> {
        assert_eq!(url, OAUTH_TOKEN_URL);
        assert!(form.iter().any(
            |(k, v)| *k == "grant_type" && *v == "urn:ietf:params:oauth:grant-type:jwt-bearer"
        ));
        assert!(form
            .iter()
            .any(|(k, v)| *k == "assertion" && v.split('.').count() == 3));
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(HttpResponse {
            status: 200,
            body: json!({
                "access_token": format!("{}-{n}", self.token_prefix),
                "expires_in": self.expires_in,
                "token_type": "Bearer"
            })
            .to_string(),
        })
    }
}

struct RecordedRequest {
    method: String,
    url: String,
    bearer: String,
    body: Option<String>,
}

struct FakeGceHttp {
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    responses: Arc<Mutex<Vec<HttpResponse>>>,
}

impl FakeGceHttp {
    fn with_responses(responses: Vec<HttpResponse>) -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(responses)),
        }
    }
}

impl GceHttp for FakeGceHttp {
    fn request(
        &self,
        method: &str,
        url: &str,
        bearer: &str,
        body: Option<&str>,
    ) -> Result<HttpResponse, GcpError> {
        self.requests.lock().unwrap().push(RecordedRequest {
            method: method.to_string(),
            url: url.to_string(),
            bearer: bearer.to_string(),
            body: body.map(String::from),
        });
        let mut queue = self.responses.lock().unwrap();
        if queue.is_empty() {
            Ok(HttpResponse {
                status: 200,
                body: "{}".to_string(),
            })
        } else {
            Ok(queue.remove(0))
        }
    }
}

struct StaticToken(String);

impl TokenProvider for StaticToken {
    fn access_token(&self) -> Result<String, GcpError> {
        Ok(self.0.clone())
    }
}

struct FakeClient {
    calls: Mutex<Vec<String>>,
    vm: Mutex<Option<VmInfo>>,
    serial: String,
}

impl FakeClient {
    fn new(vm: Option<VmInfo>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            vm: Mutex::new(vm),
            serial: String::new(),
        }
    }
}

impl GcpClient for FakeClient {
    fn create(&self, cfg: &GcpVmConfig, _ssh_pub_key: &str) -> Result<(), GcpError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("create:{}", cfg.instance_name));
        Ok(())
    }

    fn get(&self, cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("get:{}", cfg.instance_name));
        Ok(self.vm.lock().unwrap().clone())
    }

    fn start(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("start:{}", cfg.instance_name));
        Ok(())
    }

    fn stop(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("stop:{}", cfg.instance_name));
        Ok(())
    }

    fn delete(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("delete:{}", cfg.instance_name));
        Ok(())
    }

    fn serial_port_1(&self, _cfg: &GcpVmConfig) -> Result<String, GcpError> {
        Ok(self.serial.clone())
    }

    fn ensure_ssh_firewall(&self, _cfg: &GcpVmConfig) -> Result<(), GcpError> {
        self.calls.lock().unwrap().push("firewall".to_string());
        Ok(())
    }
}

struct FakeSsh;

impl SshTransport for FakeSsh {
    fn ensure_keypair(&self, _paths: &SshPaths) -> Result<String, GcpError> {
        Ok(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKeyForPrwDevUnitTestsOnly123456 prw-dev-gcp"
                .to_string(),
        )
    }

    fn exec(
        &self,
        _paths: &SshPaths,
        _host: &str,
        _remote_cmd: &str,
    ) -> Result<SshOutput, GcpError> {
        Ok(SshOutput {
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn exec_with_stdin(
        &self,
        _paths: &SshPaths,
        _host: &str,
        _remote_cmd: &str,
        _stdin_bytes: &[u8],
    ) -> Result<SshOutput, GcpError> {
        Ok(SshOutput {
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

fn test_rsa_sa_json() -> (String, KeyPair) {
    let kp = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = AsDer::<Pkcs8V1Der<'static>>::as_der(&kp).unwrap();
    let b64 = STANDARD.encode(der.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----\n");
    let raw = json!({
        "type": "service_account",
        "project_id": "prw-test-project",
        "client_email": "prw-check@prw-test-project.iam.gserviceaccount.com",
        "private_key": pem,
        "token_uri": OAUTH_TOKEN_URL
    })
    .to_string();
    (raw, kp)
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("gcp-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn rs256_jwt_signs_verifies_and_caches_oauth_token_until_expiry() {
    let (sa_json, kp) = test_rsa_sa_json();
    let sa = ServiceAccountKey::parse(&sa_json).unwrap();
    let now = 1_798_000_000;
    let jwt = sign_rs256_jwt(&sa, COMPUTE_SCOPE, now).unwrap();
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);

    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(header["alg"], "RS256");
    assert_eq!(header["typ"], "JWT");

    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert_eq!(claims["iss"], sa.client_email);
    assert_eq!(claims["scope"], COMPUTE_SCOPE);
    assert_eq!(claims["aud"], OAUTH_TOKEN_URL);
    assert_eq!(claims["iat"], now);
    assert_eq!(claims["exp"], now + 3600);

    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
    let verifier = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, kp.public_key().as_ref());
    verifier
        .verify(signing_input.as_bytes(), &sig_bytes)
        .expect("RS256 signature must verify with RSA public key");

    let store = FakeSecretStore::default();
    KeyStore::new(store.clone()).save(&sa_json).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let http = FakeAuthHttp {
        calls: Arc::clone(&calls),
        token_prefix: "tok".to_string(),
        expires_in: 300,
    };
    let clock = FakeClock::at(now);
    let cache = TokenCache::new(store, http, clock.handle());

    let first = cache.access_token().unwrap();
    assert_eq!(first, "tok-1");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    clock.advance(120);
    assert_eq!(cache.access_token().unwrap(), "tok-1");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    clock.advance(130);
    assert_eq!(cache.access_token().unwrap(), "tok-2");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn keychain_store_saves_reads_clears_and_writes_no_secret_to_disk() {
    let dir = temp_dir("keychain");
    let (sa_json, _) = test_rsa_sa_json();
    let store = FakeSecretStore::default();
    let ks = KeyStore::new(store.clone());

    assert!(!ks.has_key());
    assert!(ks.load().unwrap().is_none());

    let saved = ks.save(&sa_json).unwrap();
    assert_eq!(
        saved.client_email,
        "prw-check@prw-test-project.iam.gserviceaccount.com"
    );
    assert!(ks.has_key());
    assert_eq!(
        store
            .get(SERVICE_GCP_SA, ACCOUNT_GCP_SA)
            .unwrap()
            .as_deref(),
        Some(sa_json.as_str())
    );
    assert!(ks.load().unwrap().is_some());
    assert!(!format!("{saved:?}").contains("BEGIN PRIVATE KEY"));

    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

    ks.clear().unwrap();
    assert!(!ks.has_key());
    assert!(ks.load().unwrap().is_none());
}

#[test]
fn gce_create_payload_and_firewall_enforce_security_spot_and_startup_timer() {
    assert_eq!(GcpVmConfig::default().machine_type, "c2d-standard-16");
    let cfg = GcpVmConfig {
        enabled: true,
        project: "my-prw-project".to_string(),
        zone: "us-central1-a".to_string(),
        instance_name: "prw-linux-check".to_string(),
        machine_type: "c2d-standard-16".to_string(),
        spot: true,
        disk_gb: 100,
        idle_minutes: 10,
        monthly_cap_usd: 80.0,
    };
    let ssh_pub = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKeyForPrwDevUnitTestsOnly123456 prw";
    let http = FakeGceHttp::with_responses(vec![
        HttpResponse {
            status: 404,
            body: "{}".to_string(),
        },
        HttpResponse {
            status: 200,
            body: "{}".to_string(),
        },
        HttpResponse {
            status: 200,
            body: "{}".to_string(),
        },
    ]);
    let requests = Arc::clone(&http.requests);
    let client = ComputeClient::new(http, StaticToken("bearer-1".to_string()));

    client.ensure_ssh_firewall(&cfg).unwrap();
    client.create(&cfg, ssh_pub).unwrap();

    let recorded = requests.lock().unwrap();
    assert_eq!(recorded.len(), 3);

    assert_eq!(recorded[0].method, "GET");
    assert!(recorded[0]
        .url
        .ends_with(&format!("/firewalls/{FIREWALL_RULE_NAME}")));
    assert_eq!(recorded[0].bearer, "bearer-1");

    assert_eq!(recorded[1].method, "POST");
    let fw: Value = serde_json::from_str(recorded[1].body.as_deref().unwrap()).unwrap();
    assert_eq!(
        fw["allowed"],
        json!([{"IPProtocol": "tcp", "ports": ["22"]}])
    );
    assert_eq!(fw["direction"], "INGRESS");
    assert!(fw["description"]
        .as_str()
        .unwrap()
        .contains("managed-by: pr-watch-dev"));

    assert_eq!(recorded[2].method, "POST");
    let body: Value = serde_json::from_str(recorded[2].body.as_deref().unwrap()).unwrap();
    let expected_labels = json!({
        "managed-by": "pr-watch-dev",
        "component": "linux-check"
    });
    assert_eq!(body["labels"], expected_labels);
    assert_eq!(body["serviceAccounts"], json!([]));
    assert_eq!(body["scheduling"]["provisioningModel"], "SPOT");
    assert_eq!(body["disks"][0]["autoDelete"], json!(true));
    assert_eq!(body["disks"][0]["diskSizeGb"], Value::Null);
    assert_eq!(body["disks"][0]["initializeParams"]["diskSizeGb"], "100");
    assert_eq!(
        body["disks"][0]["initializeParams"]["labels"],
        expected_labels
    );
    assert!(body["disks"][0]["initializeParams"]["diskType"]
        .as_str()
        .unwrap()
        .ends_with("/pd-ssd"));

    let items = body["metadata"]["items"].as_array().unwrap();
    let ssh_item = items.iter().find(|i| i["key"] == "ssh-keys").unwrap();
    assert!(ssh_item["value"].as_str().unwrap().contains(ssh_pub));
    let startup = items.iter().find(|i| i["key"] == "startup-script").unwrap()["value"]
        .as_str()
        .unwrap();
    assert!(startup.contains("1.99.1"));
    assert!(startup.contains("gdb"));
    assert!(startup.contains("ppa:git-core/ppa"));
    assert!(startup.contains("software-properties-common"));
    assert!(startup.contains("cargo-nextest"));
    let syntax = std::process::Command::new("bash")
        .args(["-n", "-c", startup])
        .output()
        .unwrap();
    assert!(
        syntax.status.success(),
        "startup_script bash syntax error: {}",
        String::from_utf8_lossy(&syntax.stderr)
    );
    assert!(startup.contains("OnUnitActiveSec=2min"));
    assert!(startup.contains("LIMIT_SECS=780"));
    assert!(startup.contains("/sbin/poweroff"));
    assert!(startup.contains("/var/lib/prw-check/stubs/win-ar"));
    assert!(!startup.contains("cat >/var/lib/prw-check/stubs/ar "));
    assert!(startup.contains("/var/lib/prw-check/stubs/claude"));
    assert!(startup.contains("/var/lib/prw-check/stubs/agy"));
}

#[test]
fn gce_delete_removes_instance_and_ssh_firewall_rule() {
    let cfg = GcpVmConfig {
        enabled: true,
        project: "my-prw-project".to_string(),
        zone: "europe-west4-a".to_string(),
        instance_name: "prw-linux-check".to_string(),
        ..GcpVmConfig::default()
    };
    let http = FakeGceHttp::with_responses(vec![
        HttpResponse {
            status: 200,
            body: "{}".to_string(),
        },
        HttpResponse {
            status: 404,
            body: "{}".to_string(),
        },
    ]);
    let requests = Arc::clone(&http.requests);
    let client = ComputeClient::new(http, StaticToken("bearer-2".to_string()));

    client.delete(&cfg).unwrap();

    let recorded = requests.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].method, "DELETE");
    assert!(recorded[0]
        .url
        .ends_with("/zones/europe-west4-a/instances/prw-linux-check"));
    assert_eq!(recorded[1].method, "DELETE");
    assert!(recorded[1]
        .url
        .ends_with(&format!("/global/firewalls/{FIREWALL_RULE_NAME}")));
}

#[test]
fn serial_port_parser_pins_ed25519_host_key_and_ssh_argv_has_strict_flags() {
    let dir = temp_dir("ssh");
    let paths = SshPaths::in_state(&dir);
    let serial = "\
[    4.210] cloud-init starting
PRW-HOST-KEY: ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHostPublicKeyPayload1234567890ABCDEF root@prw-vm
[    5.001] ready
";
    let key = SystemSsh::parse_ed25519_host_key(serial).expect("ed25519 key parsed");
    assert_eq!(
        key,
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHostPublicKeyPayload1234567890ABCDEF"
    );

    SystemSsh::write_known_hosts(&paths.known_hosts, "34.120.1.5", &key).unwrap();
    let written = fs::read_to_string(&paths.known_hosts).unwrap();
    assert_eq!(written, format!("34.120.1.5 {key}\n"));

    let argv = SystemSsh::build_ssh_args(&paths, "34.120.1.5", Some("echo ok"));
    assert!(argv.iter().any(|a| a == "StrictHostKeyChecking=yes"));
    assert!(argv
        .iter()
        .any(|a| a == &format!("UserKnownHostsFile={}", paths.known_hosts.display())));
    assert!(argv.iter().any(|a| a == "ForwardAgent=no"));
    assert!(argv.iter().any(|a| a == "ControlMaster=auto"));
    assert!(argv.iter().any(|a| a == "ControlPersist=10m"));
    assert!(argv.iter().any(|a| a == "prw@34.120.1.5"));
    assert_eq!(argv.last().map(String::as_str), Some("echo ok"));
}

#[test]
fn spend_guard_blocks_at_cap_and_rolls_over_on_new_calendar_month() {
    let dec = 1_798_243_200;
    let jan = 1_798_761_600;
    let cfg = GcpVmConfig {
        project: "prw-test".to_string(),
        monthly_cap_usd: 80.0,
        ..GcpVmConfig::default()
    };
    let mut state = GcpVmState {
        month: GcpVmState::month_key(dec),
        active_seconds: 100_000,
        disk_gb_months: 50.0,
        estimated_usd: 80.0,
        budget_reached: true,
        ..GcpVmState::default()
    };

    let err = SpendGuard::check_budget(&state, &cfg, dec).unwrap_err();
    assert!(matches!(
        err,
        GcpError::BudgetReached {
            spent_usd,
            cap_usd
        } if (spent_usd - 80.0).abs() < 0.001 && (cap_usd - 80.0).abs() < 0.001
    ));

    assert!(SpendGuard::check_budget(&state, &cfg, jan).is_ok());
    assert!(state.rollover_if_needed(jan));
    assert_eq!(state.month, GcpVmState::month_key(jan));
    assert_eq!(state.active_seconds, 0);
    assert!((state.estimated_usd - 0.0).abs() < 0.0001);
    assert!(!state.budget_reached);
}

#[test]
fn cli_dispatches_status_create_start_stop_delete_and_enforces_budget() {
    let dir = temp_dir("cli");
    let cfg = GcpVmConfig {
        enabled: true,
        project: "prw-test".to_string(),
        monthly_cap_usd: 50.0,
        ..GcpVmConfig::default()
    };
    cfg.save(&dir).unwrap();

    let client = FakeClient::new(Some(VmInfo {
        name: "prw-linux-check".to_string(),
        status: VmStatus::Running,
        external_ip: Some("34.10.20.30".to_string()),
        preempted: false,
    }));
    let secrets = FakeSecretStore::default();
    let clock = FakeClock::at(1_798_243_200);
    let cmd = GcpCmd {
        state_dir: &dir,
        client: &client,
        ssh: &FakeSsh,
        secrets: &secrets,
        clock: &clock,
    };

    let status = cmd.run(&["status".to_string()]).unwrap();
    assert!(status.contains("Running"));
    assert!(status.contains("34.10.20.30"));

    cmd.run(&["create".to_string()]).unwrap();
    cmd.run(&["start".to_string()]).unwrap();
    clock.advance(600);
    cmd.run(&["stop".to_string()]).unwrap();
    cmd.run(&["delete".to_string()]).unwrap();

    let calls = client.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            "get:prw-linux-check",
            "firewall",
            "create:prw-linux-check",
            "start:prw-linux-check",
            "stop:prw-linux-check",
            "delete:prw-linux-check"
        ]
    );

    let mut capped = GcpVmState::load(&dir).unwrap();
    capped.month = GcpVmState::month_key(clock.now_secs());
    capped.estimated_usd = 50.0;
    capped.budget_reached = true;
    capped.save(&dir).unwrap();

    assert!(cmd.run(&["start".to_string()]).is_err());
    assert!(cmd.run(&["create".to_string()]).is_err());
}

#[test]
fn reqwest_empty_post_sends_content_length_zero() {
    use prw_dev::gcp::client::ReqwestGceHttp;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let n = stream.read(&mut buf).unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        req
    });

    let http = ReqwestGceHttp::new().unwrap();
    let url = format!("http://{addr}/projects/p/zones/z/instances/i/stop");
    let resp = http.request("POST", &url, "tok", None).unwrap();
    assert_eq!(resp.status, 200);

    let raw = server.join().unwrap().to_ascii_lowercase();
    assert!(
        raw.contains("content-length: 0"),
        "empty POST must send Content-Length: 0, saw:\n{raw}"
    );
}

#[test]
fn gce_create_polls_zone_operation_and_propagates_operation_error() {
    let cfg = GcpVmConfig {
        enabled: true,
        project: "my-prw-project".to_string(),
        zone: "europe-west4-a".to_string(),
        instance_name: "prw-linux-check".to_string(),
        ..GcpVmConfig::default()
    };
    let http = FakeGceHttp::with_responses(vec![
        HttpResponse {
            status: 200,
            body: json!({
                "name": "operation-123",
                "status": "RUNNING"
            })
            .to_string(),
        },
        HttpResponse {
            status: 200,
            body: json!({
                "name": "operation-123",
                "status": "DONE",
                "httpErrorStatusCode": 403,
                "error": {
                    "errors": [{
                        "code": "QUOTA_EXCEEDED",
                        "message": "Quota 'C2_CPUS' exceeded. Limit: 8.0"
                    }]
                }
            })
            .to_string(),
        },
    ]);
    let requests = Arc::clone(&http.requests);
    let client = ComputeClient::new(http, StaticToken("bearer-op".to_string()));

    let err = client
        .create(
            &cfg,
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKeyForPrwDevUnitTestsOnly123456 prw",
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("403"), "{msg}");
    assert!(msg.contains("QUOTA_EXCEEDED"), "{msg}");

    let recorded = requests.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[1].method, "GET");
    assert!(recorded[1]
        .url
        .ends_with("/zones/europe-west4-a/operations/operation-123"));
}

#[test]
fn gcp_http_error_summarizes_html_and_json_bodies() {
    let html_err = GcpError::Http {
        status: 411,
        body: "<!DOCTYPE html><html lang=en><style>*{margin:0}</style><title>Error 411 (Length Required)</title><p><b>411.</b> POST requests require a <code>Content-length</code> header.</p></html>".to_string(),
    };
    let rendered = html_err.to_string();
    assert!(!rendered.contains("<style>"), "{rendered}");
    assert!(!rendered.contains("margin:0"), "{rendered}");
    assert!(rendered.contains("Content-length"), "{rendered}");
    assert!(rendered.len() <= 230, "{rendered}");

    let json_err = GcpError::Http {
        status: 400,
        body: json!({
            "error": {
                "code": 400,
                "message": "Invalid machine type"
            }
        })
        .to_string(),
    };
    assert_eq!(
        json_err.to_string(),
        "GCP API HTTP 400: Invalid machine type"
    );
}

struct ScriptStore(String);

impl SecretStore for ScriptStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, GcpError> {
        prw_dev::gcp::auth::SystemStore::get_with(&self.0, service, account)
    }

    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), GcpError> {
        prw_dev::gcp::auth::SystemStore::put_with(&self.0, service, account, value)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), GcpError> {
        prw_dev::gcp::auth::SystemStore::delete_with(&self.0, service, account)
    }
}

#[test]
fn system_store_round_trips_pretty_2_4kb_gcp_service_account_json_without_security_i_truncation() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("system-store-roundtrip");
    let store_file = dir.join("entry.txt");
    let security = dir.join("fake-security.sh");
    let script = format!(
        r#"#!/bin/sh
set -eu
STORE="{store}"
if [ "${{1:-}}" = "-i" ]; then
  echo "security: interactive -i must not be used for large secrets" >&2
  exit 1
fi
case "${{1:-}}" in
  add-generic-password)
    shift
    val=""
    hex=""
    while [ $# -gt 0 ]; do
      case "$1" in
        -w) val="$2"; shift 2 ;;
        -X) hex="$2"; shift 2 ;;
        -U) shift ;;
        -s|-a) shift 2 ;;
        *) shift ;;
      esac
    done
    if [ -n "$hex" ]; then
      printf '%s' "$hex" > "$STORE"
    else
      printf '%s' "$val" > "$STORE"
    fi
    ;;
  find-generic-password)
    if [ ! -f "$STORE" ]; then
      echo "security: SecKeychainSearchCopyNext: The specified item could not be found in the keychain." >&2
      exit 44
    fi
    cat "$STORE"
    ;;
  delete-generic-password)
    rm -f "$STORE"
    ;;
  *)
    echo "security: unknown command $1" >&2
    exit 1
    ;;
esac
"#,
        store = store_file.display()
    );
    fs::write(&security, script).unwrap();
    fs::set_permissions(&security, fs::Permissions::from_mode(0o755)).unwrap();

    let kp = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = AsDer::<Pkcs8V1Der<'static>>::as_der(&kp).unwrap();
    let b64 = STANDARD.encode(der.as_ref());
    let wrapped: String = b64
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{wrapped}\n-----END PRIVATE KEY-----\n");
    let pretty = serde_json::to_string_pretty(&json!({
        "type": "service_account",
        "project_id": "prw-realistic-project-123456",
        "private_key_id": "0123456789abcdef0123456789abcdef01234567",
        "private_key": pem,
        "client_email": "prw-linux-check@prw-realistic-project-123456.iam.gserviceaccount.com",
        "client_id": "109876543210987654321",
        "auth_uri": "https://accounts.google.com/o/oauth2/auth",
        "token_uri": OAUTH_TOKEN_URL,
        "auth_provider_x509_cert_url": "https://www.googleapis.com/oauth2/v1/certs",
        "client_x509_cert_url": "https://www.googleapis.com/robot/v1/metadata/x509/prw-linux-check%40prw-realistic-project-123456.iam.gserviceaccount.com",
        "universe_domain": "googleapis.com"
    }))
    .unwrap();
    assert!(
        pretty.len() >= 2200,
        "realistic GCP SA JSON should be ~2.4 KB, got {} bytes",
        pretty.len()
    );

    let ks = KeyStore::new(ScriptStore(security.display().to_string()));
    let saved = ks.save(&pretty).unwrap();
    assert_eq!(
        saved.client_email,
        "prw-linux-check@prw-realistic-project-123456.iam.gserviceaccount.com"
    );
    let stored = fs::read_to_string(&store_file).unwrap();
    assert!(
        !stored.contains('\n'),
        "stored JSON must be compacted to one line"
    );

    let loaded = ks.load().unwrap().expect("round-trip key loaded");
    assert_eq!(loaded.client_email, saved.client_email);
    assert_eq!(loaded.project_id, saved.project_id);
    assert_eq!(loaded.private_key, saved.private_key);
    assert!(sign_rs256_jwt(&loaded, COMPUTE_SCOPE, 1_798_000_000).is_ok());

    let legacy_hex = pretty.as_bytes().iter().fold(String::new(), |mut out, b| {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{b:02x}"));
        out
    });
    fs::write(&store_file, &legacy_hex).unwrap();
    let legacy_loaded = ks.load().unwrap().expect("legacy hex entry decoded");
    assert_eq!(legacy_loaded.client_email, saved.client_email);

    ks.clear().unwrap();
    assert!(ks.load().unwrap().is_none());
    let _ = fs::remove_dir_all(&dir);
}
