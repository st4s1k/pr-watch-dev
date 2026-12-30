use eframe::egui::{vec2, Rect, Shape};
use egui_kittest::Harness;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use jiff::{ToSpan, Zoned};
use prw_dev_ui::chart::Chart;
use prw_dev_ui::cmds::usage::figures::Figures;
use prw_dev_ui::paceview::PaceView;
use prw_dev_ui::reader::gaterule::Gate;
use prw_dev_ui::reader::quota::{Limit, Quota, QuotaReading, Span};
use prw_dev_ui::reader::series::{agy_split, AgySplit, WeekSeries};
use prw_dev_ui::reader::settings::Settings;
use prw_dev_ui::reader::sources::{Pool, Step, Way};
use prw_dev_ui::reader::usage::Usage;
use prw_dev_ui::session::masters::Masters;
use prw_dev_ui::usage::UsageCard;
use prw_dev_ui::weekchart::*;
use prw_dev_ui::Board;
use prw_ui::theme::SPRING_NIGHT;
use serde_json::Value;
use std::collections::BTreeSet;

const DAY: i64 = 24 * 3600;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const SOURCES: [Option<Pool>; 3] = [None, Some(Pool::Gemini), Some(Pool::Claude)];

fn moment(text: &str) -> Zoned {
    let at: jiff::civil::DateTime = text.parse().unwrap();
    at.to_zoned(TimeZone::system()).unwrap()
}

fn gate() -> Gate {
    Gate {
        points: 10.0,
        gap: 5.0,
        resume: true,
        ..Gate::default()
    }
}

fn split() -> AgySplit {
    let path = |y: f64| vec![[0.0, 0.0], [20.0, y / 2.0], [300.0 / 7.0, y]];
    AgySplit {
        points: path(60.0),
        builds: path(20.0),
        prwatch: path(10.0),
        falls: vec![],
    }
}

fn quota(pool: Pool, at: i64, left: f64, refill: &str) -> Quota {
    let family = match pool {
        Pool::Claude => "Claude and GPT models",
        Pool::Gemini => "Gemini Models",
    };
    let limit = |span, refill: &str| Limit {
        family: family.into(),
        span,
        left: Some(left),
        refill: refill.into(),
    };
    Quota {
        at,
        limits: vec![limit(Span::Week, refill), limit(Span::FiveHours, "")],
        error: None,
    }
}

fn charted(mut u: Usage) -> Usage {
    u.chart = Chart::of(&serde_json::json!({}), &u, &TimeZone::system());
    u
}

fn claude(from: &Zoned, series: Result<Option<WeekSeries>, String>) -> Usage {
    let start = from.timestamp().as_second();
    let read = series.as_ref().is_ok_and(Option::is_some);
    charted(
        Usage {
            line: if read {
                Ok(Figures {
                    week: 60.0,
                    week_used: Some(60.0),
                    calendar: Some(300.0 / 7.0),
                    no_window: true,
                    ..Figures::default()
                })
            } else {
                Err("not read yet".into())
            },
            gate: gate(),
            series,
            ..Usage::default()
        }
        .paced(Some((start, start + 7 * DAY)), &(from + 72.hours())),
    )
}

fn pool(pool: Pool, from: &Zoned, split: Option<AgySplit>) -> Usage {
    let start = from.timestamp().as_second();
    let now = from + 72.hours();
    let refill = Timestamp::from_second(start + 7 * DAY).unwrap().to_string();
    let mut q = quota(pool, now.timestamp().as_second(), 40.0, &refill);
    if split.is_none() {
        q.limits[0].left = None;
    }
    let owner = Usage {
        gate: gate(),
        ..Usage::default()
    };
    charted(PaceView::pool_with_split(
        &owner,
        pool,
        Some(&q),
        &[],
        split,
        &now,
    ))
}

