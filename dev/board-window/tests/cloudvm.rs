use crate::common;
use crate::paneswidth::draw_card;
use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use eframe::egui::accesskit::Role;
use egui_kittest::kittest::{By, Queryable};
use prw_dev::gcp::auth::{SecretStore, ACCOUNT_GCP_SA, SERVICE_GCP_SA};
use prw_dev::gcp::config::GcpVmConfig;
use prw_dev::gcp::state::{GcpVmSnap, GcpVmState, VmStatus};
use prw_dev::gcp::GcpError;
use prw_dev::panes::{DevCard, SettingsTab};
use prw_dev::{Board, Recorder};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct FakeSecretStore {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl FakeSecretStore {
    fn get_sa(&self) -> Option<String> {
        self.entries
            .lock()
            .unwrap()
            .get(&(SERVICE_GCP_SA.to_string(), ACCOUNT_GCP_SA.to_string()))
            .cloned()
    }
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

fn test_sa_json() -> String {
    let kp = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = AsDer::<Pkcs8V1Der<'static>>::as_der(&kp).unwrap();
    let b64 = STANDARD.encode(der.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----\n");
    json!({
        "type": "service_account",
        "project_id": "prw-test-project",
        "client_email": "prw-check@prw-test-project.iam.gserviceaccount.com",
        "private_key": pem
    })
    .to_string()
}

fn wait_until(mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(check(), "timed out waiting for async board job");
}

#[test]
fn cloud_vm_tab_renders_defaults_status_and_billing_note() {
    let read = common::saved();
    let board = Board::new(read);
    let mut h = draw_card(DevCard::BuildSettings, 520.0, board);

    h.get(By::new().role(Role::Tab).label("Cloud VM")).click();
    common::settle(&mut h);
    assert_eq!(h.state().settings_tab, SettingsTab::CloudVm);

    assert_eq!(h.state().cloud_vm.machine_type, "c3-standard-16");
    assert_eq!(h.state().cloud_vm.zone, "us-central1-a");
    assert_eq!(h.state().cloud_vm.disk_gb, "100");
    assert_eq!(h.state().cloud_vm.idle_minutes, "10");
    assert_eq!(h.state().cloud_vm.monthly_cap_usd, "80");

    let texts = common::texts_and_dots(&h).0;
    let joined: Vec<&str> = texts.iter().map(|t| t.words.as_str()).collect();
    assert!(joined.iter().any(|w| w.contains("Not created")));
    assert!(joined.iter().any(|w| w.contains("$0.00 / $80.00")));
    assert!(joined.iter().any(|w| w.contains("No key")));
    assert!(joined
        .iter()
        .any(|w| w.contains("GCP Billing budget alert") && w.contains("st4s1k/pr-watch")));
}

#[test]
fn editing_config_fields_dispatches_save_and_snapshot_reload_reflects_values() {
    let recorder = Arc::new(Recorder::new());
    let mut board = Board::running(common::saved(), Arc::clone(&recorder) as Arc<_>);
    board.settings_tab = SettingsTab::CloudVm;
    let mut h = draw_card(DevCard::BuildSettings, 520.0, board);

    h.get(By::new().role(Role::Switch).label("Enable GCP VM"))
        .click();
    common::settle(&mut h);
    h.get(By::new().role(Role::Switch).label("Spot VM")).click();
    common::settle(&mut h);
    h.get(By::new().role(Role::ComboBox).label("Zone")).click();
    common::settle(&mut h);
    h.get(By::new().role(Role::Button).label("europe-west4-a"))
        .click();
    common::settle(&mut h);

    wait_until(|| recorder.calls().len() >= 3);
    let calls = recorder.calls();
    assert!(calls.contains(&"gcp set enabled true".to_string()));
    assert!(calls.contains(&"gcp set spot false".to_string()));
    assert!(calls.contains(&"gcp set zone europe-west4-a".to_string()));

    let mut updated = common::saved();
    updated["gcp_vm"] = json!(GcpVmSnap {
        config: GcpVmConfig {
            enabled: true,
            project: "saved-proj".to_string(),
            zone: "europe-west4-a".to_string(),
            instance_name: "my-runner".to_string(),
            machine_type: "c3-standard-8".to_string(),
            spot: false,
            disk_gb: 200,
            idle_minutes: 15,
            monthly_cap_usd: 120.0,
        },
        state: GcpVmState {
            status: VmStatus::Running,
            external_ip: Some("34.55.66.77".to_string()),
            estimated_usd: 12.5,
            ..GcpVmState::default()
        },
        has_key: true,
    });
    h.state_mut().snap = Arc::new(prw_dev::snapshot::Snapshot::of(&updated));
    common::settle(&mut h);

    assert_eq!(h.state().cloud_vm.project, "saved-proj");
    assert_eq!(h.state().cloud_vm.zone, "europe-west4-a");
    assert_eq!(h.state().cloud_vm.machine_type, "c3-standard-8");
    assert_eq!(h.state().cloud_vm.disk_gb, "200");
    let texts = common::texts_and_dots(&h).0;
    assert!(texts.iter().any(|t| t.words.contains("34.55.66.77")));
    assert!(texts.iter().any(|t| t.words.contains("$12.50 / $120.00")));
}

#[test]
fn save_and_clear_key_dispatch_to_store_clear_input_and_never_expose_secret() {
    let store = Arc::new(FakeSecretStore::default());
    let sa = test_sa_json();
    let mut board = Board::new(common::saved()).with_gcp_store(Arc::clone(&store) as Arc<_>);
    board.settings_tab = SettingsTab::CloudVm;
    board.cloud_vm.key_input = sa.clone();
    let mut h = draw_card(DevCard::BuildSettings, 520.0, board);

    h.get(By::new().role(Role::Button).label("Save key"))
        .click();
    common::settle(&mut h);

    assert_eq!(h.state().cloud_vm.key_input, "");
    wait_until(|| store.get_sa().is_some());
    assert_eq!(store.get_sa().as_deref(), Some(sa.as_str()));

    h.state_mut().take();
    common::settle(&mut h);

    let texts = common::texts_and_dots(&h).0;
    assert!(texts.iter().any(|t| t.words == "Key saved"));
    assert!(!texts
        .iter()
        .any(|t| t.words.contains("BEGIN PRIVATE KEY") || t.words.contains(&sa)));

    h.get(By::new().role(Role::Button).label("Clear key"))
        .click();
    common::settle(&mut h);
    wait_until(|| store.get_sa().is_none());
    h.state_mut().take();
    common::settle(&mut h);

    let texts_after = common::texts_and_dots(&h).0;
    assert!(texts_after.iter().any(|t| t.words == "No key"));
}

#[test]
fn cap_reached_renders_warning_badge() {
    let mut read = common::saved();
    read["gcp_vm"] = json!(GcpVmSnap {
        config: GcpVmConfig {
            monthly_cap_usd: 80.0,
            ..GcpVmConfig::default()
        },
        state: GcpVmState {
            estimated_usd: 82.0,
            budget_reached: true,
            ..GcpVmState::default()
        },
        has_key: true,
    });
    let mut board = Board::new(read);
    board.settings_tab = SettingsTab::CloudVm;
    let h = draw_card(DevCard::BuildSettings, 520.0, board);
    let texts = common::texts_and_dots(&h).0;
    assert!(texts.iter().any(|t| t.words == "Cap reached"));
}

#[test]
fn vm_action_buttons_dispatch_asynchronously_with_pending_state_and_delete_requires_confirm() {
    let recorder = Arc::new(Recorder::new());
    let mut board = Board::running(common::saved(), Arc::clone(&recorder) as Arc<_>);
    board.settings_tab = SettingsTab::CloudVm;
    let mut h = draw_card(DevCard::BuildSettings, 520.0, board);

    let hold = recorder.hold();
    h.get(By::new().role(Role::Button).label("Test & create"))
        .click();
    common::settle(&mut h);
    let texts = common::texts_and_dots(&h).0;
    assert!(
        texts.iter().any(|t| t.words.contains("Creating")),
        "expected pending marker in next frame"
    );
    drop(hold);
    wait_until(|| recorder.calls().contains(&"gcp create".to_string()));
    h.state_mut().take();
    common::settle(&mut h);

    h.get(By::new().role(Role::Button).label("Start")).click();
    common::settle(&mut h);
    wait_until(|| recorder.calls().contains(&"gcp start".to_string()));
    h.state_mut().take();
    common::settle(&mut h);

    h.get(By::new().role(Role::Button).label("Stop")).click();
    common::settle(&mut h);
    wait_until(|| recorder.calls().contains(&"gcp stop".to_string()));
    h.state_mut().take();
    common::settle(&mut h);

    h.get(By::new().role(Role::Button).label("Delete VM"))
        .click();
    common::settle(&mut h);
    assert!(
        !recorder.calls().contains(&"gcp delete".to_string()),
        "Delete VM must not dispatch before confirm click"
    );

    let hold_del = recorder.hold();
    h.get(By::new().role(Role::Button).label("Confirm delete"))
        .click();
    common::settle(&mut h);
    let del_texts = common::texts_and_dots(&h).0;
    assert!(del_texts.iter().any(|t| t.words.contains("Deleting")));
    drop(hold_del);
    wait_until(|| recorder.calls().contains(&"gcp delete".to_string()));
}
