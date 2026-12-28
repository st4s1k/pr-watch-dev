use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = "healthlook.json";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Found {
    pub key: String,
    pub source: String,
    pub what: String,
    pub since: String,
    #[serde(default)]
    pub clears: bool,
    #[serde(default)]
    pub who: String,
}

pub struct HealthLook {
    pub at: i64,
    pub failed: String,
    pub problems: Vec<Found>,
}

impl HealthLook {
    pub fn problems_of(text: &str) -> Result<Vec<Found>, Error> {
        let got: Value = serde_json::from_str(text)?;
        got["problems"]
            .as_array()
            .ok_or_else(|| Error::Unread(format!("{FILE} has no problems list")))?
            .iter()
            .map(|p| Ok(serde_json::from_value(p.clone())?))
            .collect()
    }

    pub fn of(text: &str) -> HealthLook {
        let got: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        HealthLook {
            at: got["at"].as_i64().unwrap_or(0),
            failed: got["failed"].as_str().unwrap_or("").to_string(),
            problems: HealthLook::problems_of(text).unwrap_or_default(),
        }
    }
}