fn full(source: Option<Pool>, from: &Zoned) -> Usage {
    let s = split();
    if let Some(p) = source {
        return pool(p, from, Some(s));
    }
    let series = WeekSeries {
        points: s.points,
        builds: s.builds,
        prwatch: s.prwatch,
        opens: 100.0 - 100.0 / 14.0,
        start: from.timestamp().to_string(),
        ..WeekSeries::default()
    };
    claude(from, Ok(Some(series)))
}

fn empty(source: Option<Pool>, from: &Zoned) -> Usage {
    source.map_or_else(|| claude(from, Ok(None)), |p| pool(p, from, None))
}

fn board(u: &Usage, view: &str) -> Board {
    let step = u
        .pool
        .map_or(Step::Subscription, |p| Step::Agy(p, Way::Subscription));
    let mut s = Settings {
        on: Masters::two(u.pool.is_none(), u.pool.is_some()),
        ..Settings::default()
    };
    s.orders.build = vec![step];
    s.orders.plan = vec![step];
    let mut b = Board::new(serde_json::json!({
        "settings": s,
        "usage": if u.pool.is_none() { u.clone() } else { Usage::default() },
        "pace": u.pool.map(|_| u),
    }));
    b.picks.insert("chart".into(), view.into());
    b
}

fn card(u: &Usage, view: &str, width: f32) -> Harness<'static> {
    let mut b = board(u, view);
    let mut h = prw_ui::kit_harness::builder(&SPRING_NIGHT, prw_dev_ui::fonts::Fonts::install)
        .with_size(vec2(width, 1200.0))
        .build_ui(move |ui| UsageCard::body(ui, &mut b));
    h.run_steps(3);
    h
}

fn words(h: &Harness<'_>) -> Vec<(String, Rect)> {
    h.output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) => {
                Some((text.galley.text().to_string(), text.visual_bounding_rect()))
            }
            _ => None,
        })
        .collect()
}

fn says(h: &Harness<'_>, wanted: &str) -> bool {
    words(h).iter().any(|(text, _)| text == wanted)
}

fn plain(text: &str) -> String {
    let text = DAYS
        .iter()
        .fold(text.to_string(), |all, day| all.replace(day, "Day"));
    let text = [
        "Antigravity Claude",
        "Antigravity Gemini",
        "Claude subscription",
    ]
    .iter()
    .fold(text, |all, name| all.replace(name, "Source"));
    let mut out = String::new();
    for c in text.chars() {
        let c = if c.is_ascii_digit() { '#' } else { c };
        if !(c == '#' && out.ends_with('#')) {
            out.push(c);
        }
    }
    out
}

fn pieces(h: &Harness<'_>) -> BTreeSet<String> {
    let all = words(h);
    let top = all
        .iter()
        .find(|(text, _)| text == "Week used")
        .map_or(f32::INFINITY, |(_, rect)| rect.top());
    let foot = all
        .iter()
        .filter(|(text, _)| DAYS.contains(&text.as_str()))
        .map(|(_, rect)| rect.bottom())
        .fold(0.0, f32::max);
    all.iter()
        .filter(|(_, rect)| rect.top() >= top - 1.0 && rect.bottom() <= foot + 1.0)
        .map(|(text, _)| plain(text))
        .collect()
}

