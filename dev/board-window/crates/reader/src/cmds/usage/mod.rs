pub mod chatroom;
pub mod falls;
pub mod figures;
pub mod gate;
pub mod kept;
pub mod lines;
pub mod look;
pub mod workday;

use jiff::Timestamp;

pub const SECOND: i64 = 1000;
pub const MINUTE: i64 = 60 * SECOND;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;
pub const WEEK: i64 = 7 * DAY;

pub struct World;

impl World {
    pub fn iso(ms: i64) -> String {
        let at = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
        let whole = at.strftime("%Y-%m-%dT%H:%M:%S");
        if ms.rem_euclid(1000) == 0 {
            format!("{whole}+00:00")
        } else {
            format!("{whole}.{:03}000+00:00", ms.rem_euclid(1000))
        }
    }
}
