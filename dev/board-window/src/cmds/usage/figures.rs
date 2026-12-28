use super::extra::Extra;
use super::falls::Falls;
use super::logs::{Logs, Row};
use super::look::{self, Pace};
use super::week::{Reading, Source};
use super::workday::reserve_now;
use super::{World, DAY, HOUR, WEEK};
use crate::reader::gaterule::{Gate, Mode};
use crate::Error;
use num_traits::ToPrimitive;
use serde_json::json;

pub use prw_dev_reader::cmds::usage::figures::Figures;

fn keep_calibration(w: &World, r: &Reading, rows: &[Row], now: i64) {
    let file = w.usage("usage-calibration.json");
    let mut cal = w
        .json(&file)
        .and_then(|c| c.as_object().cloned())
        .unwrap_or_default();
    let week_units = Row::sum(rows, |row| row.at >= r.week_reset - WEEK);
    cal.insert("at".into(), json!(World::iso(now)));
    cal.insert("week_reset".into(), json!(World::iso(r.week_reset)));
    cal.insert(
        "week_per_pct".into(),
        json!(week_units / (r.week + Falls::read(w, r.week_reset).back())),
    );
    if let (Some(window), Some(window_reset)) = (r.window.filter(|v| *v >= 1.0), r.window_reset) {
        cal.insert("window_reset".into(), json!(World::iso(window_reset)));
        cal.insert(
            "window_per_pct".into(),
            json!(Row::sum(rows, |row| row.at >= window_reset - 5 * HOUR) / window),
        );
    } else if r.no_window {
        cal.remove("window_reset");
        cal.remove("window_per_pct");
    }
    w.put(&file, &serde_json::Value::Object(cal));
}

pub fn read(w: &World, now: i64) -> Result<Figures, Error> {
    let rows = Logs::new(w).since(now - WEEK);
    of(w, now, &rows).map(|(f, _, _)| f)
}

pub(super) fn of(w: &World, now: i64, rows: &[Row]) -> Result<(Figures, f64, i64), Error> {
    let g = Gate::read(w.json(&w.state("gate.json")).as_ref());
    let Some(r) = Reading::read(w, now, rows) else {
        return Err(Error::Refused("no calibration: prw-dev run usage --calibrate <week %> <5h %> <week reset ISO> <5h reset ISO>, from /usage".into()));
    };
    if !r.used.is_finite() || !r.week.is_finite() {
        return Err(Error::Refused(
            "the calibration has 0 units in 1 % of the week: prw-dev run usage --calibrate again"
                .into(),
        ));
    }
    let pace = look::look(w, &g, rows, r.used, r.week_reset, now);
    if r.source == Source::Live && r.week >= 1.0 {
        keep_calibration(w, &r, rows, now);
    }
    let time = |at: Option<i64>| at.map_or(String::new(), |at| w.said(at, "%a %H:%M"));
    let extra = Extra::last(w);
    let figures = Figures {
        window: r.window.map(Figures::whole),
        window_resets: match (r.window, r.window_reset) {
            (_, Some(at)) => w.said(at, "%H:%M"),
            (Some(_), None) => "none open".to_string(),
            _ => String::new(),
        },
        window_reset_at: r.window_reset,
        week: Figures::whole(r.week),
        week_resets: w.said(r.week_reset, "%a %d %H:%M"),
        week_used: (r.source == Source::Live && (r.used - r.week).abs() >= f64::EPSILON)
            .then(|| Pace::r1(r.used)),
        calendar: Some(pace.calendar),
        pace: pace.words,
        back: time(pace.back),
        opens: time(pace.opens),
        free: pace.free,
        estimated: r.source != Source::Live,
        reserve: (g.mode == Mode::Workdays)
            .then(|| reserve_now(w, rows, r.used, r.week_reset, now, &g)),
        read_at: r.read_at.map_or(String::new(), |at| w.said(at, "%a %H:%M")),
        plan: r.plan.as_deref().map_or(String::new(), Figures::shown),
        no_window: r.no_window,
        extra_used: extra.as_ref().map(|e| e.used),
        extra_limit: extra.and_then(|e| e.limit),
        left_a_day: Some(Figures::whole(
            (100.0 - r.week)
                / ((r.week_reset - now).to_f64().unwrap_or_default()
                    / DAY.to_f64().unwrap_or_default())
                .max(0.01),
        )),
    };
    Ok((figures, r.used, r.week_reset))
}
