use super::auth::{AuthHttp, HttpResponse, TokenProvider};
use super::config::GcpVmConfig;
use super::ssh::SSH_USER;
use super::state::VmStatus;
use super::GcpError;
use crate::ship::cargo::Cargo;
use serde_json::{json, Value};
use std::time::Duration;

pub const COMPUTE_API_BASE: &str = "https://compute.googleapis.com/compute/v1";
pub const VM_NETWORK_TAG: &str = "prw-linux-check";
pub const FIREWALL_RULE_NAME: &str = "prw-linux-check-ssh";
pub const RESOURCE_LABEL_MANAGED_BY: &str = "pr-watch-dev";
pub const RESOURCE_LABEL_COMPONENT: &str = "linux-check";
pub const REMOTE_ROOT: &str = "/var/lib/prw-check";
pub const REMOTE_HEARTBEAT: &str = "/var/lib/prw-check/heartbeat";
pub const REMOTE_TARGET_DIR: &str = "/var/lib/prw-check/target";
pub const REMOTE_TARGET_APP: &str = "/var/lib/prw-check/target-app";
pub const REMOTE_TARGET_DEV: &str = "/var/lib/prw-check/target-dev";
pub const REMOTE_TARGET_SLOT: &str = "/var/lib/prw-check/target-slot";
pub const REMOTE_TARGET_TB: &str = "/var/lib/prw-check/target-tb";
pub const REMOTE_TARGET_DIRS: [&str; 4] = [
    REMOTE_TARGET_APP,
    REMOTE_TARGET_DEV,
    REMOTE_TARGET_SLOT,
    REMOTE_TARGET_TB,
];
pub const REMOTE_STUBS_DIR: &str = "/var/lib/prw-check/stubs";
pub const REMOTE_REPO_APP: &str = "/var/lib/prw-check/pr-watch.git";
pub const REMOTE_REPO_DEV: &str = "/var/lib/prw-check/pr-watch-dev.git";

pub fn scrub_poisoned_static_libs_snippet(target_dirs: &[&str]) -> String {
    let dirs = target_dirs
        .iter()
        .map(|dir| format!("'{}'", dir.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "for t in {dirs}; do \
         for d in \"$t\"/debug/build/*; do \
         [ -f \"$d/output\" ] || continue; \
         while IFS= read -r line || [ -n \"$line\" ]; do \
         case \"$line\" in \
         cargo:rustc-link-lib=static=*|cargo::rustc-link-lib=static=*|cargo:rustc-link-lib=static:*=*|cargo::rustc-link-lib=static:*=*) \
         lib=\"${{line##*=}}\"; lib=\"${{lib%%:*}}\"; \
         if [ -n \"$lib\" ] && [ ! -s \"$d/out/lib${{lib}}.a\" ]; then rm -rf \"$d\"; break; fi ;; \
         esac; \
         done < \"$d/output\"; \
         done; \
         done"
    )
}

pub fn stubs_setup_snippet() -> String {
    let target_dirs = REMOTE_TARGET_DIRS.join(" ");
    let scrub = scrub_poisoned_static_libs_snippet(&REMOTE_TARGET_DIRS);
    format!(
        "mkdir -p {REMOTE_STUBS_DIR}\n\
         rm -f {REMOTE_STUBS_DIR}/ar\n\
         if [ -d {REMOTE_TARGET_DIR} ]; then if [ ! -e {REMOTE_TARGET_DEV} ]; then mv {REMOTE_TARGET_DIR} {REMOTE_TARGET_DEV}; else rm -rf {REMOTE_TARGET_DIR}; fi; fi\n\
         mkdir -p {target_dirs}\n\
         {scrub}\n\
         if [ ! -x {REMOTE_STUBS_DIR}/win-ar ]; then printf '#!/bin/sh\\nfor a in \"$@\"; do case \"$a\" in -out:*) : > \"${{a#-out:}}\" ;; esac; done\\nexit 0\\n' > {REMOTE_STUBS_DIR}/win-ar && chmod +x {REMOTE_STUBS_DIR}/win-ar; fi\n\
         if [ ! -x {REMOTE_STUBS_DIR}/claude ]; then printf '#!/bin/sh\\nexit 0\\n' > {REMOTE_STUBS_DIR}/claude && chmod +x {REMOTE_STUBS_DIR}/claude; fi\n\
         if [ ! -x {REMOTE_STUBS_DIR}/agy ]; then printf '#!/bin/sh\\necho \"stub\"\\nexit 0\\n' > {REMOTE_STUBS_DIR}/agy && chmod +x {REMOTE_STUBS_DIR}/agy; fi"
    )
}

pub fn checkout_snippet(bare_repo: &str, dest_dir: &str, sha: &str) -> String {
    format!(
        "git clone -q --shared --no-checkout {bare_repo} {dest_dir} && git -C {dest_dir} checkout -q --detach {sha}"
    )
}
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

pub trait GceHttp: Send + Sync {
    fn request(
        &self,
        method: &str,
        url: &str,
        bearer: &str,
        body: Option<&str>,
    ) -> Result<HttpResponse, GcpError>;
}

pub struct ReqwestGceHttp {
    client: reqwest::blocking::Client,
}

impl ReqwestGceHttp {
    pub fn new() -> Result<Self, GcpError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|err| GcpError::Network(err.to_string()))?;
        Ok(Self { client })
    }
}

