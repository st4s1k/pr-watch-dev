use crate::cmds::files::update_record;
use crate::error::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

pub const MODES: [&str; 3] = ["normal", "auto", "away"];
const BACKPACK_KEYS: [&str; 2] = ["paused", "hotspot_routers"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevMode {
    #[default]
    Normal,
    Auto,
    Away,
}

impl DevMode {
    pub fn word(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Auto => "auto",
            Self::Away => "away",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "auto" => Self::Auto,
            "away" | "night" | "remote" | "backpack" => Self::Away,
            _ => Self::Normal,
        }
    }

    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::Auto,
            Self::Auto => Self::Away,
            Self::Away => Self::Normal,
        }
    }

    pub fn is_away(self) -> bool {
        self == Self::Away
    }

    pub fn decides_alone(self) -> bool {
        matches!(self, Self::Auto | Self::Away)
    }
}

pub struct Away {
    pub file: PathBuf,
}

impl Away {
    pub fn here() -> Away {
        Away {
            file: PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".pr-watch/dev-mode.json"),
        }
    }

    fn raw_mode(&self) -> Option<String> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&self.file).ok()?).ok()?;
        v.get("mode")?.as_str().map(str::to_string)
    }

    pub fn dev_mode(&self) -> DevMode {
        self.raw_mode()
            .as_deref()
            .map_or(DevMode::Normal, DevMode::parse)
    }

    pub fn mode(&self) -> Option<String> {
        let mode = self.raw_mode()?;
        match mode.as_str() {
            "auto" | "away" | "night" | "remote" | "backpack" => Some(mode),
            _ => None,
        }
    }

    pub fn is_away(&self) -> bool {
        self.dev_mode().is_away()
    }

    pub fn decides_alone(&self) -> bool {
        self.dev_mode().decides_alone()
    }

    pub fn set_mode(&self, mode: &str) -> Result<(), Error> {
        update_record(&self.file, |record| {
            record.insert("mode".into(), mode.into());
            for key in BACKPACK_KEYS {
                record.remove(key);
            }
        })
    }
}
