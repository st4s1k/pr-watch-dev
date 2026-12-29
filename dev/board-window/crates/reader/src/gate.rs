use crate::clock::Clock;
use crate::cmds::usage::chatroom::ChatRoom;
use crate::cmds::usage::lines::Line;
use crate::curve::{line_y, pause_cal, shape_in, Shape, WEEK_MS};
use crate::pause::PauseLine;
use crate::reader::gaterule::Mode;
use crate::reader::usage::Usage;
use crate::spend::Lift;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use num_traits::ToPrimitive;

pub const FREE_MS: f64 = 12.0 * 3600.0 * 1000.0;
pub type At = [f64; 2];

pub fn keep_line(u: &Usage) -> Option<f64> {
    Some(100.0 - u.keep?)
}

pub struct Pace {
    pub from: i64,
    pub to: i64,
    pub now: i64,
}

pub fn pace_ms(u: &Usage, tz: &TimeZone) -> Option<Pace> {
    let line = u.pace_line.as_ref()?;
    let (from, to, now) = (
        Clock::iso(&line.from, tz)?,
        Clock::iso(&line.to, tz)?,
        Clock::iso(&line.now, tz)?,
    );
    (to > from).then_some(Pace { from, to, now })
}

impl Pace {
    pub fn x(&self, ms: f64) -> f64 {
        (ms - (self.to.to_f64().unwrap_or_default() - WEEK_MS)) / WEEK_MS * 100.0
    }
}

pub fn used_of(u: &Usage) -> Option<f64> {
    u.used()
}

fn week_room_of(u: &Usage, tz: &TimeZone) -> Option<(Pace, Line, i64, f64)> {
    let pace = pace_ms(u, tz)?;
    let (line, until, room) = ChatRoom::room(used_of(u)?, pace.now, pace.to, tz);
    Some((pace, line, until, room))
}

pub fn week_line_path(u: &Usage, tz: &TimeZone) -> Option<Vec<At>> {
    let (pace, l, until, _) = week_room_of(u, tz)?;
    let end = l.end?;
    [l.at0, until, end]
        .iter()
        .map(|at| Some([pace.x(at.to_f64()?), l.at(*at)]))
        .collect()
}

pub fn builds_paused_at_now(u: &Usage, lift: Option<&Lift>, tz: &TimeZone) -> bool {
    let Some(used) = used_of(u) else {
        return false;
    };
    match u.gate.mode {
        Mode::Whole => false,
        Mode::Workdays => keep_line(u).is_some_and(|flat| used >= flat),
        Mode::Calendar => {
            let Some(pace) = pace_ms(u, tz) else {
                return false;
            };
            let (Some(now_f), Some(to_f)) = (pace.now.to_f64(), pace.to.to_f64()) else {
                return false;
            };
            if now_f >= to_f - FREE_MS {
                return false;
            }
            let now_x = pace.x(now_f);
            let drop = if u.held.is_some() {
                PauseLine::gap_of(u)
            } else {
                0.0
            };
            let threshold = if u.gate.follow_line {
                u.follow
                    .filter(|[x0, _]| now_x >= *x0)
                    .map(|anchor| (line_y(anchor, now_x) - drop).max(0.0))
            } else if points_of(u) > 0.0 {
                let base = shape_in(u);
                let sh = Shape {
                    points: u.gate.points + lift.map_or(0.0, |l| l.at(now_x)),
                    follow: None,
                    ..base
                };
                Some(pause_cal(&sh, now_x, drop))
            } else {
                None
            };
            threshold.is_some_and(|limit| used >= limit)
        }
    }
}

pub fn week_room(u: &Usage, tz: &TimeZone) -> Option<(f64, String)> {
    week_room_with(u, None, tz)
}

pub fn week_room_with(u: &Usage, lift: Option<&Lift>, tz: &TimeZone) -> Option<(f64, String)> {
    if builds_paused_at_now(u, lift, tz) {
        return None;
    }
    let (_, l, until, room) = week_room_of(u, tz)?;
    let at = Timestamp::from_millisecond(until)
        .ok()?
        .to_zoned(tz.clone());
    Some((
        l.at(until),
        format!("{room:.1} % until {}", at.strftime("%H:%M")),
    ))
}

pub fn now_ms(u: &Usage, tz: &TimeZone) -> i64 {
    pace_ms(u, tz).map_or_else(|| Timestamp::now().as_millisecond(), |p| p.now)
}

pub fn points_of(u: &Usage) -> f64 {
    crate::spend::effective_points(&u.gate, now_ms(u, &TimeZone::system()))
}

pub fn resume_on(u: &Usage) -> bool {
    u.gate.resume
}

pub fn resume_of(u: &Usage) -> f64 {
    if !resume_on(u) {
        return points_of(u);
    }
    (points_of(u) - u.gate.gap.max(0.0)).max(0.0)
}

pub fn calendar_of(u: &Usage, tz: &TimeZone) -> Option<f64> {
    match pace_ms(u, tz) {
        Some(l) => Some((l.now - l.from).to_f64()? / (l.to - l.from).to_f64()? * 100.0),
        None => u.line()?.calendar,
    }
}

pub fn tenth(n: f64) -> String {
    let n = (n * 10.0).round() / 10.0;
    if n.fract() == 0.0 {
        format!("{}", crate::whole::Whole::of(n))
    } else {
        format!("{n:.1}")
    }
}
