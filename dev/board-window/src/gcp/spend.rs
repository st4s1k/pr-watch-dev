use super::config::GcpVmConfig;
use super::state::GcpVmState;
use super::GcpError;
use num_traits::ToPrimitive;

const PD_SSD_USD_PER_GB_MONTH: f64 = 0.17;
const SECONDS_PER_HOUR: f64 = 3600.0;
const SECONDS_PER_MONTH: f64 = 30.0 * 24.0 * 3600.0;

pub struct SpendGuard;

impl SpendGuard {
    pub fn hourly_vm_rate(machine_type: &str, spot: bool) -> f64 {
        let on_demand = match machine_type {
            "c3-standard-4" => 0.21,
            "c3-standard-8" => 0.42,
            "c3-standard-16" => 0.84,
            "c3-standard-22" => 1.15,
            "c3-standard-44" => 2.30,
            "c2-standard-8" => 0.42,
            "c2-standard-16" => 0.84,
            "n2-standard-8" => 0.39,
            "n2-standard-16" => 0.78,
            "e2-standard-8" => 0.27,
            "e2-standard-16" => 0.54,
            other => {
                let vcpus = other
                    .rsplit('-')
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .unwrap_or(16);
                f64::from(vcpus) * 0.052
            }
        };
        if spot {
            on_demand * 0.25
        } else {
            on_demand
        }
    }

    pub fn estimate_usd(
        active_seconds: u64,
        disk_gb_months: f64,
        machine_type: &str,
        spot: bool,
    ) -> f64 {
        let hours = active_seconds.to_f64().unwrap_or(0.0) / SECONDS_PER_HOUR;
        let compute = hours * Self::hourly_vm_rate(machine_type, spot);
        let disk = disk_gb_months.max(0.0) * PD_SSD_USD_PER_GB_MONTH;
        ((compute + disk) * 10000.0).round() / 10000.0
    }

    pub fn check_budget(
        state: &GcpVmState,
        cfg: &GcpVmConfig,
        now_secs: i64,
    ) -> Result<(), GcpError> {
        let clean = cfg.normalized();
        let current_month = GcpVmState::month_key(now_secs);
        if state.month != current_month {
            return Ok(());
        }
        if state.estimated_usd >= clean.monthly_cap_usd {
            return Err(GcpError::BudgetReached {
                spent_usd: state.estimated_usd,
                cap_usd: clean.monthly_cap_usd,
            });
        }
        Ok(())
    }

    pub fn add_elapsed(
        state: &mut GcpVmState,
        delta_secs: u64,
        cfg: &GcpVmConfig,
        now_secs: i64,
    ) -> bool {
        let clean = cfg.normalized();
        state.rollover_if_needed(now_secs);
        state.active_seconds = state.active_seconds.saturating_add(delta_secs);
        let month_frac = delta_secs.to_f64().unwrap_or(0.0) / SECONDS_PER_MONTH;
        state.disk_gb_months += f64::from(clean.disk_gb) * month_frac;
        state.estimated_usd = Self::estimate_usd(
            state.active_seconds,
            state.disk_gb_months,
            &clean.machine_type,
            clean.spot,
        );
        state.budget_reached = state.estimated_usd >= clean.monthly_cap_usd;
        state.budget_reached
    }
}