#[test]
fn every_source_draws_the_same_pieces_on_its_own_week() {
    let starts = ["2026-12-21T07:00", "2026-12-20T00:06", "2026-12-21T13:05"];
    let captions = [
        "Claude subscription · Mon 21 Dec 07:00 to Mon 28 Dec 07:00",
        "Antigravity Gemini · Sun 20 Dec 00:06 to Sun 27 Dec 00:06",
        "Antigravity Claude · Mon 21 Dec 13:05 to Mon 28 Dec 13:05",
    ];
    for make in [full, empty] {
        let drawn: Vec<_> = SOURCES
            .iter()
            .zip(starts)
            .zip(captions)
            .map(|((source, start), caption)| {
                let h = card(&make(*source, &moment(start)), "Week", 660.0);
                assert!(says(&h, caption), "no {caption:?} in {:?}", words(&h));
                pieces(&h)
            })
            .collect();
        for piece in [
            "Week used",
            "Calendar",
            "Daily budget",
            "Builds stop",
            "Pause",
            "Go on",
            "Source · Day # Dec #:# to Day # Dec #:#",
            "# %",
            "Day",
        ] {
            assert!(drawn[0].contains(piece), "no {piece:?} in {:?}", drawn[0]);
        }
        assert_eq!(drawn[0], drawn[1], "Claude and Antigravity Gemini");
        assert_eq!(drawn[0], drawn[2], "Claude and Antigravity Claude");
    }
}

#[test]
fn a_full_week_names_every_line_for_every_source() {
    let from = moment("2026-12-20T00:06");
    for source in SOURCES {
        let names: Vec<_> = WeekChart::legend(&full(source, &from), &SPRING_NIGHT)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(
            names,
            [
                "Week used",
                "Builds",
                "PR Watch",
                "Calendar",
                "Daily budget",
                "Pace to reset",
                "Builds stop",
                "Estimated usage",
                "Pause",
                "Go on"
            ],
            "{source:?}"
        );
    }
}

#[test]
fn the_axis_starts_when_the_sources_week_starts() {
    let from = moment("2026-12-17T10:00");
    for source in SOURCES {
        for u in [full(source, &from), empty(source, &from)] {
            assert_eq!(WeekChart::when(&u, 0.0), "Thu 10:00", "{source:?}");
            assert_eq!(WeekChart::when(&u, 50.0), "Sun 22:00", "{source:?}");
            let marks = WeekChart::marks(&u);
            let names: Vec<_> = marks.iter().map(|m| m.1).collect();
            assert_eq!(
                names,
                ["Fri", "Sat", "Sun", "Mon", "Tue", "Wed", "Thu"],
                "{source:?}"
            );
            assert!((marks[0].0 - 14.0 / 168.0 * 100.0).abs() < 1e-9);
        }
    }
}

