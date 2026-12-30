use crate::cmds::files::pretty;
use crate::reader::when::When;
use crate::Error;
use jiff::{Timestamp, Zoned};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

pub const UX_AUDIT_FILE: &str = "ux-audit.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UxAuditState {
    pub cursor: usize,
    pub last_run_at: i64,
    pub last_group: String,
    pub audited_screens: Vec<String>,
    pub mechanical_hits: usize,
    pub queued: usize,
    pub topics: usize,
}

impl UxAuditState {
    pub fn of(text: &str) -> UxAuditState {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn read(path: &Path) -> Result<UxAuditState, Error> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(UxAuditState::default())
            }
            Err(err) => {
                return Err(Error::IoAt {
                    at: path.display().to_string(),
                    source: err,
                })
            }
        };
        serde_json::from_str(&text)
            .map_err(|err| Error::Unread(format!("state/{UX_AUDIT_FILE} does not parse: {err}")))
    }

    pub fn to_json(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        format!("{}\n", pretty(&value))
    }

    pub fn summary_tip(&self, now: &Zoned) -> String {
        let last = if self.last_run_at > 0 {
            When::said(
                Timestamp::from_second(self.last_run_at).unwrap_or_default(),
                now,
            )
        } else {
            "none yet".to_string()
        };
        let group = if self.last_group.is_empty() {
            "none yet".to_string()
        } else {
            self.last_group.clone()
        };
        let screens = if self.audited_screens.is_empty() {
            "none".to_string()
        } else {
            self.audited_screens.join(", ")
        };
        format!(
            "Last group: {group} ({last}).\nScreens: {screens}.\nFindings: {} mechanical · {} queued · {} asking topics.",
            self.mechanical_hits, self.queued, self.topics
        )
    }
}
