pub mod auth;
pub mod client;
pub mod config;
pub mod spend;
pub mod ssh;
pub mod state;

use crate::Error;

#[derive(Debug, thiserror::Error)]
pub enum GcpError {
    #[error("GCP monthly budget reached (${spent_usd:.2} of ${cap_usd:.2})")]
    BudgetReached { spent_usd: f64, cap_usd: f64 },
    #[error("GCP VM not configured: {0}")]
    NotConfigured(String),
    #[error("no GCP service account key saved in keychain")]
    NoCredentials,
    #[error("GCP auth failed: {0}")]
    Auth(String),
    #[error("GCP API HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("GCP network error: {0}")]
    Network(String),
    #[error("GCP SSH error: {0}")]
    Ssh(String),
    #[error("GCP keychain error: {0}")]
    Keychain(String),
    #[error("GCP VM preempted: {0}")]
    Preempted(String),
    #[error("GCP invalid value: {0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<GcpError> for Error {
    fn from(err: GcpError) -> Error {
        Error::Failed(err.to_string())
    }
}

pub trait Clock: Send + Sync {
    fn now_secs(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> i64 {
        jiff::Timestamp::now().as_second()
    }
}
