use super::workday::Reserve;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Figures {
    pub window: Option<f64>,
    pub window_resets: String,
    #[serde(default)]
    pub window_reset_at: Option<i64>,
    pub week: f64,
    pub week_resets: String,
    pub week_used: Option<f64>,
    pub calendar: Option<f64>,
    pub pace: String,
    pub back: String,
    pub opens: String,
    pub free: bool,
    pub estimated: bool,
    #[serde(default)]
    pub reserve: Option<Reserve>,
    #[serde(default)]
    pub read_at: String,
    #[serde(default)]
    pub left_a_day: Option<f64>,
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub no_window: bool,
    #[serde(default)]
    pub extra_used: Option<f64>,
    #[serde(default)]
    pub extra_limit: Option<f64>,
}

impl Figures {
    pub fn reset(&self) -> String {
        let mut words = self.week_resets.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some(day), Some(number), Some(time))
                if number.len() <= 2 && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                format!("{day} {time}")
            }
            _ => self.week_resets.clone(),
        }
    }

    pub fn whole(x: f64) -> f64 {
        format!("{x:.0}").parse().unwrap_or(x)
    }

    pub fn shown(kind: &str) -> String {
        let mut chars = kind.chars();
        chars
            .next()
            .map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
    }

    fn window_part(&self) -> String {
        if self.no_window {
            return String::new();
        }
        let resets = &self.window_resets;
        match (self.window, self.estimated) {
            (Some(_), false) if resets == "none open" => {
                "0 % of this 5 h window (none open) · ".into()
            }
            (Some(win), false) => format!("{win:.0} % of this 5 h window (resets {resets}) · "),
            (Some(win), true) => format!("≈ {win:.0} % of this 5 h window (resets {resets}) · "),
            (None, true) if !self.read_at.is_empty() => {
                "the 5 h window of the last reading has ended · ".into()
            }
            (None, true) => "no 5 h window open · ".into(),
            (None, false) => String::new(),
        }
    }

    pub fn second(&self) -> String {
        let plan = if self.plan.is_empty() {
            String::new()
        } else {
            format!("{} · ", self.plan)
        };
        let mut s = format!(
            "  {plan}{}{}{:.0} % of the week (resets {}), ",
            self.window_part(),
            if self.estimated { "≈ " } else { "" },
            self.week,
            self.week_resets
        );
        let _ = write!(
            s,
            "{:.0} % a day left to spend; calendar {:.1} %, {}",
            self.left_a_day.unwrap_or_default(),
            self.calendar.unwrap_or_default(),
            self.pace
        );
        if !self.back.is_empty() {
            let _ = write!(s, ", on pace again about {}", self.back);
        }
        if self.free {
            s += ", no pause now (the week's last 12 h)";
        } else if !self.opens.is_empty() {
            let _ = write!(s, ", no pause from {}", self.opens);
        }
        if let Some(used) = self.week_used {
            let _ = write!(
                s,
                ", {used} % with this Mac's use since it reached {:.0} %",
                self.week
            );
        }
        if !self.estimated {
            s += " (live, from Anthropic)";
        } else if !self.read_at.is_empty() {
            let _ = write!(s, " (from the reading of {} on)", self.read_at);
        }
        s
    }
}
