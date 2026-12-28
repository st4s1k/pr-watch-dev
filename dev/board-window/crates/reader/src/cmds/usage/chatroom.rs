use super::lines::Line;
use jiff::tz::TimeZone;
use serde_json::Value;

pub struct ChatRoom;

const ITEM_AGENT_UNITS: f64 = 60_000.0;

impl ChatRoom {
    pub fn room(used: f64, now: i64, reset: i64, tz: &TimeZone) -> (Line, i64, f64) {
        let line = Line::week(used, now, reset);
        let until = Line::next_day(Line::day_start(now, reset, tz), reset, tz).min(reset);
        (line, until, line.climb(until))
    }

    pub fn price(cal: &Value) -> Option<f64> {
        cal["week_per_pct"]
            .as_f64()
            .filter(|p| *p > 0.0)
            .map(|p| ITEM_AGENT_UNITS / p)
    }

    fn agents_words(room: f64, price: Option<f64>) -> String {
        match price {
            Some(price) if price > 0.0 && room >= price => {
                format!(
                    " item agents: about {} fit, {price:.2} % each.",
                    (room / price).floor()
                )
            }
            Some(price) => format!(" item agents: none fit, {price:.2} % each."),
            None => String::new(),
        }
    }

    pub fn room_words(
        time: &str,
        used: f64,
        line: &Line,
        room: f64,
        when: &str,
        reset: &str,
        price: Option<f64>,
    ) -> String {
        let rule = if room < 0.05 {
            "no room: start only agents the maintainer asked for."
        } else {
            "start agents only within room."
        };
        format!(
            "now {time} · week: used {used:.1} %, line {:.1} % now +{:.1} %/day to {reset}, room {room:.1} % until {when} (all work). {rule}{}",
            line.y0,
            line.per_day(),
            Self::agents_words(room, price),
        )
    }
}
