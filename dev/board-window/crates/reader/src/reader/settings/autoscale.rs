use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub const AUTO_SCALE_LANES: [&str; 5] = ["bugs", "tests", "app", "tools", "refactor"];
pub const DEFAULT_MAX_WORKERS: u32 = 8;
pub const DEFAULT_MAX_PER_LANE: u32 = 4;
pub const DEFAULT_SCALE_UP_LOAD: f64 = 2.5;
pub const DEFAULT_SCALE_DOWN_LOAD: f64 = 3.5;
pub const DEFAULT_MIN_DISK_GB: f64 = 25.0;

pub const MAX_WORKERS_MIN: u32 = 1;
pub const MAX_WORKERS_MAX: u32 = 16;
pub const MAX_PER_LANE_MIN: u32 = 1;
pub const MAX_PER_LANE_MAX: u32 = 8;
pub const SCALE_UP_LOAD_MIN: f64 = 0.5;
pub const SCALE_UP_LOAD_MAX: f64 = 8.0;
pub const SCALE_DOWN_LOAD_MIN: f64 = 1.0;
pub const SCALE_DOWN_LOAD_MAX: f64 = 12.0;
pub const MIN_DISK_GB_MIN: f64 = 5.0;
pub const MIN_DISK_GB_MAX: f64 = 200.0;

fn default_max_workers() -> u32 {
    DEFAULT_MAX_WORKERS
}

fn default_max_per_lane() -> u32 {
    DEFAULT_MAX_PER_LANE
}

fn default_scale_up_load() -> f64 {
    DEFAULT_SCALE_UP_LOAD
}

fn default_scale_down_load() -> f64 {
    DEFAULT_SCALE_DOWN_LOAD
}

fn default_min_disk_gb() -> f64 {
    DEFAULT_MIN_DISK_GB
}

