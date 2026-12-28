use super::clock::Clock;
use super::health::Health;
use super::moves::Move;
use super::signal::Signal;
use super::state::WatchState;
use crate::cmds::files::pretty;
use crate::Error;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde_json::json;

pub use prw_dev_reader::watchdog::flowlook::{EVERY, FILE};

pub struct FlowLook {
    pub at: i64,
    pub failed: String,
    pub signals: Vec<Signal>,
}

impl FlowLook {
    pub(crate) fn of(text: &str) -> FlowLook {
        let got = prw_dev_reader::watchdog::flowlook::FlowLook::of(text);
        FlowLook {
            at: got.at,
            failed: got.failed,
            signals: got.signals,
        }
    }

    fn save(&self, state: &dyn WatchState) {
        state.write(
            FILE,
            &format!(
                "{}\n",
                pretty(&json!({"at": self.at, "failed": self.failed, "signals": self.signals}))
            ),
        );
    }

    fn reads(health: &dyn Health, now: Timestamp) -> Result<Vec<Move>, Error> {
        let yesterday = (now - SignedDuration::from_hours(24))
            .to_zoned(TimeZone::UTC)
            .strftime("%Y-%m-%d")
            .to_string();
        Move::all_of(&health.moves(&yesterday)?)
            .ok_or_else(|| Error::Unread("prw state moves gave no moves list".to_string()))
    }

    pub fn run(clock: &dyn Clock, state: &dyn WatchState, health: &dyn Health) {
        let saved = FlowLook::of(&state.read(FILE));
        let at = clock.seconds();
        if at - saved.at < EVERY {
            return;
        }
        let now = Timestamp::from_second(at).unwrap_or_default();
        let moves = match FlowLook::reads(health, now) {
            Ok(read) => read,
            Err(failed) => {
                let failed = failed.to_string();
                if failed != saved.failed {
                    state.say(&format!("watchdog: flow: {failed}"));
                }
                return FlowLook {
                    at,
                    failed,
                    ..saved
                }
                .save(state);
            }
        };
        let open = Signal::all_of(&moves, now);
        let signals = Signal::merged(
            &saved.signals,
            open,
            &now.strftime("%Y-%m-%dT%H:%M:%S.000Z").to_string(),
        );
        FlowLook {
            at,
            failed: String::new(),
            signals,
        }
        .save(state);
    }
}
