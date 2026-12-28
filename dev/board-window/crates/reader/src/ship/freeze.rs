const THREE_HOURS: i64 = 3 * 3600;
const TWELVE_HOURS: i64 = 12 * 3600;

pub const LISTS: [&str; 1] = ["bugs"];

pub struct Freeze;

impl Freeze {
    pub fn wait_end(tag_at: i64, gate_holds: bool) -> i64 {
        tag_at
            + if gate_holds {
                THREE_HOURS
            } else {
                TWELVE_HOURS
            }
    }
}