fn default_priority_order() -> Vec<String> {
    AUTO_SCALE_LANES.iter().map(|s| (*s).to_string()).collect()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoScaleConfig {
    #[serde(default = "default_max_workers")]
    pub max_workers: u32,
    #[serde(default = "default_max_per_lane")]
    pub max_per_lane: u32,
    #[serde(default = "default_scale_up_load")]
    pub scale_up_load: f64,
    #[serde(default = "default_scale_down_load")]
    pub scale_down_load: f64,
    #[serde(default = "default_min_disk_gb")]
    pub min_disk_gb: f64,
    #[serde(default = "default_priority_order")]
    pub priority_order: Vec<String>,
}

impl Default for AutoScaleConfig {
    fn default() -> Self {
        Self {
            max_workers: DEFAULT_MAX_WORKERS,
            max_per_lane: DEFAULT_MAX_PER_LANE,
            scale_up_load: DEFAULT_SCALE_UP_LOAD,
            scale_down_load: DEFAULT_SCALE_DOWN_LOAD,
            min_disk_gb: DEFAULT_MIN_DISK_GB,
            priority_order: default_priority_order(),
        }
    }
}

impl AutoScaleConfig {
    pub fn effective_max_per_lane(&self) -> u32 {
        self.max_per_lane.min(self.max_workers)
    }

    pub fn scale_down_disk_gb(&self) -> f64 {
        (self.min_disk_gb - 5.0).max(0.0)
    }

    pub fn valid_priority_order(order: &[String]) -> bool {
        if order.len() != AUTO_SCALE_LANES.len() {
            return false;
        }
        let seen: BTreeSet<&str> = order.iter().map(String::as_str).collect();
        seen.len() == AUTO_SCALE_LANES.len()
            && AUTO_SCALE_LANES.iter().all(|lane| seen.contains(lane))
    }

    pub fn parse_max_workers(text: &str) -> Result<u32, Error> {
        let value = text.trim().parse::<u32>().map_err(|_| {
            Error::Refused(format!(
                "autoScale maxWorkers \"{text}\": expected an integer from {MAX_WORKERS_MIN} to {MAX_WORKERS_MAX}"
            ))
        })?;
        if !(MAX_WORKERS_MIN..=MAX_WORKERS_MAX).contains(&value) {
            return Err(Error::Refused(format!(
                "autoScale maxWorkers \"{text}\": must be between {MAX_WORKERS_MIN} and {MAX_WORKERS_MAX}"
            )));
        }
        Ok(value)
    }

    pub fn parse_max_per_lane(text: &str) -> Result<u32, Error> {
        let value = text.trim().parse::<u32>().map_err(|_| {
            Error::Refused(format!(
                "autoScale maxPerLane \"{text}\": expected an integer from {MAX_PER_LANE_MIN} to {MAX_PER_LANE_MAX}"
            ))
        })?;
        if !(MAX_PER_LANE_MIN..=MAX_PER_LANE_MAX).contains(&value) {
            return Err(Error::Refused(format!(
                "autoScale maxPerLane \"{text}\": must be between {MAX_PER_LANE_MIN} and {MAX_PER_LANE_MAX}"
            )));
        }
        Ok(value)
    }

    pub fn parse_scale_up_load(text: &str) -> Result<f64, Error> {
        let value = text.trim().parse::<f64>().map_err(|_| {
            Error::Refused(format!(
                "autoScale scaleUpLoad \"{text}\": expected a number from {SCALE_UP_LOAD_MIN} to {SCALE_UP_LOAD_MAX}"
            ))
        })?;
        if !value.is_finite() || !(SCALE_UP_LOAD_MIN..=SCALE_UP_LOAD_MAX).contains(&value) {
            return Err(Error::Refused(format!(
                "autoScale scaleUpLoad \"{text}\": must be between {SCALE_UP_LOAD_MIN} and {SCALE_UP_LOAD_MAX}"
            )));
        }
        Ok(value)
    }

    pub fn parse_scale_down_load(text: &str) -> Result<f64, Error> {
        let value = text.trim().parse::<f64>().map_err(|_| {
            Error::Refused(format!(
                "autoScale scaleDownLoad \"{text}\": expected a number from {SCALE_DOWN_LOAD_MIN} to {SCALE_DOWN_LOAD_MAX}"
            ))
        })?;
        if !value.is_finite() || !(SCALE_DOWN_LOAD_MIN..=SCALE_DOWN_LOAD_MAX).contains(&value) {
            return Err(Error::Refused(format!(
                "autoScale scaleDownLoad \"{text}\": must be between {SCALE_DOWN_LOAD_MIN} and {SCALE_DOWN_LOAD_MAX}"
            )));
        }
        Ok(value)
    }

    pub fn parse_min_disk_gb(text: &str) -> Result<f64, Error> {
        let value = text.trim().parse::<f64>().map_err(|_| {
            Error::Refused(format!(
                "autoScale minDiskGb \"{text}\": expected a number from {MIN_DISK_GB_MIN} to {MIN_DISK_GB_MAX}"
            ))
        })?;
        if !value.is_finite() || !(MIN_DISK_GB_MIN..=MIN_DISK_GB_MAX).contains(&value) {
            return Err(Error::Refused(format!(
                "autoScale minDiskGb \"{text}\": must be between {MIN_DISK_GB_MIN} and {MIN_DISK_GB_MAX}"
            )));
        }
        Ok(value)
    }

    pub fn parse_priority_order(text: &str) -> Result<Vec<String>, Error> {
        let order: Vec<String> = text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        if !Self::valid_priority_order(&order) {
            return Err(Error::Refused(format!(
                "autoScale priorityOrder \"{text}\": must list each of bugs, tests, app, tools, refactor once"
            )));
        }
        Ok(order)
    }

    pub fn parse_from(all: &Map<String, Value>) -> Result<Self, Error> {
        let Some(raw) = all.get("autoScale").filter(|v| !v.is_null()) else {
            return Ok(Self::default());
        };
        let Some(obj) = raw.as_object() else {
            return Err(Error::Unread(
                "state/sessions.json: autoScale must be an object".to_string(),
            ));
        };
        let mut cfg = Self::default();
        if let Some(v) = obj.get("maxWorkers").filter(|v| !v.is_null()) {
            let n = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| (MAX_WORKERS_MIN..=MAX_WORKERS_MAX).contains(n))
                .ok_or_else(|| {
                    Error::Unread(format!(
                        "state/sessions.json: autoScale maxWorkers \"{v}\" is out of range"
                    ))
                })?;
            cfg.max_workers = n;
        }
        if let Some(v) = obj.get("maxPerLane").filter(|v| !v.is_null()) {
            let n = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| (MAX_PER_LANE_MIN..=MAX_PER_LANE_MAX).contains(n))
                .ok_or_else(|| {
                    Error::Unread(format!(
                        "state/sessions.json: autoScale maxPerLane \"{v}\" is out of range"
                    ))
                })?;
            cfg.max_per_lane = n;
        }
        if let Some(v) = obj.get("scaleUpLoad").filter(|v| !v.is_null()) {
            let n = v
                .as_f64()
                .filter(|n| n.is_finite() && (SCALE_UP_LOAD_MIN..=SCALE_UP_LOAD_MAX).contains(n))
                .ok_or_else(|| {
                    Error::Unread(format!(
                        "state/sessions.json: autoScale scaleUpLoad \"{v}\" is out of range"
                    ))
                })?;
            cfg.scale_up_load = n;
        }
        if let Some(v) = obj.get("scaleDownLoad").filter(|v| !v.is_null()) {
            let n = v
                .as_f64()
                .filter(|n| {
                    n.is_finite() && (SCALE_DOWN_LOAD_MIN..=SCALE_DOWN_LOAD_MAX).contains(n)
                })
                .ok_or_else(|| {
                    Error::Unread(format!(
                        "state/sessions.json: autoScale scaleDownLoad \"{v}\" is out of range"
                    ))
                })?;
            cfg.scale_down_load = n;
        }
        if let Some(v) = obj.get("minDiskGb").filter(|v| !v.is_null()) {
            let n = v
                .as_f64()
                .filter(|n| n.is_finite() && (MIN_DISK_GB_MIN..=MIN_DISK_GB_MAX).contains(n))
                .ok_or_else(|| {
                    Error::Unread(format!(
                        "state/sessions.json: autoScale minDiskGb \"{v}\" is out of range"
                    ))
                })?;
            cfg.min_disk_gb = n;
        }
        if let Some(v) = obj.get("priorityOrder").filter(|v| !v.is_null()) {
            let list: Vec<String> = v
                .as_array()
                .and_then(|arr| {
                    arr.iter()
                        .map(|item| item.as_str().map(String::from))
                        .collect::<Option<Vec<_>>>()
                })
                .filter(|order| Self::valid_priority_order(order))
                .ok_or_else(|| {
                    Error::Unread(format!(
                        "state/sessions.json: autoScale priorityOrder \"{v}\" is not a valid 5-lane order"
                    ))
                })?;
            cfg.priority_order = list;
        }
        Ok(cfg)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "maxWorkers": self.max_workers,
            "maxPerLane": self.max_per_lane,
            "scaleUpLoad": self.scale_up_load,
            "scaleDownLoad": self.scale_down_load,
            "minDiskGb": self.min_disk_gb,
            "priorityOrder": self.priority_order,
        })
    }
}

