pub mod config;
pub mod state;

use crate::Error;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const SERVICE_GCP_SA: &str = "prw-dev-gcp-sa";
pub const ACCOUNT_GCP_SA: &str = "service-account";

pub trait GcpKeyStore: Send + Sync {
    fn save(&self, raw_json: &str) -> Result<(), GcpError>;
    fn clear(&self) -> Result<(), GcpError>;
}

pub struct ShellGcpKeyStore {
    pub tools: PathBuf,
}

impl GcpKeyStore for ShellGcpKeyStore {
    fn save(&self, raw_json: &str) -> Result<(), GcpError> {
        let mut child = crate::program::Program::part(&self.tools)
            .args(["gcp", "save-key"])
            .current_dir(&self.tools)
            .env("PRW_BY", "board")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(raw_json.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        if out.status.success() {
            return Ok(());
        }
        let why = [
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| format!("exit {}", out.status.code().unwrap_or(1)));
        Err(GcpError::Auth(why))
    }

    fn clear(&self) -> Result<(), GcpError> {
        let out = crate::program::Program::part(&self.tools)
            .args(["gcp", "clear-key"])
            .current_dir(&self.tools)
            .env("PRW_BY", "board")
            .stdin(Stdio::null())
            .output()?;
        if out.status.success() {
            return Ok(());
        }
        let why = [
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| format!("exit {}", out.status.code().unwrap_or(1)));
        Err(GcpError::Keychain(why))
    }
}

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
    #[error("GCP API HTTP {status}: {}", summarize_http_body(body))]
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

pub fn has_saved_key() -> bool {
    let program = std::env::var_os("PRW_SECURITY_COMMAND")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || cfg!(target_os = "macos").then(|| std::path::PathBuf::from("/usr/bin/security")),
            |value| Some(std::path::PathBuf::from(value)),
        );
    let Some(program) = program else {
        return false;
    };
    Command::new(program)
        .args([
            "find-generic-password",
            "-s",
            SERVICE_GCP_SA,
            "-a",
            ACCOUNT_GCP_SA,
            "-w",
        ])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| {
            out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
        })
}

pub fn summarize_http_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "empty response".to_string();
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(msg) = val
            .get("error")
            .and_then(|err| err.get("message"))
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return cap_text(msg.trim(), 200);
        }
        if let Some(first) = val
            .get("error")
            .and_then(|err| err.get("errors"))
            .and_then(serde_json::Value::as_array)
            .and_then(|list| list.first())
        {
            let code = first
                .get("code")
                .or_else(|| first.get("reason"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let msg = first
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let joined = match (code.is_empty(), msg.is_empty()) {
                (false, false) => format!("{code}: {msg}"),
                (false, true) => code.to_string(),
                (true, false) => msg.to_string(),
                (true, true) => String::new(),
            };
            if !joined.is_empty() {
                return cap_text(&joined, 200);
            }
        }
    }
    let plain = strip_html(trimmed);
    if plain.is_empty() {
        "unexpected error response".to_string()
    } else {
        cap_text(&plain, 200)
    }
}

fn strip_html(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = find_ascii_ci(rest, "<style") {
        cleaned.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(end) = find_ascii_ci(after, "</style>") {
            rest = &after[end + "</style>".len()..];
        } else {
            rest = "";
            break;
        }
    }
    cleaned.push_str(rest);

    let mut out = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    for ch in cleaned.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    lower.find(&needle.to_ascii_lowercase())
}

fn cap_text(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}
