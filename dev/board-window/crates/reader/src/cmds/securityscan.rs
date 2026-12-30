use crate::cmds::files::pretty;
use crate::reader::when::When;
use crate::watchdog::alerts::AlertNotice;
use crate::Error;
use jiff::{Timestamp, Zoned};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

pub const SECURITY_FILE: &str = "security-scan.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SecuritySummary {
    pub cves: usize,
    pub secrets: usize,
    pub static_hits: usize,
    pub gh_alerts: usize,
    pub ai_queued: usize,
    pub ai_topics: usize,
}

impl SecuritySummary {
    pub fn has_findings(&self) -> bool {
        self.cves > 0 || self.secrets > 0 || self.static_hits > 0 || self.gh_alerts > 0
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SecurityState {
    pub last_commit_sha: String,
    pub last_dev_commit_sha: String,
    pub last_commit_at: i64,
    pub last_full_at: i64,
    pub summary: SecuritySummary,
    pub missing_tools: Vec<String>,
    pub notices: Vec<AlertNotice>,
}

impl SecurityState {
    pub fn of(text: &str) -> SecurityState {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn read(path: &Path) -> Result<SecurityState, Error> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SecurityState::default())
            }
            Err(err) => {
                return Err(Error::IoAt {
                    at: path.display().to_string(),
                    source: err,
                })
            }
        };
        serde_json::from_str(&text)
            .map_err(|err| Error::Unread(format!("state/{SECURITY_FILE} does not parse: {err}")))
    }

    pub fn to_json(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        format!("{}\n", pretty(&value))
    }

    pub fn last_run_at(&self) -> Option<i64> {
        let newest = self.last_commit_at.max(self.last_full_at);
        (newest > 0).then_some(newest)
    }

    pub fn summary_tip(&self, now: &Zoned) -> String {
        let sha = if self.last_commit_sha.is_empty() {
            "none yet".to_string()
        } else {
            self.last_commit_sha.chars().take(12).collect()
        };
        let full = if self.last_full_at > 0 {
            When::said(
                Timestamp::from_second(self.last_full_at).unwrap_or_default(),
                now,
            )
        } else {
            "none yet".to_string()
        };
        let s = &self.summary;
        let mut lines = vec![format!("Last commit scanned: {sha}.")];
        if !self.last_dev_commit_sha.is_empty() {
            let dev_sha: String = self.last_dev_commit_sha.chars().take(12).collect();
            lines.push(format!("Last dev commit scanned: {dev_sha}."));
        }
        lines.push(format!("Last full scan: {full}."));
        lines.push(format!(
            "Last counts: {} CVEs · {} secrets · {} static · {} GitHub alerts · {} AI queued · {} AI topics.",
            s.cves, s.secrets, s.static_hits, s.gh_alerts, s.ai_queued, s.ai_topics
        ));
        if !self.missing_tools.is_empty() {
            lines.push(format!("Missing tools: {}.", self.missing_tools.join(", ")));
        }
        lines.join("\n")
    }
}
