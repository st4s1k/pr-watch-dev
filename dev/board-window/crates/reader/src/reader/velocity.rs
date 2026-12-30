use super::lanes::stamp_at;
use super::runner::Runner;
use super::settings::Settings;
use super::ship::ShipTimes;
use super::usage::Usage;
use crate::control::worker::LaneWorker;
use crate::runners::{APP_BUGS, APP_FEATURES};
use crate::Error;
use jiff::Timestamp;
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};

const HOUR_SECS: i64 = 3600;
const DAY_SECS: i64 = 24 * HOUR_SECS;
const WEEK_SECS: i64 = 7 * DAY_SECS;
const MIN_DIAL_MAX: u32 = 20;
const MIN_CYCLE_SAMPLES: usize = 2;

pub const VELOCITY_LANES: [(&str, &str, &str); 5] = [
    ("queue", "", APP_FEATURES),
    ("bugs", "bugs", APP_BUGS),
    ("testfix", "testfix", "Tests"),
    ("tools", "tools", "Tools"),
    ("refactor", "refactor", "Refactor"),
];

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VelocityState {
    #[default]
    Loading,
    Idle,
    GateHeld,
    Cruising,
    OverdriveHailMary,
    Error,
}

impl VelocityState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Loading => "Reading",
            Self::Idle => "Idle",
            Self::GateHeld => "Gate held",
            Self::Cruising => "Cruising",
            Self::OverdriveHailMary => "Overdrive · Hail Mary",
            Self::Error => "Log not read",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LaneVelocity {
    pub key: String,
    pub name: String,
    pub ships_24h: u32,
    pub cycle_min: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Velocity {
    pub state: VelocityState,
    pub ships_24h: u32,
    pub burst_1h: u32,
    pub avg_7d: f64,
    pub peak_24h_7d: u32,
    pub dial_max: u32,
    pub cycle_min: Option<f64>,
    pub engines_running: u32,
    pub engines_configured: u32,
    pub pace_ratio: Option<f64>,
    pub hourly_24: [u32; 24],
    pub lanes: Vec<LaneVelocity>,
    pub hail_mary: bool,
    pub error: Option<String>,
}

impl Default for Velocity {
    fn default() -> Self {
        Self::loading()
    }
}

pub struct VelocityInputs<'a> {
    pub log_exists: bool,
    pub apart: &'a [(&'static str, Vec<String>)],
    pub runners: &'a [(&'static str, Result<Runner, Error>)],
    pub settings: &'a Settings,
    pub usage: &'a Usage,
    pub now: Timestamp,
}

impl Velocity {
    pub fn loading() -> Self {
        Self {
            state: VelocityState::Loading,
            ships_24h: 0,
            burst_1h: 0,
            avg_7d: 0.0,
            peak_24h_7d: 0,
            dial_max: MIN_DIAL_MAX,
            cycle_min: None,
            engines_running: 0,
            engines_configured: 0,
            pace_ratio: None,
            hourly_24: [0; 24],
            lanes: Self::empty_lanes(),
            hail_mary: false,
            error: None,
        }
    }

    pub fn empty_lanes() -> Vec<LaneVelocity> {
        VELOCITY_LANES
            .iter()
            .map(|&(key, _, name)| LaneVelocity {
                key: key.to_string(),
                name: name.to_string(),
                ships_24h: 0,
                cycle_min: None,
            })
            .collect()
    }

    pub fn dial_max_for(peak_24h_7d: u32) -> u32 {
        let scaled = (f64::from(peak_24h_7d) * 1.2 / 10.0).ceil();
        let rounded = scaled.to_u32().unwrap_or(0).saturating_mul(10);
        rounded.max(MIN_DIAL_MAX)
    }

    pub fn pace_of(usage: &Usage) -> Option<f64> {
        let used = usage.used()?;
        let calendar = usage.line()?.calendar?;
        (calendar >= 1.0).then_some(used / calendar)
    }

