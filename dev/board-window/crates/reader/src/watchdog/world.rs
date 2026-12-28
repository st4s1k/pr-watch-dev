use crate::cmds::usage::kept::KeptUsage;
use crate::reader::sources::{Pool, Step, Way};
use crate::session::pool::KeyRest;
use std::path::Path;

pub fn claude_has_room_in(home: &Path, now: jiff::Timestamp) -> bool {
    !KeyRest::is_there(&home.join("state"), Step::Subscription)
        && KeptUsage::read(home, now).is_none_or(|kept| kept.has_room())
}

pub fn agy_has_room_in(state: &Path, now: jiff::Timestamp) -> bool {
    let ds = crate::session::world::source_state(state, now);
    [
        Step::Agy(Pool::Claude, Way::Subscription),
        Step::Agy(Pool::Gemini, Way::Subscription),
    ]
    .iter()
    .any(|&step| ds.step_ready(step))
}