pub fn auto_scale_warnings(
    cfg: &AutoScaleConfig,
    auto_scale_on: bool,
    cores: usize,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if cfg.scale_down_load <= cfg.scale_up_load || cfg.scale_down_load - cfg.scale_up_load < 0.5 {
        warnings.push(
            "Scale down load is too close to scale up load; workers will thrash up and down."
                .to_string(),
        );
    }
    if cfg.scale_up_load < 1.5 {
        warnings.push(
            "Scale up load below 1.5x cores lets one cargo build pin lanes at 1 worker."
                .to_string(),
        );
    }
    if cores > 0 && usize::try_from(cfg.max_workers).unwrap_or(usize::MAX) > cores {
        warnings.push(format!(
            "Max total workers ({}) exceeds CPU core count ({cores}); this adds RAM and cargo-lock contention.",
            cfg.max_workers
        ));
    }
    if cfg.max_per_lane > cfg.max_workers {
        warnings.push(format!(
            "Max per lane ({}) exceeds max total workers ({}); runtime caps it at {}.",
            cfg.max_per_lane, cfg.max_workers, cfg.max_workers
        ));
    }
    if cfg.min_disk_gb < 10.0 {
        warnings.push("Min free disk below 10 GB risks build-volume stalls.".to_string());
    }
    if auto_scale_on && (cfg.max_workers <= 1 || cfg.max_per_lane <= 1) {
        warnings.push(
            "Auto-scale cannot add workers while max total workers or max per lane is capped at 1."
                .to_string(),
        );
    }
    warnings
}
