use super::files::update_record;
use crate::cmds::devhome::DevHome;
use crate::error::Error;
use serde_json::Value;
use std::path::Path;

const KINDS: [&str; 8] = [
    "seen",
    "stop-seen",
    "tries",
    "shipped",
    "doneSeen",
    "pause-here",
    "waited",
    "left",
];
pub const USAGE: &str = "usage: lane-mark <lane> <kind> <text>";

pub struct LaneMark;

impl LaneMark {
    pub(crate) fn file_name(lane: &str) -> String {
        prw_dev_reader::cmds::lanemark::LaneMark::file_name(lane)
    }

    pub fn pause_here(state: &Path, lane: &str) -> String {
        prw_dev_reader::cmds::lanemark::LaneMark::pause_here(state, lane)
    }

    pub fn run(tools: &Path, args: &[String]) -> Result<String, Error> {
        let at = |i: usize| args.get(i).map_or("", String::as_str);
        let (lane, kind, text) = (at(0), at(1), at(2));
        if !KINDS.contains(&kind) {
            return Err(Error::Usage(USAGE.into()));
        }
        let state = DevHome::of(tools).join("state");
        update_record(&state.join(Self::file_name(lane)), |marks| {
            marks.insert(kind.into(), Value::String(format!("{text}\n")));
        })?;
        Ok(String::new())
    }
}
