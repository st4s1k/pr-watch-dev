use crate::cmds::files::pretty;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const FILE: &str = "github-alerts.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AlertNotice {
    pub key: String,
    pub words: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub urgent: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlockedEndpoint {
    pub status: u16,
    pub at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AlertState {
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub seen: BTreeSet<String>,
    #[serde(default)]
    pub blocked: BTreeMap<String, BlockedEndpoint>,
    #[serde(default)]
    pub notices: Vec<AlertNotice>,
}

impl AlertState {
    pub fn of(text: &str) -> AlertState {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        format!("{}\n", pretty(&value))
    }
}
