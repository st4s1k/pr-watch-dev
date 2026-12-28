use super::config::GcpVmConfig;
use super::GcpError;
use crate::cmds::files;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const STATE_FILE: &str = "gcp-vm.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VmStatus {
    #[default]
    NotCreated,
    Stopped,
    Starting,
    Running,
    Stopping,
    Preempted,
    Unknown,
}

impl VmStatus {
    pub fn from_gce(status: &str, preempted: bool) -> Self {
        match status.trim().to_ascii_uppercase().as_str() {
            "RUNNING" => Self::Running,
            "PROVISIONING" | "STAGING" | "REPAIRING" => Self::Starting,
            "STOPPING" | "SUSPENDING" => Self::Stopping,
            "TERMINATED" | "STOPPED" | "SUSPENDED" => {
                if preempted {
                    Self::Preempted
                } else {
                    Self::Stopped
                }
            }
            "" => Self::NotCreated,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NotCreated => "Not created",
            Self::Stopped => "Stopped",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Stopping => "Stopping",
            Self::Preempted => "Preempted",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GcpVmState {
    #[serde(default)]
    pub month: String,
    #[serde(default)]
    pub active_seconds: u64,
    #[serde(default)]
    pub disk_gb_months: f64,
    #[serde(default)]
    pub estimated_usd: f64,
    #[serde(default)]
    pub budget_reached: bool,
    #[serde(default)]
    pub last_active_ts: Option<i64>,
    #[serde(default)]
    pub started_at_ts: Option<i64>,
    #[serde(default)]
    pub last_billed_ts: Option<i64>,
    #[serde(default)]
    pub external_ip: Option<String>,
    #[serde(default)]
    pub status: VmStatus,
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl GcpVmState {
    pub fn path(state_dir: &Path) -> PathBuf {
        state_dir.join(STATE_FILE)
    }

    pub fn month_key(now_secs: i64) -> String {
        Timestamp::from_second(now_secs).map_or_else(
            |_| "1970-01".to_string(),
            |ts| ts.to_zoned(TimeZone::UTC).strftime("%Y-%m").to_string(),
        )
    }

    pub fn rollover_if_needed(&mut self, now_secs: i64) -> bool {
        let current = Self::month_key(now_secs);
        if self.month == current {
            return false;
        }
        self.month = current;
        self.active_seconds = 0;
        self.disk_gb_months = 0.0;
        self.estimated_usd = 0.0;
        self.budget_reached = false;
        true
    }

    pub fn touch_active(&mut self, now_secs: i64) {
        self.rollover_if_needed(now_secs);
        self.last_active_ts = Some(now_secs);
    }

    pub fn load(state_dir: &Path) -> Result<Self, GcpError> {
        let path = Self::path(state_dir);
        let raw = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(GcpError::Io(err)),
        };
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), GcpError> {
        let text = serde_json::to_string_pretty(self)?;
        files::put_unique(&Self::path(state_dir), &text)
            .map_err(|err| GcpError::Invalid(err.to_string()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GcpVmSnap {
    #[serde(default)]
    pub config: GcpVmConfig,
    #[serde(default)]
    pub state: GcpVmState,
    #[serde(default)]
    pub has_key: bool,
}

impl GcpVmSnap {
    pub fn read(state_dir: &Path, has_key: bool, now_secs: i64) -> Self {
        let config = GcpVmConfig::load(state_dir).unwrap_or_default();
        let mut state = GcpVmState::load(state_dir).unwrap_or_default();
        state.rollover_if_needed(now_secs);
        Self {
            config,
            state,
            has_key,
        }
    }

    pub fn budget_reached(&self) -> bool {
        let cap = self.config.normalized().monthly_cap_usd;
        self.state.budget_reached || (cap > 0.0 && self.state.estimated_usd >= cap)
    }
}
