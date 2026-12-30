pub mod alerts;
pub mod autoscale;
pub mod flowlook;
pub mod healthlook;
pub mod moves;
pub mod signal;
pub mod world;

pub mod daily {
    pub const FINDER: &str = "pr-watch-finder";
    pub const FINDER_TRIED: &str = ".watchdog-finder";
    pub const FINDER_DEMAND_GAP: i64 = 2 * 3600;
    pub const OPTIMIZER: &str = "pr-watch-optimizer";
    pub const OPTIMIZER_TRIED: &str = ".watchdog-optimizer";
    pub const OPTIMIZER_DEMAND_GAP: i64 = 4 * 3600;
    pub const SECURITY: &str = "pr-watch-security";
    pub const SECURITY_TRIED: &str = ".watchdog-security";
    pub const UX_AUDIT: &str = "pr-watch-ux";
    pub const UX_AUDIT_TRIED: &str = ".watchdog-ux";
    pub const UX_AUDIT_DEMAND_GAP: i64 = 6 * 3600;
}

pub mod handover {
    pub const HANDOVER_SESSION: &str = "pr-watch-dev-handover";
}

pub mod pressure {
    pub const PROC_WHY: &str = "process count high";
}

pub mod trouble {
    pub const CUT: &str = "pr-watch-release-again";
}
