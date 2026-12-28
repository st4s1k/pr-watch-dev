use super::signal::Signal;
use serde_json::Value;

pub const EVERY: i64 = 600;
pub const FILE: &str = "flow.json";

pub struct FlowLook {
    pub at: i64,
    pub failed: String,
    pub signals: Vec<Signal>,
}

impl FlowLook {
    pub fn of(text: &str) -> FlowLook {
        let got: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let signals = got["signals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| serde_json::from_value(s.clone()).ok())
            .collect();
        FlowLook {
            at: got["at"].as_i64().unwrap_or(0),
            failed: got["failed"].as_str().unwrap_or("").to_string(),
            signals,
        }
    }
}
