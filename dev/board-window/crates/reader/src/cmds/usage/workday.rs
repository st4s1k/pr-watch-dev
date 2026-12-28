use super::{DAY, WEEK};
use crate::clock::Clock;
use jiff::tz::TimeZone;
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Reserve {
    pub per_day: f64,
    pub days_left: f64,
    pub kept: f64,
    pub keep_day: f64,
    pub measured: bool,
    #[serde(default)]
    pub end: Option<f64>,
    #[serde(default)]
    pub pool: bool,
}

impl Reserve {
    pub fn of(own: f64, now: i64, reset: i64, keep_day: f64, end: f64, tz: &TimeZone) -> Reserve {
        let days = |ms: i64| ms.to_f64().unwrap_or_default() / DAY.to_f64().unwrap_or(1.0);
        let days_gone = days(now - (reset - WEEK)).max(1.0);
        let days_left = days(reset - now).max(0.0);
        let per_day = own / days_gone;
        if own > 0.0 {
            return Reserve {
                per_day,
                days_left,
                kept: (per_day * days_left).clamp(0.0, 100.0),
                keep_day,
                measured: true,
                end: Some(end),
                pool: false,
            };
        }
        Reserve {
            per_day: 0.0,
            days_left,
            kept: Clock::kept_left(now, reset, end, keep_day, None, 100.0, tz).unwrap_or(0.0),
            keep_day,
            measured: false,
            end: Some(end),
            pool: false,
        }
    }

    pub fn pool(now: i64, reset: i64, keep_day: f64, end: f64, tz: &TimeZone) -> Reserve {
        Reserve {
            per_day: 0.0,
            days_left: Clock::workdays_left(now, reset, end, tz)
                .and_then(|n| n.to_f64())
                .unwrap_or_default(),
            kept: Clock::kept_left(now, reset, end, keep_day, None, 100.0, tz).unwrap_or(0.0),
            keep_day,
            measured: false,
            end: Some(end),
            pool: true,
        }
    }

    fn said(x: f64) -> String {
        let text = format!("{x:.1}");
        text.strip_suffix(".0").unwrap_or(&text).to_string()
    }

    pub fn words(&self) -> String {
        if self.pool {
            format!(
                "{} work days left, {} % kept",
                Reserve::said(self.days_left),
                Reserve::said(self.kept)
            )
        } else if self.measured {
            format!(
                "own sessions {} % a day, {} days left, {} % kept",
                Reserve::said(self.per_day),
                Reserve::said(self.days_left),
                Reserve::said(self.kept)
            )
        } else {
            format!(
                "no own use yet this week, {} % a work day kept",
                Reserve::said(self.keep_day)
            )
        }
    }
}
