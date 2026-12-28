use super::clock::Clock;
use super::release::ShipRelease;

pub use prw_dev_reader::ship::macwait::MacWait;

pub const POLL: u64 = 10;
const GOES_ON: &str = "goes on: no ticket waits";

#[derive(Default)]
pub struct Hold {
    pub said: String,
    pub told: String,
}

pub fn waiting(release: &dyn ShipRelease, h: &mut Hold) -> Vec<MacWait> {
    match release.mac_waits() {
        Ok(list) => {
            h.told.clear();
            list
        }
        Err(why) => {
            let why = why.to_string();
            if h.told != why {
                release.say(&format!("  mac-waits: {why}: the runners go on as before"));
            }
            h.told = why;
            vec![]
        }
    }
}

pub fn holds(release: &dyn ShipRelease, h: &mut Hold, prefix: &str) -> bool {
    let list = waiting(release, h);
    if !list.is_empty() {
        let line = MacWait::hold_line(&list, prefix);
        if line != h.said {
            release.say(&line);
        }
        h.said = line;
        return true;
    }
    if !h.said.is_empty() {
        release.say(&format!("{prefix}{GOES_ON}"));
        h.said.clear();
    }
    false
}

pub fn hold_while(clock: &dyn Clock, release: &dyn ShipRelease, h: &mut Hold) {
    let mut waited = false;
    while holds(release, h, "  ") {
        if !waited {
            crate::standing::update_current(|s, now| {
                s.set_wait(crate::standing::WaitWhy::Hold, None, now);
            });
            waited = true;
        }
        clock.sleep(POLL);
    }
    if waited {
        crate::standing::update_current(crate::standing::Standing::clear_wait);
    }
}
