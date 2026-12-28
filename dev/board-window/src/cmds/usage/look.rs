use super::logs::Row;
use super::pause::Pause;
use super::week::WeekAt;
use super::World;
use crate::reader::gaterule::{Gate, Mode};

pub use prw_dev_reader::cmds::usage::look::Pace;

fn fields(g: &Gate, at: WeekAt, (points, drop): (f64, f64), follow: Option<[f64; 2]>) -> Pace {
    let used = at.used;
    let gt = Pause::of(g, at, points, drop, 0.0, follow);
    Pace {
        calendar: Pace::r1(gt.calendar),
        words: Pace::side(used, gt.calendar),
        back: gt.back,
        opens: Some(gt.opens),
        free: gt.free,
    }
}

pub fn look(w: &World, g: &Gate, rows: &[Row], used: f64, week_reset: i64, now: i64) -> Pace {
    let at = WeekAt {
        used,
        reset: week_reset,
        now,
    };
    match g.mode {
        Mode::Calendar => {
            let effective = crate::spend::effective_points(g, now);
            let walk = Pause::walk(w, rows, used, week_reset, now);
            let (p, drop) = Pause::watch(w, g, &walk, week_reset, effective);
            let follow = Pause::anchor(w, g, &walk, week_reset, now);
            fields(g, at, (p, drop), follow)
        }
        Mode::Whole | Mode::Workdays => fields(&Gate::default(), at, (0.0, 0.0), None),
    }
}
