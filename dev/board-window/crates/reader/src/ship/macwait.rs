use crate::progress::lines::Lines;
use crate::whole::Whole;
use crate::Error;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct MacWait {
    pub pid: i64,
    pub since: Option<f64>,
    pub folder: String,
    pub key: Option<String>,
}

impl MacWait {
    pub fn list_of(json: &Value) -> Result<Vec<MacWait>, Error> {
        let Some(waits) = json["waits"].as_array() else {
            return Err(Error::Unread(
                "prw mac-waits gave no waits list".to_string(),
            ));
        };
        let one = |m: &Value| MacWait {
            pid: m["pid"].as_i64().unwrap_or(0),
            since: m["since"].as_f64().filter(|t| t.is_finite()),
            folder: m["folder"].as_str().unwrap_or("").to_string(),
            key: m["key"].as_str().map(String::from),
        };
        Ok(waits.iter().filter(|m| m.is_object()).map(one).collect())
    }

    fn who(&self) -> &str {
        let folder = self.folder.split('/').rfind(|part| !part.is_empty());
        self.key
            .as_deref()
            .filter(|k| !k.is_empty())
            .or(folder)
            .unwrap_or("a session")
    }

    pub fn who_waits(waits: &[MacWait]) -> String {
        let names: Vec<&str> = waits.iter().map(MacWait::who).collect();
        format!(
            "{} {} for the Mac",
            names.join(", "),
            if waits.len() > 1 { "wait" } else { "waits" }
        )
    }

    fn since_words(waits: &[MacWait]) -> String {
        let oldest = waits.iter().filter_map(|m| m.since).min_by(f64::total_cmp);
        oldest
            .and_then(|t| jiff::Timestamp::from_millisecond(Whole::of(t * 1000.0)).ok())
            .map(|at| format!(" since {}", Lines::hm(at)))
            .unwrap_or_default()
    }

    pub fn hold_line(waits: &[MacWait], prefix: &str) -> String {
        format!(
            "{prefix}holds: {}{}",
            Self::who_waits(waits),
            Self::since_words(waits)
        )
    }

    pub fn held_words(waits: &[MacWait]) -> String {
        let names: Vec<&str> = waits.iter().map(MacWait::who).collect();
        format!(
            "{} {} the Mac{}",
            names.join(", "),
            if waits.len() > 1 { "use" } else { "uses" },
            Self::since_words(waits)
        )
    }
}
