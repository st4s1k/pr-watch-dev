use super::GcpError;
use crate::cmds::files;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = "gcp-vm-config.json";
pub const DEFAULT_ZONE: &str = "us-central1-a";
pub const DEFAULT_INSTANCE_NAME: &str = "prw-linux-check";
pub const DEFAULT_MACHINE_TYPE: &str = "c2d-standard-16";
pub const DEFAULT_DISK_GB: u32 = 100;
pub const DEFAULT_IDLE_MINUTES: u32 = 10;
pub const DEFAULT_MONTHLY_CAP_USD: f64 = 80.0;

pub const COMMON_ZONES: [&str; 8] = [
    "us-central1-a",
    "us-central1-b",
    "us-east1-b",
    "us-west1-a",
    "europe-west4-a",
    "europe-west1-b",
    "europe-central2-a",
    "asia-east1-a",
];

fn default_zone() -> String {
    DEFAULT_ZONE.to_string()
}

fn default_instance_name() -> String {
    DEFAULT_INSTANCE_NAME.to_string()
}

fn default_machine_type() -> String {
    DEFAULT_MACHINE_TYPE.to_string()
}

fn default_spot() -> bool {
    true
}

fn default_disk_gb() -> u32 {
    DEFAULT_DISK_GB
}

fn default_idle_minutes() -> u32 {
    DEFAULT_IDLE_MINUTES
}

fn default_monthly_cap_usd() -> f64 {
    DEFAULT_MONTHLY_CAP_USD
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GcpVmConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub project: String,
    #[serde(default = "default_zone")]
    pub zone: String,
    #[serde(default = "default_instance_name")]
    pub instance_name: String,
    #[serde(default = "default_machine_type")]
    pub machine_type: String,
    #[serde(default = "default_spot")]
    pub spot: bool,
    #[serde(default = "default_disk_gb")]
    pub disk_gb: u32,
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u32,
    #[serde(default = "default_monthly_cap_usd")]
    pub monthly_cap_usd: f64,
}

impl Default for GcpVmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            project: String::new(),
            zone: default_zone(),
            instance_name: default_instance_name(),
            machine_type: default_machine_type(),
            spot: default_spot(),
            disk_gb: default_disk_gb(),
            idle_minutes: default_idle_minutes(),
            monthly_cap_usd: default_monthly_cap_usd(),
        }
    }
}

impl GcpVmConfig {
    pub fn path(state_dir: &Path) -> PathBuf {
        state_dir.join(CONFIG_FILE)
    }

    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            enabled: self.enabled,
            project: self.project.trim().to_string(),
            zone: if self.zone.trim().is_empty() {
                default_zone()
            } else {
                self.zone.trim().to_string()
            },
            instance_name: if self.instance_name.trim().is_empty() {
                default_instance_name()
            } else {
                self.instance_name.trim().to_string()
            },
            machine_type: if self.machine_type.trim().is_empty() {
                default_machine_type()
            } else {
                self.machine_type.trim().to_string()
            },
            spot: self.spot,
            disk_gb: if self.disk_gb == 0 {
                default_disk_gb()
            } else {
                self.disk_gb
            },
            idle_minutes: if self.idle_minutes == 0 {
                default_idle_minutes()
            } else {
                self.idle_minutes
            },
            monthly_cap_usd: if !self.monthly_cap_usd.is_finite() || self.monthly_cap_usd <= 0.0 {
                default_monthly_cap_usd()
            } else {
                self.monthly_cap_usd
            },
        }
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
        let parsed: Self = serde_json::from_str(&raw)?;
        Ok(parsed.normalized())
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), GcpError> {
        let clean = self.normalized();
        let text = serde_json::to_string_pretty(&clean)?;
        files::put_unique(&Self::path(state_dir), &text)
            .map_err(|err| GcpError::Invalid(err.to_string()))
    }

    pub fn validate(&self) -> Result<(), GcpError> {
        let clean = self.normalized();
        check_gce_id("project", &clean.project)?;
        check_gce_id("zone", &clean.zone)?;
        check_gce_id("instance_name", &clean.instance_name)?;
        check_gce_id("machine_type", &clean.machine_type)?;
        if clean.disk_gb < 10 || clean.disk_gb > 2000 {
            return Err(GcpError::Invalid(format!(
                "disk_gb must be between 10 and 2000, got {}",
                clean.disk_gb
            )));
        }
        if clean.idle_minutes == 0 || clean.idle_minutes > 1440 {
            return Err(GcpError::Invalid(format!(
                "idle_minutes must be between 1 and 1440, got {}",
                clean.idle_minutes
            )));
        }
        if !clean.monthly_cap_usd.is_finite() || clean.monthly_cap_usd <= 0.0 {
            return Err(GcpError::Invalid(
                "monthly_cap_usd must be positive".to_string(),
            ));
        }
        Ok(())
    }
}

fn check_gce_id(label: &str, value: &str) -> Result<(), GcpError> {
    if value.is_empty() {
        return Err(GcpError::NotConfigured(format!("{label} is empty")));
    }
    let valid = value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && value.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && value.bytes().last().is_some_and(|b| b != b'-');
    if !valid {
        return Err(GcpError::Invalid(format!(
            "{label} must contain lowercase letters, digits, and hyphens: {value}"
        )));
    }
    Ok(())
}
