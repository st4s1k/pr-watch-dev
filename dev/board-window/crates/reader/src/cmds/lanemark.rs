use crate::reader::holds::PAUSE_ROWS;
use serde_json::Value;
use std::path::Path;

pub struct LaneMark;

impl LaneMark {
    pub fn file_name(lane: &str) -> String {
        let name = if lane.is_empty() || lane == "runner" {
            "queue"
        } else {
            lane
        };
        let id = PAUSE_ROWS
            .iter()
            .find(|(_, state)| *state == name)
            .map_or(name, |(id, _)| *id);
        format!("lane-{id}.json")
    }

    pub fn pause_here(state: &Path, lane: &str) -> String {
        let marks: Option<Value> = std::fs::read_to_string(state.join(Self::file_name(lane)))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        marks
            .as_ref()
            .and_then(|marks| {
                let value = &marks["pause-here"];
                value
                    .as_str()
                    .or_else(|| value.get("at").and_then(Value::as_str))
            })
            .unwrap_or("")
            .to_string()
    }
}
