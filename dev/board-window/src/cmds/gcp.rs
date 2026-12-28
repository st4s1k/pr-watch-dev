use crate::cmds::devhome::DevHome;
use crate::gcp::auth::{KeyStore, SecretStore, SystemStore, TokenCache};
use crate::gcp::client::{ComputeClient, GcpClient, ReqwestGceHttp};
use crate::gcp::config::GcpVmConfig;
use crate::gcp::spend::SpendGuard;
use crate::gcp::ssh::{SshPaths, SshTransport, SystemSsh};
use crate::gcp::state::{GcpVmState, VmStatus};
use crate::gcp::{Clock, GcpError, SystemClock};
use crate::Error;
use std::io::Read as _;
use std::path::Path;

pub const ARGS: &str = "status|start|stop|create|delete|config|set|save-key|clear-key";
pub const HELP: &str = "manage the on-demand GCP Spot Linux build VM: status, create, start, stop, delete, set <field> <value>, save-key (reads service account JSON from stdin), or clear-key.";

pub struct GcpCmd<'a> {
    pub state_dir: &'a Path,
    pub client: &'a dyn GcpClient,
    pub ssh: &'a dyn SshTransport,
    pub secrets: &'a dyn SecretStore,
    pub clock: &'a dyn Clock,
}

struct BorrowedStore<'a>(&'a dyn SecretStore);

impl SecretStore for BorrowedStore<'_> {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, GcpError> {
        self.0.get(service, account)
    }

    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), GcpError> {
        self.0.put(service, account, value)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), GcpError> {
        self.0.delete(service, account)
    }
}

impl GcpCmd<'_> {
    pub fn run(&self, args: &[String]) -> Result<String, Error> {
        let Some((verb, rest)) = args.split_first() else {
            return Err(Error::Usage(format!("usage: prw-dev run gcp {ARGS}")));
        };
        match verb.as_str() {
            "status" => self.status().map_err(Error::from),
            "create" => self.create().map_err(Error::from),
            "start" => self.start().map_err(Error::from),
            "stop" => self.stop().map_err(Error::from),
            "delete" => self.delete().map_err(Error::from),
            "set" => self.set_field(rest),
            "config" => self.set_many(rest),
            "clear-key" => self.clear_key().map_err(Error::from),
            "save-key" => self.save_key_stdin().map_err(Error::from),
            _ => Err(Error::Usage(format!("usage: prw-dev run gcp {ARGS}"))),
        }
    }

    fn status(&self) -> Result<String, GcpError> {
        let cfg = GcpVmConfig::load(self.state_dir)?;
        let mut state = GcpVmState::load(self.state_dir)?;
        let now = self.clock.now_secs();
        state.rollover_if_needed(now);
        if cfg.validate().is_ok() {
            if let Ok(found) = self.client.get(&cfg) {
                match found {
                    Some(info) => {
                        state.status = info.status;
                        state.external_ip = info.external_ip;
                    }
                    None => {
                        state.status = VmStatus::NotCreated;
                        state.external_ip = None;
                    }
                }
                state.save(self.state_dir)?;
            }
        }
        let ip = state.external_ip.as_deref().unwrap_or("none");
        Ok(format!(
            "gcp-vm: {} · ip {ip} · ${:.2}/${:.2} ({}) · enabled={}",
            state.status.label(),
            state.estimated_usd,
            cfg.monthly_cap_usd,
            state.month,
            cfg.enabled
        ))
    }

    fn create(&self) -> Result<String, GcpError> {
        let cfg = GcpVmConfig::load(self.state_dir)?;
        cfg.validate()?;
        let mut state = GcpVmState::load(self.state_dir)?;
        let now = self.clock.now_secs();
        state.rollover_if_needed(now);
        SpendGuard::check_budget(&state, &cfg, now)?;
        let paths = SshPaths::in_state(self.state_dir);
        let pub_key = self.ssh.ensure_keypair(&paths)?;
        self.client.ensure_ssh_firewall(&cfg)?;
        self.client.create(&cfg, &pub_key)?;
        state.status = VmStatus::Starting;
        state.started_at_ts = Some(now);
        state.last_billed_ts = Some(now);
        state.last_active_ts = Some(now);
        state.last_error = None;
        state.save(self.state_dir)?;
        Ok(format!(
            "gcp-vm: created {} in {} ({})",
            cfg.instance_name, cfg.zone, cfg.machine_type
        ))
    }

    fn start(&self) -> Result<String, GcpError> {
        let cfg = GcpVmConfig::load(self.state_dir)?;
        cfg.validate()?;
        let mut state = GcpVmState::load(self.state_dir)?;
        let now = self.clock.now_secs();
        state.rollover_if_needed(now);
        SpendGuard::check_budget(&state, &cfg, now)?;
        self.client.start(&cfg)?;
        state.status = VmStatus::Starting;
        state.started_at_ts = Some(now);
        state.last_billed_ts = Some(now);
        state.last_active_ts = Some(now);
        state.last_error = None;
        state.save(self.state_dir)?;
        Ok(format!("gcp-vm: starting {}", cfg.instance_name))
    }

    fn stop(&self) -> Result<String, GcpError> {
        let cfg = GcpVmConfig::load(self.state_dir)?;
        cfg.validate()?;
        let mut state = GcpVmState::load(self.state_dir)?;
        let now = self.clock.now_secs();
        if let Some(billed) = state.last_billed_ts.or(state.started_at_ts) {
            if now > billed {
                SpendGuard::add_elapsed(
                    &mut state,
                    u64::try_from(now - billed).unwrap_or(0),
                    &cfg,
                    now,
                );
            }
        }
        self.client.stop(&cfg)?;
        state.status = VmStatus::Stopped;
        state.started_at_ts = None;
        state.last_billed_ts = None;
        state.external_ip = None;
        state.save(self.state_dir)?;
        Ok(format!("gcp-vm: stopped {}", cfg.instance_name))
    }

    fn delete(&self) -> Result<String, GcpError> {
        let cfg = GcpVmConfig::load(self.state_dir)?;
        cfg.validate()?;
        let mut state = GcpVmState::load(self.state_dir)?;
        let now = self.clock.now_secs();
        if let Some(billed) = state.last_billed_ts.or(state.started_at_ts) {
            if now > billed {
                SpendGuard::add_elapsed(
                    &mut state,
                    u64::try_from(now - billed).unwrap_or(0),
                    &cfg,
                    now,
                );
            }
        }
        self.client.delete(&cfg)?;
        state.status = VmStatus::NotCreated;
        state.started_at_ts = None;
        state.last_billed_ts = None;
        state.external_ip = None;
        state.host_key = None;
        state.save(self.state_dir)?;
        Ok(format!("gcp-vm: deleted {}", cfg.instance_name))
    }

    fn set_field(&self, rest: &[String]) -> Result<String, Error> {
        let (Some(key), Some(val)) = (rest.first(), rest.get(1)) else {
            return Err(Error::Usage(
                "usage: prw-dev run gcp set <field> <value>".to_string(),
            ));
        };
        let mut cfg = GcpVmConfig::load(self.state_dir).map_err(Error::from)?;
        apply_setting(&mut cfg, key, val)?;
        cfg.save(self.state_dir).map_err(Error::from)?;
        Ok(format!("gcp-vm: saved {key}"))
    }

    fn set_many(&self, rest: &[String]) -> Result<String, Error> {
        if rest.is_empty() || !rest.len().is_multiple_of(2) {
            return Err(Error::Usage(
                "usage: prw-dev run gcp config <field> <value> ...".to_string(),
            ));
        }
        let mut cfg = GcpVmConfig::load(self.state_dir).map_err(Error::from)?;
        for pair in rest.chunks_exact(2) {
            apply_setting(&mut cfg, &pair[0], &pair[1])?;
        }
        cfg.save(self.state_dir).map_err(Error::from)?;
        Ok("gcp-vm: saved config".to_string())
    }

    fn save_key_stdin(&self) -> Result<String, GcpError> {
        let mut raw = String::new();
        std::io::stdin().read_to_string(&mut raw)?;
        self.save_key_raw(&raw)
    }

    pub fn save_key_raw(&self, raw: &str) -> Result<String, GcpError> {
        let store = KeyStore::new(BorrowedStore(self.secrets));
        let parsed = store.save(raw)?;
        Ok(format!("gcp-vm: saved key for {}", parsed.client_email))
    }

    fn clear_key(&self) -> Result<String, GcpError> {
        let store = KeyStore::new(BorrowedStore(self.secrets));
        store.clear()?;
        Ok("gcp-vm: cleared service account key".to_string())
    }
}

