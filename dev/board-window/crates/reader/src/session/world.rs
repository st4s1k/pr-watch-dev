use super::masters::Masters;
use super::pool::KeyRest;
use super::sourcepick::{DiskSourceState, OnGate};
use crate::cmds::files::object;
use crate::cmds::usage;
use crate::reader::gateheld::GateHeld;
use crate::reader::holds::iso;
use crate::reader::settings::HeldPool;
use crate::reader::sources::{Orders, Step};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use serde_json::Value;
use std::fs;
use std::path::Path;

pub fn source_state(state: &Path, now: Timestamp) -> DiskSourceState {
    let orders = Orders::read(state).0;
    let zoned = now.to_zoned(TimeZone::system());
    let credit_used_up_at = object(&state.join("api-credit.json"))
        .get("used_up_at")
        .and_then(Value::as_str)
        .and_then(|t| t.parse::<Timestamp>().ok())
        .map(Timestamp::as_second);
    let week_full = fs::read_to_string(state.join(".progress-usage"))
        .ok()
        .and_then(|text| {
            serde_json::from_str::<Result<usage::figures::Figures, String>>(&text).ok()
        })
        .and_then(Result::ok)
        .is_some_and(|line| line.week_used.unwrap_or(line.week) >= 100.0);
    let gate_held = object(&state.join("gate-pools.json"))
        .iter()
        .filter(|(_, held)| GateHeld::lasts(held, &zoned))
        .filter_map(|(word, held)| {
            let step = Step::parse(word)?;
            let goes_on = held
                .get("goes_on")
                .and_then(Value::as_str)
                .and_then(iso)
                .map(Timestamp::as_second);
            Some(HeldPool { step, goes_on })
        })
        .collect();
    DiskSourceState {
        masters: Masters::of(state),
        key_rests: Step::ALL.map(|step| KeyRest::until(state, step, now)),
        quota: crate::reader::quota::read_file(state),
        credit_used_up_at,
        week_full,
        gate_held,
        on_gate: OnGate::of(orders.gate_fallback),
        pinned: orders.pinned,
        now,
    }
}