    pub fn compute(inputs: &VelocityInputs<'_>) -> Self {
        let engines_running = inputs
            .runners
            .iter()
            .filter(|(_, r)| r.as_ref().is_ok_and(|runner| runner.running))
            .count()
            .to_u32()
            .unwrap_or(u32::MAX);
        let engines_configured: u32 = VELOCITY_LANES
            .iter()
            .map(|&(_, set_key, _)| {
                inputs
                    .settings
                    .lanes
                    .get(set_key)
                    .map_or(1, |lane| lane.workers)
            })
            .sum();
        let hail_mary = inputs.settings.lanes.values().any(|lane| lane.hail_mary);
        let pace_ratio = Self::pace_of(inputs.usage);
        let gate_held = inputs.usage.held.is_some();

        if !inputs.log_exists {
            return Self {
                state: VelocityState::Error,
                engines_running,
                engines_configured,
                pace_ratio,
                hail_mary,
                error: Some("state/queue.log is not there".to_string()),
                ..Self::loading()
            };
        }

        let now_s = inputs.now.as_second();
        let mut hourly_24 = [0u32; 24];
        let mut ships_7d = Vec::new();
        let mut lane_ships = [0u32; 5];
        let mut lane_cycles: [Vec<f64>; 5] = Default::default();
        let mut all_cycles = Vec::new();

        for (key, lines) in inputs.apart {
            let base = LaneWorker::of_key(key).map_or(*key, |w| w.row.1);
            let Some(lane_idx) = VELOCITY_LANES.iter().position(|&(k, _, _)| k == base) else {
                continue;
            };
            for line in lines {
                if ShipTimes::pushed_sha(line).is_none() {
                    continue;
                }
                let Some(ts) = stamp_at(line) else {
                    continue;
                };
                let age = now_s - ts.as_second();
                if !(0..WEEK_SECS).contains(&age) {
                    continue;
                }
                ships_7d.push(ts.as_second());
                if age < DAY_SECS {
                    let hours_ago = usize::try_from(age / HOUR_SECS).unwrap_or(23).min(23);
                    hourly_24[23 - hours_ago] += 1;
                    lane_ships[lane_idx] += 1;
                }
            }
            let samples = ShipTimes(lines).cycle_samples();
            all_cycles.extend_from_slice(&samples);
            lane_cycles[lane_idx].extend(samples);
        }

        let ships_24h: u32 = hourly_24.iter().sum();
        let burst_1h = hourly_24[23];
        let avg_7d = ships_7d.len().to_f64().unwrap_or(0.0) / 7.0;
        let peak_24h_7d = Self::rolling_peak_24h(&mut ships_7d).max(ships_24h);
        let dial_max = Self::dial_max_for(peak_24h_7d);
        let cycle_min =
            (all_cycles.len() >= MIN_CYCLE_SAMPLES).then(|| ShipTimes::median(&all_cycles));

        let lanes = VELOCITY_LANES
            .iter()
            .enumerate()
            .map(|(i, &(key, _, name))| LaneVelocity {
                key: key.to_string(),
                name: name.to_string(),
                ships_24h: lane_ships[i],
                cycle_min: (lane_cycles[i].len() >= MIN_CYCLE_SAMPLES)
                    .then(|| ShipTimes::median(&lane_cycles[i])),
            })
            .collect();

        let state = Self::classify(
            ships_24h,
            burst_1h,
            avg_7d,
            peak_24h_7d,
            hail_mary,
            gate_held,
        );

        Self {
            state,
            ships_24h,
            burst_1h,
            avg_7d,
            peak_24h_7d,
            dial_max,
            cycle_min,
            engines_running,
            engines_configured,
            pace_ratio,
            hourly_24,
            lanes,
            hail_mary,
            error: None,
        }
    }

    pub fn apply_usage(&mut self, usage: &Usage) {
        self.pace_ratio = Self::pace_of(usage);
        if matches!(self.state, VelocityState::Loading | VelocityState::Error) {
            return;
        }
        self.state = Self::classify(
            self.ships_24h,
            self.burst_1h,
            self.avg_7d,
            self.peak_24h_7d,
            self.hail_mary,
            usage.held.is_some(),
        );
    }

    pub fn from_fallback(
        engines_running: u32,
        engines_configured: u32,
        hail_mary: bool,
        usage: &Usage,
    ) -> Self {
        let mut v = Self {
            state: VelocityState::Idle,
            engines_running,
            engines_configured,
            hail_mary,
            ..Self::loading()
        };
        v.apply_usage(usage);
        v
    }

    fn rolling_peak_24h(stamps: &mut [i64]) -> u32 {
        if stamps.is_empty() {
            return 0;
        }
        stamps.sort_unstable();
        let mut left = 0usize;
        let mut best = 0usize;
        for right in 0..stamps.len() {
            while stamps[right] - stamps[left] >= DAY_SECS {
                left += 1;
            }
            best = best.max(right - left + 1);
        }
        best.to_u32().unwrap_or(u32::MAX)
    }

    fn classify(
        ships_24h: u32,
        burst_1h: u32,
        avg_7d: f64,
        peak_24h_7d: u32,
        hail_mary: bool,
        gate_held: bool,
    ) -> VelocityState {
        if gate_held {
            return VelocityState::GateHeld;
        }
        if ships_24h == 0 {
            return VelocityState::Idle;
        }
        let fast = burst_1h >= 2
            || (peak_24h_7d > 0 && ships_24h >= peak_24h_7d)
            || (avg_7d > 0.0 && f64::from(ships_24h) >= avg_7d * 1.25);
        if hail_mary && fast {
            VelocityState::OverdriveHailMary
        } else {
            VelocityState::Cruising
        }
    }
}
