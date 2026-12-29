use crate::gate::At;
use crate::reader::usage::Usage;
use crate::spend::Lift;
use eframe::egui::{Context, Id};
use jiff::tz::TimeZone;
use serde_json::Value;

pub struct Limits;

impl Limits {
    pub fn ring(room: &Value, start: i64, now_y: f64) -> Option<At> {
        prw_dev_reader::limits::Limits::ring(room, start, now_y)
    }

    pub fn limits(u: &Usage, room: &Value, lift: Option<&Lift>, tz: &TimeZone) -> Value {
        prw_dev_reader::limits::Limits::limits(u, room, lift, tz)
    }

    pub fn top(u: &Usage) -> f64 {
        prw_dev_reader::limits::Limits::top(u)
    }

    pub fn line_of(key: &str) -> Option<&'static str> {
        prw_dev_reader::limits::Limits::line_of(key)
    }

    fn lit_id() -> Id {
        Id::unique("board-window-limit-lit")
    }

    pub fn lit(ctx: &Context) -> Option<String> {
        ctx.data(|d| d.get_temp::<String>(Self::lit_id()))
    }

    pub fn light(ctx: &Context, line: Option<&str>) {
        if Self::lit(ctx).as_deref() == line {
            return;
        }
        ctx.data_mut(|d| match line {
            Some(l) => {
                d.insert_temp(Self::lit_id(), l.to_string());
            }
            None => d.remove::<String>(Self::lit_id()),
        });
        ctx.request_repaint();
    }
}
