use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub const AUTO_PICK_FILE: &str = "auto-pick.json";
pub const AUTO_PICK_PREFIX: &str = "pr-watch-auto-pick-";
pub const AUTO_PICK_TABS: [&str; 4] = ["by-size", "jobs", "runners", "autoscale"];

pub fn session_name_for(tab: &str) -> String {
    format!("{AUTO_PICK_PREFIX}{tab}")
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct AutoPickEntry {
    pub running: bool,
    pub summary: String,
    pub has_undo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct AutoPickState {
    pub entries: BTreeMap<String, AutoPickEntry>,
}

impl AutoPickState {
    pub fn key(tab: &str, source: Option<&str>) -> String {
        match (tab, source) {
            ("by-size" | "jobs", Some(word)) if !word.is_empty() => format!("{tab}:{word}"),
            _ => tab.to_string(),
        }
    }

    pub fn entry(&self, tab: &str, source: Option<&str>) -> Option<&AutoPickEntry> {
        self.entries.get(&Self::key(tab, source))
    }

    pub fn entry_mut(&mut self, tab: &str, source: Option<&str>) -> &mut AutoPickEntry {
        self.entries.entry(Self::key(tab, source)).or_default()
    }

    pub fn is_tab_running(&self, tab: &str) -> bool {
        let prefix = format!("{tab}:");
        self.entries
            .iter()
            .any(|(k, e)| e.running && (k == tab || k.starts_with(&prefix)))
    }

    pub fn from_text(text: &str) -> Self {
        serde_json::from_str::<Self>(text).unwrap_or_default()
    }

    pub fn read(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::from_text(&text))
            .unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string()) + "\n"
    }
}