fn apply_setting(cfg: &mut GcpVmConfig, key: &str, val: &str) -> Result<(), Error> {
    let trimmed = val.trim();
    match key {
        "enabled" => {
            cfg.enabled = parse_bool(key, trimmed)?;
        }
        "project" => {
            cfg.project = trimmed.to_string();
        }
        "zone" => {
            cfg.zone = trimmed.to_string();
        }
        "instance_name" => {
            cfg.instance_name = trimmed.to_string();
        }
        "machine_type" => {
            cfg.machine_type = trimmed.to_string();
        }
        "spot" => {
            cfg.spot = parse_bool(key, trimmed)?;
        }
        "disk_gb" => {
            cfg.disk_gb = if trimmed.is_empty() {
                0
            } else {
                trimmed
                    .parse::<u32>()
                    .map_err(|_| Error::Usage(format!("disk_gb must be a whole number: {val}")))?
            };
        }
        "idle_minutes" => {
            cfg.idle_minutes = if trimmed.is_empty() {
                0
            } else {
                trimmed.parse::<u32>().map_err(|_| {
                    Error::Usage(format!("idle_minutes must be a whole number: {val}"))
                })?
            };
        }
        "monthly_cap_usd" => {
            let cleaned = trimmed.trim_start_matches('$');
            cfg.monthly_cap_usd = if cleaned.is_empty() {
                0.0
            } else {
                cleaned
                    .parse::<f64>()
                    .map_err(|_| Error::Usage(format!("monthly_cap_usd must be a number: {val}")))?
            };
        }
        _ => return Err(Error::Usage(format!("unknown gcp config field: {key}"))),
    }
    Ok(())
}

fn parse_bool(key: &str, val: &str) -> Result<bool, Error> {
    match val {
        "true" | "on" | "1" => Ok(true),
        "false" | "off" | "0" => Ok(false),
        _ => Err(Error::Usage(format!("{key} expects true or false: {val}"))),
    }
}

pub fn run_real(tools: &Path, args: &[String]) -> Result<String, Error> {
    let state_dir = DevHome::of(tools).join("state");
    let auth_http = ReqwestGceHttp::new().map_err(Error::from)?;
    let gce_http = ReqwestGceHttp::new().map_err(Error::from)?;
    let tokens = TokenCache::new(SystemStore, auth_http, SystemClock);
    let client = ComputeClient::new(gce_http, tokens);
    let cmd = GcpCmd {
        state_dir: &state_dir,
        client: &client,
        ssh: &SystemSsh,
        secrets: &SystemStore,
        clock: &SystemClock,
    };
    cmd.run(args)
}
