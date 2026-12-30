use crate::cmds::devhome::DevHome;
use crate::control::start::STOPPED;
use crate::gcp::auth::{SystemStore, TokenCache};
use crate::gcp::client::{ComputeClient, GcpClient, ReqwestGceHttp, VmInfo};
use crate::gcp::config::GcpVmConfig;
use crate::gcp::spend::SpendGuard;
use crate::gcp::state::{GcpVmState, VmStatus};
use crate::gcp::{GcpError, SystemClock};
use crate::ship::world::Real as Ship;
use std::path::{Path, PathBuf};

pub trait GcpIdleWorld {
    fn now(&self) -> i64;
    fn load_config(&self) -> Option<GcpVmConfig>;
    fn load_state(&self) -> GcpVmState;
    fn save_state(&self, state: &GcpVmState);
    fn stopped_all(&self) -> bool;
    fn vm_status(&self, cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError>;
    fn stop_vm(&self, cfg: &GcpVmConfig) -> Result<(), GcpError>;
    fn say(&self, line: &str);
}

pub struct GcpIdle;

impl GcpIdle {
    pub fn tick(w: &dyn GcpIdleWorld) {
        let Some(cfg) = w.load_config() else {
            return;
        };
        let clean = cfg.normalized();
        let mut state = w.load_state();
        let now = w.now();
        let rolled = state.rollover_if_needed(now);
        if !clean.enabled && state.status != VmStatus::Running {
            if rolled {
                w.save_state(&state);
            }
            return;
        }
        if clean.validate().is_err() {
            return;
        }
        let live = if let Ok(info) = w.vm_status(&clean) {
            info
        } else {
            if state.status != VmStatus::Running {
                return;
            }
            None
        };
        let running = match &live {
            Some(info) => {
                state.status = info.status;
                state.external_ip.clone_from(&info.external_ip);
                info.status == VmStatus::Running
            }
            None => state.status == VmStatus::Running,
        };
        if !running {
            state.started_at_ts = None;
            state.last_billed_ts = None;
            state.last_error = None;
            w.save_state(&state);
            return;
        }

        let prev = state.last_billed_ts.or(state.started_at_ts).unwrap_or(now);
        if now > prev {
            let delta = u64::try_from(now - prev).unwrap_or(0);
            SpendGuard::add_elapsed(&mut state, delta, &clean, now);
        }
        state.last_billed_ts = Some(now);
        let idle_limit = i64::from(clean.idle_minutes) * 60;
        let last_active = state.last_active_ts.or(state.started_at_ts).unwrap_or(now);
        let idle_secs = now.saturating_sub(last_active);

        let reason = if w.stopped_all() {
            Some("on Stop all")
        } else if state.budget_reached {
            Some("at monthly spend cap")
        } else if idle_secs >= idle_limit {
            Some("idle")
        } else {
            None
        };

        if let Some(why) = reason {
            match w.stop_vm(&clean) {
                Ok(()) => {
                    state.status = VmStatus::Stopped;
                    state.started_at_ts = None;
                    state.last_billed_ts = None;
                    state.external_ip = None;
                    state.last_error = None;
                    w.say(&format!("gcp-vm: stopped {why}"));
                }
                Err(err) => {
                    state.last_error = Some(err.to_string());
                    w.say(&format!("gcp-vm: stop {why} failed: {err}"));
                }
            }
        }
        w.save_state(&state);
    }

    pub fn stop_now_best_effort(tools: &Path) {
        let state_dir = DevHome::of(tools).join("state");
        let Ok(cfg) = GcpVmConfig::load(&state_dir) else {
            return;
        };
        let state = GcpVmState::load(&state_dir).unwrap_or_default();
        if !cfg.enabled && state.status != VmStatus::Running {
            return;
        }
        if cfg.validate().is_err() {
            return;
        }
        let real = RealGcpIdle::at(tools, true);
        Self::tick(&real);
    }
}

pub struct RealGcpIdle {
    tools: PathBuf,
    state_dir: PathBuf,
    force_stopped: bool,
}

impl RealGcpIdle {
    pub fn at(tools: &Path, force_stopped: bool) -> Self {
        Self {
            tools: tools.to_path_buf(),
            state_dir: DevHome::of(tools).join("state"),
            force_stopped,
        }
    }

    fn with_client<T>(
        run: impl FnOnce(&dyn GcpClient) -> Result<T, GcpError>,
    ) -> Result<T, GcpError> {
        let auth_http = ReqwestGceHttp::new()?;
        let gce_http = ReqwestGceHttp::new()?;
        let tokens = TokenCache::new(SystemStore, auth_http, SystemClock);
        let client = ComputeClient::new(gce_http, tokens);
        run(&client)
    }
}

impl GcpIdleWorld for RealGcpIdle {
    fn now(&self) -> i64 {
        jiff::Timestamp::now().as_second()
    }

    fn load_config(&self) -> Option<GcpVmConfig> {
        GcpVmConfig::load(&self.state_dir).ok()
    }

    fn load_state(&self) -> GcpVmState {
        GcpVmState::load(&self.state_dir).unwrap_or_default()
    }

    fn save_state(&self, state: &GcpVmState) {
        if let Err(err) = state.save(&self.state_dir) {
            eprintln!("gcpidle: could not save state: {err}");
        }
    }

    fn stopped_all(&self) -> bool {
        self.force_stopped || self.state_dir.join(STOPPED).exists()
    }

    fn vm_status(&self, cfg: &GcpVmConfig) -> Result<Option<VmInfo>, GcpError> {
        Self::with_client(|client| client.get(cfg))
    }

    fn stop_vm(&self, cfg: &GcpVmConfig) -> Result<(), GcpError> {
        Self::with_client(|client| client.stop(cfg))
    }

    fn say(&self, line: &str) {
        Ship::line_out(&self.tools, "", line, true);
    }
}