#[test]
fn no_day_name_is_cut_at_an_edge_whenever_the_week_starts() {
    for width in [420.0, 660.0] {
        for minutes in [0_i64, 1, 6, 60, 180, 240, 300, 420, 720, 785, 1380, 1435] {
            let from = moment("2026-12-20T00:00") + minutes.minutes();
            for source in [None, Some(Pool::Gemini)] {
                let h = card(&full(source, &from), "Week", width);
                let names: Vec<_> = words(&h)
                    .into_iter()
                    .filter(|(text, _)| DAYS.contains(&text.as_str()))
                    .collect();
                assert!(names.len() >= 6, "{minutes}: {names:?}");
                for (name, rect) in &names {
                    assert!(
                        rect.left() >= 0.0 && rect.right() <= width,
                        "{source:?} from minute {minutes}: {name} at {rect:?} of {width}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_source_not_read_still_has_its_chart() {
    let now = moment("2026-12-22T12:00");
    let at = now.timestamp().as_second();
    let ended = Timestamp::from_second(at - 4 * DAY).unwrap().to_string();
    let old = QuotaReading {
        at: at - 5 * DAY,
        limits: quota(Pool::Claude, at, 0.0, &ended).limits,
    };
    let owner = Usage::default();
    let fresh = quota(Pool::Claude, at, 100.0, "");
    let of = |q: Option<&Quota>, history: &[QuotaReading]| {
        charted(PaceView::pool(&owner, Pool::Claude, q, history, &now))
    };
    let unread = Usage {
        series: Err("the week is not read".into()),
        ..Usage::default()
    };
    for (u, caption) in [
        (of(None, &[]), "Antigravity Claude · no week yet"),
        (of(Some(&fresh), &[old]), "Antigravity Claude · no week yet"),
        (
            charted(Usage::default()),
            "Claude subscription · no week yet",
        ),
        (charted(unread), "Claude subscription · no week yet"),
    ] {
        let h = card(&u, "Week", 660.0);
        for wanted in [caption, "Calendar", "Daily budget", "Builds stop", "100 %"] {
            assert!(says(&h, wanted), "no {wanted:?} in {:?}", words(&h));
        }
        let names = words(&h);
        let days = names.iter().filter(|w| DAYS.contains(&w.0.as_str()));
        assert!(days.count() >= 6, "{names:?}");
        let day = card(&u, "Day", 660.0);
        assert!(
            says(&day, "Week") && says(&day, "The day's hours are not read yet."),
            "no way back to the week: {:?}",
            words(&day)
        );
    }
}

#[test]
fn the_foot_of_the_card_says_the_same_for_every_source() {
    let from = moment("2026-12-21T07:00");
    for source in SOURCES {
        let h = card(&full(source, &from), "Week", 900.0);
        for wanted in [
            "Your sessions 30\u{a0}%, PR Watch 10\u{a0}%: the gate never stops these.",
            "Paces every weekly subscription source.",
        ] {
            assert!(says(&h, wanted), "{source:?}: no {wanted:?}");
        }
    }
}

#[test]
fn a_reset_with_no_time_is_never_said() {
    let from = moment("2026-12-21T13:05");
    let mut agy = full(Some(Pool::Claude), &from);
    assert!(says(&card(&agy, "Week", 660.0), "No window runs"));
    if let Ok(line) = &mut agy.line {
        line.week_resets = String::new();
    }
    agy.chart["out"] = Value::Null;
    for u in [agy, full(None, &from)] {
        let h = card(&u, "Week", 660.0);
        assert!(says(&h, "No week runs"), "{:?}", words(&h));
        for (text, _) in words(&h) {
            assert!(
                !["Resets", "Not before", "was not before"].contains(&text.trim()),
                "{text:?} has no time"
            );
        }
    }
}

#[test]
fn logs_that_were_read_and_hold_no_reply_split_as_nothing_used_by_builds() {
    let split = agy_split(&[(100, 0.0), (4000, 12.0)], &[], 0, 7 * DAY).expect("a split");
    assert!(split
        .points
        .last()
        .is_some_and(|p| (p[1] - 12.0).abs() < 1e-9));
    for path in [&split.builds, &split.prwatch] {
        assert!(
            !path.is_empty() && path.iter().all(|p| p[1].abs() < 1e-9),
            "{path:?}"
        );
    }
}

#[test]
fn a_narrow_caption_stays_on_one_line() {
    let h = card(&full(None, &moment("2026-12-21T07:00")), "Week", 300.0);
    let caption = words(&h)
        .into_iter()
        .find(|(text, _)| text.starts_with("Claude subscription · Mon"))
        .expect("a caption");
    assert!(
        caption.1.right() <= 300.0 && caption.1.height() < 20.0,
        "{caption:?}"
    );
}

#[test]
fn antigravity_mid_week_refill_shows_post_refill_used_and_day_reset_total() {
    use prw_dev_ui::reader::series::{AgyRow, Caller};
    let from = moment("2026-12-20T00:00");
    let start = from.timestamp().as_second();
    let end = start + 7 * DAY;
    let day = start + 3 * DAY;
    let now = Timestamp::from_second(day + 4 * 3600)
        .unwrap()
        .to_zoned(TimeZone::system());
    let raw = vec![
        (day + 1800, 67.0),
        (day + 2 * 3600, 0.0),
        (day + 4 * 3600, 5.3),
    ];
    let rows = vec![
        AgyRow {
            at: day + 900,
            units: 100.0,
            pool: Pool::Gemini,
            caller: Caller::Builds,
        },
        AgyRow {
            at: day + 3 * 3600,
            units: 100.0,
            pool: Pool::Gemini,
            caller: Caller::Builds,
        },
    ];
    let sp = agy_split(&raw, &rows, start, end).unwrap();
    let refill = Timestamp::from_second(end).unwrap().to_string();
    let q = quota(Pool::Gemini, now.timestamp().as_second(), 94.7, &refill);
    let owner = Usage {
        gate: gate(),
        ..Usage::default()
    };
    let u = charted(PaceView::pool_with_split(
        &owner,
        Pool::Gemini,
        Some(&q),
        &[],
        Some(sp),
        &now,
    ));
    assert_eq!(u.series().unwrap().falls.len(), 1);
    let h = card(&u, "Week", 660.0);
    assert!(
        words(&h).iter().any(|(text, _)| text.contains("5.3")),
        "This week must show post-refill 5.3%: {:?}",
        words(&h)
    );
    let day_h = card(&u, "Day", 660.0);
    assert!(
        words(&day_h).iter().any(|(text, _)| text.contains("67")),
        "Day view must show mid-week reset total: {:?}",
        words(&day_h)
    );
}

#[test]
fn antigravity_pool_week_chart_hover_and_footer_show_builds_split() {
    use prw_dev_ui::reader::series::{read_agy_rows, AgyWindow};
    use prw_dev_ui::reader::Kept;
    use std::time::{Duration, SystemTime};

    let tz = TimeZone::UTC;
    let now_ts = Timestamp::now().as_second();
    let end = now_ts + 3 * DAY;
    let start = end - 7 * DAY;
    let t_build = now_ts - 3600;
    let t_user = now_ts - 1800;
    let t_prw = now_ts - 900;
    let built_at =
        SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(t_build + 900).unwrap());

    for (pool, step_word, model_source, model_reply) in [
        (
            Pool::Claude,
            "antigravity-claude-subscription",
            "claude-opus-5-5",
            "Claude Opus 5.5",
        ),
        (
            Pool::Gemini,
            "antigravity-gemini-subscription",
            "gemini-4-neon",
            "Gemini 4 Neon",
        ),
    ] {
        let dir = std::env::temp_dir().join(format!(
            "prw-weekchart-agy-{:?}-{}-{}",
            pool,
            std::process::id(),
            Timestamp::now().as_nanosecond()
        ));
        let tools = dir.join("tools");
        let dev_home = prw_dev_ui::cmds::devhome::DevHome::of(&tools);
        let sessions_dir = dev_home.join("sessions");
        let brain = dir.join("brain");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        std::fs::create_dir_all(&brain).unwrap();

        let stamp = Timestamp::from_second(t_build)
            .unwrap()
            .to_zoned(tz.clone())
            .strftime("%Y%m%d-%H%M%S")
            .to_string();
        let base = format!("{stamp}-build.txt");
        let source_path = sessions_dir.join(format!("{base}.source"));
        std::fs::write(
            &source_path,
            serde_json::json!({
                "source": "antigravity",
                "step": step_word,
                "model": model_source,
                "effort": "high"
            })
            .to_string(),
        )
        .unwrap();
        let tokens_path = sessions_dir.join(format!("{base}.tokens"));
        std::fs::write(&tokens_path, "600000\n").unwrap();
        for path in [&source_path, &tokens_path] {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(built_at)
                .unwrap();
        }

        let db_path = dir.join("missing.db");
        let log_dir = brain.join("sid-user").join(".system_generated/logs");
        std::fs::create_dir_all(&log_dir).unwrap();
        let ts = Timestamp::from_second(t_user).unwrap().to_string();
        let line = serde_json::json!({
            "step_index": 1,
            "created_at": ts,
            "type": "PLANNER_RESPONSE",
            "model": model_reply,
            "input_tokens": 300_000_u64,
            "output_tokens": 0,
            "content": "ok"
        });
        std::fs::write(log_dir.join("transcript_full.jsonl"), format!("{line}\n")).unwrap();

        let mut kept = Kept::default();
        let mut rows = read_agy_rows(
            &mut kept,
            &tools,
            &brain,
            &db_path,
            AgyWindow { pool, start, end },
            &tz,
        );
        rows.push(prw_dev_ui::reader::series::AgyRow {
            at: t_prw,
            units: 100_000.0,
            pool,
            caller: prw_dev_ui::reader::series::Caller::PrWatch,
        });
        let sp = agy_split(&[(now_ts, 80.0)], &rows, start, end).expect("agy split");
        let last_x = sp.points.last().unwrap()[0];
        let refill = Timestamp::from_second(end).unwrap().to_string();
        let q = quota(pool, now_ts, 20.0, &refill);
        let now_z = Timestamp::from_second(now_ts).unwrap().to_zoned(tz.clone());
        let u = charted(PaceView::pool_with_split(
            &Usage {
                gate: gate(),
                ..Usage::default()
            },
            pool,
            Some(&q),
            &[],
            Some(sp),
            &now_z,
        ));
        assert_eq!(
            UsageCard::who_line(&u).as_deref(),
            Some("Your sessions 24\u{a0}%, PR Watch 8\u{a0}%: the gate never stops these."),
            "{pool:?}"
        );

        let u_hover = u.clone();
        let mut h = prw_ui::kit_harness::builder(&SPRING_NIGHT, prw_dev_ui::fonts::Fonts::install)
            .with_size(vec2(360.0, 260.0))
            .build_ui(move |ui| WeekChart::hover(ui, &u_hover, last_x, None));
        h.run_steps(2);
        let shown: Vec<String> = words(&h).into_iter().map(|(w, _)| w).collect();
        for expected in [
            "Week used",
            "80.0 %",
            "Builds",
            "48.0 %",
            "Your sessions",
            "24.0 %",
            "PR Watch",
            "8.0 %",
        ] {
            assert!(
                shown.iter().any(|w| w == expected),
                "{pool:?}: missing {expected:?} in {shown:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn antigravity_pool_without_runner_builds_shows_zero_builds_on_hover_and_footer() {
    let tz = TimeZone::system();
    let now_ts = Timestamp::now().as_second();
    let end = now_ts + 3 * DAY;
    let start = end - 7 * DAY;

    for pool in [Pool::Claude, Pool::Gemini] {
        let sp = agy_split(&[(now_ts, 35.0)], &[], start, end).expect("agy split");
        let last_x = sp.points.last().unwrap()[0];
        let refill = Timestamp::from_second(end).unwrap().to_string();
        let q = quota(pool, now_ts, 65.0, &refill);
        let now_z = Timestamp::from_second(now_ts).unwrap().to_zoned(tz.clone());
        let u = charted(PaceView::pool_with_split(
            &Usage {
                gate: gate(),
                ..Usage::default()
            },
            pool,
            Some(&q),
            &[],
            Some(sp),
            &now_z,
        ));
        assert_eq!(
            UsageCard::who_line(&u).as_deref(),
            Some("Your sessions 35\u{a0}%, PR Watch 0\u{a0}%: the gate never stops these."),
            "{pool:?}"
        );

        let u_hover = u.clone();
        let mut h = prw_ui::kit_harness::builder(&SPRING_NIGHT, prw_dev_ui::fonts::Fonts::install)
            .with_size(vec2(360.0, 260.0))
            .build_ui(move |ui| WeekChart::hover(ui, &u_hover, last_x, None));
        h.run_steps(2);
        let shown: Vec<String> = words(&h).into_iter().map(|(w, _)| w).collect();
        for expected in ["Week used", "35.0 %", "Builds", "0.0 %", "Your sessions"] {
            assert!(
                shown.iter().any(|w| w == expected),
                "{pool:?}: missing {expected:?} in {shown:?}"
            );
        }
    }
}