impl AuthHttp for ReqwestGceHttp {
    fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<HttpResponse, GcpError> {
        let encoded = form
            .iter()
            .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let resp = self
            .client
            .post(url)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(encoded)
            .send()
            .map_err(|err| GcpError::Network(err.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp
            .text()
            .map_err(|err| GcpError::Network(err.to_string()))?;
        Ok(HttpResponse { status, body })
    }
}

fn form_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

impl GceHttp for ReqwestGceHttp {
    fn request(
        &self,
        method: &str,
        url: &str,
        bearer: &str,
        body: Option<&str>,
    ) -> Result<HttpResponse, GcpError> {
        let parsed = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|err| GcpError::Invalid(err.to_string()))?;
        let needs_empty_body = matches!(
            parsed,
            reqwest::Method::POST | reqwest::Method::PUT | reqwest::Method::PATCH
        );
        let mut req = self.client.request(parsed, url).bearer_auth(bearer);
        if let Some(payload) = body {
            req = req
                .header("content-type", "application/json")
                .body(payload.to_string());
        } else if needs_empty_body {
            req = req.header("content-length", "0").body(String::new());
        }
        let resp = req
            .send()
            .map_err(|err| GcpError::Network(err.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .map_err(|err| GcpError::Network(err.to_string()))?;
        Ok(HttpResponse { status, body: text })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmInfo {
    pub name: String,
    pub status: VmStatus,
    pub external_ip: Option<String>,
    pub preempted: bool,
}

pub trait GcpClient: Send + Sync {
    fn create(&self, cfg: &GcpVmConfig, ssh_pub_key: &str) -> Result<(), GcpError>;
    fn get(&self, cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError>;
    fn start(&self, cfg: &GcpVmConfig) -> Result<(), GcpError>;
    fn stop(&self, cfg: &GcpVmConfig) -> Result<(), GcpError>;
    fn delete(&self, cfg: &GcpVmConfig) -> Result<(), GcpError>;
    fn serial_port_1(&self, cfg: &GcpVmConfig) -> Result<String, GcpError>;
    fn ensure_ssh_firewall(&self, cfg: &GcpVmConfig) -> Result<(), GcpError>;
}

pub struct ComputeClient<H: GceHttp, T: TokenProvider> {
    http: H,
    tokens: T,
}

impl<H: GceHttp, T: TokenProvider> ComputeClient<H, T> {
    pub fn new(http: H, tokens: T) -> Self {
        Self { http, tokens }
    }

    pub fn startup_script(idle_minutes: u32) -> String {
        let rust_version = Cargo::RUST_VERSION;
        let poweroff_minutes = idle_minutes.saturating_add(3);
        let poweroff_secs = u64::from(poweroff_minutes) * 60;
        format!(
            r#"#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
export NEEDRESTART_SUSPEND=1

if [ -f /etc/ssh/ssh_host_ed25519_key.pub ]; then
  printf 'PRW-HOST-KEY: %s\n' "$(cat /etc/ssh/ssh_host_ed25519_key.pub)" | tee /dev/ttyS0 || true
fi

if ! id -u {SSH_USER} >/dev/null 2>&1; then
  useradd -m -s /bin/bash {SSH_USER}
fi

mkdir -p {REMOTE_ROOT} {REMOTE_TARGET_APP} {REMOTE_TARGET_DEV} {REMOTE_TARGET_SLOT} {REMOTE_TARGET_TB} {REMOTE_ROOT}/work
if [ ! -d {REMOTE_REPO_APP} ]; then
  git init --bare {REMOTE_REPO_APP}
fi
if [ ! -d {REMOTE_REPO_DEV} ]; then
  git init --bare {REMOTE_REPO_DEV}
fi
chown -R {SSH_USER}:{SSH_USER} {REMOTE_ROOT}
touch {REMOTE_HEARTBEAT}
chown {SSH_USER}:{SSH_USER} {REMOTE_HEARTBEAT}

if ! command -v lld >/dev/null 2>&1 || ! command -v gdb >/dev/null 2>&1 || ! dpkg -s libssl-dev libfontconfig1-dev >/dev/null 2>&1 || ! ls /etc/apt/sources.list.d/*git-core* >/dev/null 2>&1; then
  apt-get update -o Acquire::Retries=3
  apt-get install -y --no-install-recommends software-properties-common
  add-apt-repository -y ppa:git-core/ppa
  apt-get update -o Acquire::Retries=3
  apt-get install -y --no-install-recommends \
    build-essential curl gdb git lld lsof pkg-config procps rsync libssl-dev libfontconfig1-dev zsh
fi

su - {SSH_USER} -c '
set -euo pipefail
if [ ! -x "$HOME/.cargo/bin/cargo" ]; then
  curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
fi
export PATH="$HOME/.cargo/bin:$PATH"
rustup toolchain install {rust_version} --profile minimal --component rustfmt,clippy
rustup default {rust_version}
rustup target add x86_64-pc-windows-msvc
if [ ! -x "$HOME/.cargo/bin/cargo-nextest" ]; then
  curl -LsSf "https://get.nexte.st/0.9.150/linux" | tar zxf - -C "$HOME/.cargo/bin"
fi
git config --global init.defaultBranch main
git config --global user.name prw-check
git config --global user.email prw-check@example.invalid
'

mkdir -p {REMOTE_STUBS_DIR}
rm -f {REMOTE_STUBS_DIR}/ar
cat >{REMOTE_STUBS_DIR}/win-ar <<'EOF'
#!/bin/sh
for a in "$@"; do case "$a" in -out:*) : > "${{a#-out:}}" ;; esac; done
exit 0
EOF
cat >{REMOTE_STUBS_DIR}/claude <<'EOF'
#!/bin/sh
exit 0
EOF
cat >{REMOTE_STUBS_DIR}/agy <<'EOF'
#!/bin/sh
echo "stub"
exit 0
EOF
chmod +x {REMOTE_STUBS_DIR}/win-ar {REMOTE_STUBS_DIR}/claude {REMOTE_STUBS_DIR}/agy
chown -R {SSH_USER}:{SSH_USER} {REMOTE_STUBS_DIR}

cat >/usr/local/bin/prw-idle-poweroff.sh <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HEARTBEAT="{REMOTE_HEARTBEAT}"
LIMIT_SECS={poweroff_secs}
if pgrep -x cargo >/dev/null 2>&1 || pgrep -x rustc >/dev/null 2>&1; then
  touch "$HEARTBEAT" || true
  exit 0
fi
NOW=$(date +%s)
LAST=$(stat -c %Y "$HEARTBEAT" 2>/dev/null || echo 0)
if [ $((NOW - LAST)) -ge "$LIMIT_SECS" ]; then
  /sbin/poweroff
fi
EOF
chmod +x /usr/local/bin/prw-idle-poweroff.sh

cat >/etc/systemd/system/prw-idle-poweroff.service <<'EOF'
[Unit]
Description=PR Watch idle poweroff check

[Service]
Type=oneshot
ExecStart=/usr/local/bin/prw-idle-poweroff.sh
EOF

cat >/etc/systemd/system/prw-idle-poweroff.timer <<'EOF'
[Unit]
Description=Run PR Watch idle poweroff check every 2 minutes

[Timer]
OnBootSec=2min
OnUnitActiveSec=2min
Unit=prw-idle-poweroff.service

[Install]
WantedBy=timers.target
EOF

systemctl daemon-reload
systemctl enable --now prw-idle-poweroff.timer
"#
        )
    }

    pub fn create_payload(cfg: &GcpVmConfig, ssh_pub_key: &str) -> Value {
        let clean = cfg.normalized();
        let script = Self::startup_script(clean.idle_minutes);
        let scheduling = if clean.spot {
            json!({
                "provisioningModel": "SPOT",
                "instanceTerminationAction": "STOP",
                "automaticRestart": false,
                "onHostMaintenance": "TERMINATE"
            })
        } else {
            json!({
                "provisioningModel": "STANDARD",
                "automaticRestart": false,
                "onHostMaintenance": "MIGRATE"
            })
        };
        let labels = json!({
            "managed-by": RESOURCE_LABEL_MANAGED_BY,
            "component": RESOURCE_LABEL_COMPONENT
        });
        json!({
            "name": clean.instance_name,
            "machineType": format!("zones/{}/machineTypes/{}", clean.zone, clean.machine_type),
            "labels": labels.clone(),
            "serviceAccounts": [],
            "tags": {
                "items": [VM_NETWORK_TAG]
            },
            "disks": [
                {
                    "boot": true,
                    "autoDelete": true,
                    "type": "PERSISTENT",
                    "initializeParams": {
                        "diskSizeGb": clean.disk_gb.to_string(),
                        "diskType": format!("zones/{}/diskTypes/pd-ssd", clean.zone),
                        "sourceImage": "projects/ubuntu-os-cloud/global/images/family/ubuntu-2404-lts-amd64",
                        "labels": labels
                    }
                }
            ],
            "networkInterfaces": [
                {
                    "network": "global/networks/default",
                    "accessConfigs": [
                        {
                            "name": "External NAT",
                            "type": "ONE_TO_ONE_NAT"
                        }
                    ]
                }
            ],
            "scheduling": scheduling,
            "metadata": {
                "items": [
                    {
                        "key": "ssh-keys",
                        "value": format!("{SSH_USER}:{}", ssh_pub_key.trim())
                    },
                    {
                        "key": "startup-script",
                        "value": script
                    },
                    {
                        "key": "enable-oslogin",
                        "value": "FALSE"
                    },
                    {
                        "key": "block-project-ssh-keys",
                        "value": "TRUE"
                    }
                ]
            }
        })
    }

    pub fn firewall_payload() -> Value {
        json!({
            "name": FIREWALL_RULE_NAME,
            "description": format!("managed-by: {RESOURCE_LABEL_MANAGED_BY} (SSH access for PR Watch Linux build VM)"),
            "direction": "INGRESS",
            "network": "global/networks/default",
            "allowed": [
                {
                    "IPProtocol": "tcp",
                    "ports": ["22"]
                }
            ],
            "sourceRanges": ["0.0.0.0/0"],
            "targetTags": [VM_NETWORK_TAG]
        })
    }

    fn instance_url(cfg: &GcpVmConfig) -> String {
        let clean = cfg.normalized();
        format!(
            "{COMPUTE_API_BASE}/projects/{}/zones/{}/instances/{}",
            clean.project, clean.zone, clean.instance_name
        )
    }

    fn instances_url(cfg: &GcpVmConfig) -> String {
        let clean = cfg.normalized();
        format!(
            "{COMPUTE_API_BASE}/projects/{}/zones/{}/instances",
            clean.project, clean.zone
        )
    }

    fn firewalls_url(cfg: &GcpVmConfig) -> String {
        let clean = cfg.normalized();
        format!(
            "{COMPUTE_API_BASE}/projects/{}/global/firewalls",
            clean.project
        )
    }

    fn zone_operation_url(cfg: &GcpVmConfig, op_name: &str) -> String {
        let clean = cfg.normalized();
        format!(
            "{COMPUTE_API_BASE}/projects/{}/zones/{}/operations/{op_name}",
            clean.project, clean.zone
        )
    }

    fn wait_zone_operation(&self, cfg: &GcpVmConfig, initial_body: &str) -> Result<(), GcpError> {
        let Ok(mut op) = serde_json::from_str::<Value>(initial_body) else {
            return Ok(());
        };
        check_operation_error(&op)?;
        let Some(name) = op["name"].as_str().filter(|s| !s.trim().is_empty()) else {
            return Ok(());
        };
        let op_name = name.to_string();
        let url = Self::zone_operation_url(cfg, &op_name);
        for _ in 0..30 {
            if op["status"].as_str() == Some("DONE") {
                return check_operation_error(&op);
            }
            let resp = self.call("GET", &url, None)?;
            if !(200..300).contains(&resp.status) {
                return Err(GcpError::Http {
                    status: resp.status,
                    body: resp.body,
                });
            }
            op = serde_json::from_str(&resp.body)?;
            check_operation_error(&op)?;
            if op["status"].as_str() == Some("DONE") {
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err(GcpError::Network(format!(
            "GCP zone operation {op_name} did not finish in time"
        )))
    }

    fn call(
        &self,
        method: &str,
        url: &str,
        body: Option<&Value>,
    ) -> Result<HttpResponse, GcpError> {
        let bearer = self.tokens.access_token()?;
        let encoded = match body {
            Some(val) => Some(serde_json::to_string(val)?),
            None => None,
        };
        self.http.request(method, url, &bearer, encoded.as_deref())
    }
}

pub fn check_operation_error(op: &Value) -> Result<(), GcpError> {
    if op.get("error").is_none() || op["error"].is_null() {
        return Ok(());
    }
    let status = op["httpErrorStatusCode"]
        .as_u64()
        .and_then(|code| u16::try_from(code).ok())
        .unwrap_or(400);
    Err(GcpError::Http {
        status,
        body: op.to_string(),
    })
}

pub fn parse_vm_info(body: &str) -> Result<VmInfo, GcpError> {
    let val: Value = serde_json::from_str(body)?;
    let name = val["name"].as_str().unwrap_or_default().to_string();
    let status_str = val["status"].as_str().unwrap_or_default();
    let preempted = val["scheduling"]["preemptible"].as_bool().unwrap_or(false)
        && val["statusMessage"]
            .as_str()
            .is_some_and(|msg| msg.to_ascii_lowercase().contains("preempt"))
        || val["lastStopTimestamp"].is_string()
            && val["statusMessage"]
                .as_str()
                .is_some_and(|msg| msg.to_ascii_lowercase().contains("spot"));
    let external_ip = val["networkInterfaces"]
        .as_array()
        .and_then(|ifaces| ifaces.first())
        .and_then(|iface| iface["accessConfigs"].as_array())
        .and_then(|configs| configs.first())
        .and_then(|cfg| cfg["natIP"].as_str())
        .filter(|ip| !ip.trim().is_empty())
        .map(String::from);
    Ok(VmInfo {
        name,
        status: VmStatus::from_gce(status_str, preempted),
        external_ip,
        preempted,
    })
}

impl<H: GceHttp, T: TokenProvider> GcpClient for ComputeClient<H, T> {
    fn create(&self, cfg: &GcpVmConfig, ssh_pub_key: &str) -> Result<(), GcpError> {
        cfg.validate()?;
        let payload = Self::create_payload(cfg, ssh_pub_key);
        let resp = self.call("POST", &Self::instances_url(cfg), Some(&payload))?;
        if (200..300).contains(&resp.status) {
            return self.wait_zone_operation(cfg, &resp.body);
        }
        Err(GcpError::Http {
            status: resp.status,
            body: resp.body,
        })
    }

    fn get(&self, cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError> {
        cfg.validate()?;
        let resp = self.call("GET", &Self::instance_url(cfg), None)?;
        if resp.status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&resp.status) {
            return Err(GcpError::Http {
                status: resp.status,
                body: resp.body,
            });
        }
        Ok(Some(parse_vm_info(&resp.body)?))
    }

    fn start(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        cfg.validate()?;
        let url = format!("{}/start", Self::instance_url(cfg));
        let resp = self.call("POST", &url, None)?;
        if (200..300).contains(&resp.status) {
            return Ok(());
        }
        Err(GcpError::Http {
            status: resp.status,
            body: resp.body,
        })
    }

    fn stop(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        cfg.validate()?;
        let url = format!("{}/stop", Self::instance_url(cfg));
        let resp = self.call("POST", &url, None)?;
        if (200..300).contains(&resp.status) {
            return Ok(());
        }
        Err(GcpError::Http {
            status: resp.status,
            body: resp.body,
        })
    }

    fn delete(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        cfg.validate()?;
        let resp = self.call("DELETE", &Self::instance_url(cfg), None)?;
        if !(200..300).contains(&resp.status) && resp.status != 404 {
            return Err(GcpError::Http {
                status: resp.status,
                body: resp.body,
            });
        }
        let fw_url = format!("{}/{FIREWALL_RULE_NAME}", Self::firewalls_url(cfg));
        let fw_resp = self.call("DELETE", &fw_url, None)?;
        if (200..300).contains(&fw_resp.status) || fw_resp.status == 404 {
            return Ok(());
        }
        Err(GcpError::Http {
            status: fw_resp.status,
            body: fw_resp.body,
        })
    }

    fn serial_port_1(&self, cfg: &GcpVmConfig) -> Result<String, GcpError> {
        cfg.validate()?;
        let url = format!("{}/serialPort?port=1", Self::instance_url(cfg));
        let resp = self.call("GET", &url, None)?;
        if !(200..300).contains(&resp.status) {
            return Err(GcpError::Http {
                status: resp.status,
                body: resp.body,
            });
        }
        let val: Value = serde_json::from_str(&resp.body)?;
        Ok(val["contents"].as_str().unwrap_or_default().to_string())
    }

    fn ensure_ssh_firewall(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        cfg.validate()?;
        let check_url = format!("{}/{FIREWALL_RULE_NAME}", Self::firewalls_url(cfg));
        let existing = self.call("GET", &check_url, None)?;
        if (200..300).contains(&existing.status) {
            return Ok(());
        }
        if existing.status != 404 {
            return Err(GcpError::Http {
                status: existing.status,
                body: existing.body,
            });
        }
        let payload = Self::firewall_payload();
        let created = self.call("POST", &Self::firewalls_url(cfg), Some(&payload))?;
        if (200..300).contains(&created.status) || created.status == 409 {
            return Ok(());
        }
        Err(GcpError::Http {
            status: created.status,
            body: created.body,
        })
    }
}
