use crate::cmds::files::put_unique;
use serde_json::{json, Value};
use std::path::Path;

pub const CAP_FILE: &str = "autoscale-cap.json";

pub fn read_cap(text: &str) -> Option<String> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("reason")?.as_str().map(str::trim).map(String::from))
        .filter(|s| !s.is_empty())
}

pub fn write_cap(state: &Path, reason: Option<&str>) {
    let path = state.join(CAP_FILE);
    match reason.map(str::trim).filter(|s| !s.is_empty()) {
        Some(reason) => {
            let body = json!({ "reason": reason }).to_string();
            if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
                if let Some(parent) = path.parent() {
                    if let Err(err) = std::fs::create_dir_all(parent) {
                        eprintln!("autoscale: could not create {}: {err}", parent.display());
                    }
                }
                if let Err(err) = put_unique(&path, &body) {
                    eprintln!("autoscale: could not write {}: {err}", path.display());
                }
            }
        }
        None => {
            if let Err(err) = std::fs::remove_file(&path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("autoscale: could not remove {}: {err}", path.display());
                }
            }
        }
    }
}
