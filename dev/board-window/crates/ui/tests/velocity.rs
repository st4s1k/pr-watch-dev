use crate::common;
use common::{at, card, saved, settle, texts_and_dots};
use eframe::egui::accesskit::Role;
use eframe::egui::{self, vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use prw_dev_ui::cmds::usage::figures::Figures;
use prw_dev_ui::fonts::Fonts;
use prw_dev_ui::lane::Lanes;
use prw_dev_ui::parts;
use prw_dev_ui::reader::gateheld::GatePause;
use prw_dev_ui::reader::lanes::split;
use prw_dev_ui::reader::runner::{Runner, State as RunnerState};
use prw_dev_ui::reader::settings::Settings;
use prw_dev_ui::reader::usage::Usage;
use prw_dev_ui::velocity::{
    LaneVelocity, Velocity, VelocityInputs, VelocityState, VelocityStrip, FOLD,
};
use prw_dev_ui::Board;
use prw_ui::theme::{self, Palette, SPRING_NIGHT};
use prw_ui::themes::SPRING;
use serde_json::json;

fn runner(running: bool) -> Runner {
    Runner {
        running,
        state: if running {
            RunnerState::Building
        } else {
            RunnerState::Off
        },
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: None,
        ship: None,
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    }
}

fn usage_with(week: f64, calendar: Option<f64>, held: bool) -> Usage {
    Usage {
        line: Ok(Figures {
            week,
            calendar,
            ..Figures::default()
        }),
        held: held.then(|| GatePause {
            until: "15:00".into(),
            next_look: String::new(),
        }),
        ..Usage::default()
    }
}

fn sample_velocity(state: VelocityState) -> Velocity {
    match state {
        VelocityState::Loading => Velocity::loading(),
        VelocityState::Error => Velocity {
            state: VelocityState::Error,
            error: Some("state/queue.log is not there".into()),
            ..Velocity::loading()
        },
        VelocityState::Idle => Velocity {
            state: VelocityState::Idle,
            ships_24h: 0,
            burst_1h: 0,
            avg_7d: 0.0,
            peak_24h_7d: 0,
            dial_max: 20,
            cycle_min: None,
            engines_running: 0,
            engines_configured: 6,
            pace_ratio: Some(0.84),
            hourly_24: [0; 24],
            lanes: Velocity::empty_lanes(),
            hail_mary: false,
            error: None,
        },
        VelocityState::GateHeld => Velocity {
            state: VelocityState::GateHeld,
            ships_24h: 14,
            burst_1h: 0,
            avg_7d: 18.4,
            peak_24h_7d: 42,
            dial_max: 60,
            cycle_min: Some(14.2),
            engines_running: 0,
            engines_configured: 6,
            pace_ratio: Some(1.42),
            hourly_24: [
                1, 0, 1, 2, 1, 0, 1, 1, 2, 1, 0, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            lanes: vec![
                LaneVelocity {
                    key: "queue".into(),
                    name: "App features".into(),
                    ships_24h: 6,
                    cycle_min: Some(15.0),
                },
                LaneVelocity {
                    key: "bugs".into(),
                    name: "App bugs".into(),
                    ships_24h: 4,
                    cycle_min: Some(12.0),
                },
                LaneVelocity {
                    key: "testfix".into(),
                    name: "Tests".into(),
                    ships_24h: 2,
                    cycle_min: Some(16.0),
                },
                LaneVelocity {
                    key: "tools".into(),
                    name: "Tools".into(),
                    ships_24h: 1,
                    cycle_min: None,
                },
                LaneVelocity {
                    key: "refactor".into(),
                    name: "Refactor".into(),
                    ships_24h: 1,
                    cycle_min: None,
                },
            ],
            hail_mary: false,
            error: None,
        },
        VelocityState::Cruising => Velocity {
            state: VelocityState::Cruising,
            ships_24h: 28,
            burst_1h: 3,
            avg_7d: 18.4,
            peak_24h_7d: 42,
            dial_max: 60,
            cycle_min: Some(11.5),
            engines_running: 4,
            engines_configured: 6,
            pace_ratio: Some(1.12),
            hourly_24: [
                1, 0, 1, 1, 2, 1, 0, 1, 1, 2, 1, 1, 0, 2, 1, 1, 2, 1, 1, 2, 1, 1, 1, 3,
            ],
            lanes: vec![
                LaneVelocity {
                    key: "queue".into(),
                    name: "App features".into(),
                    ships_24h: 11,
                    cycle_min: Some(12.0),
                },
                LaneVelocity {
                    key: "bugs".into(),
                    name: "App bugs".into(),
                    ships_24h: 8,
                    cycle_min: Some(9.0),
                },
                LaneVelocity {
                    key: "testfix".into(),
                    name: "Tests".into(),
                    ships_24h: 5,
                    cycle_min: Some(14.0),
                },
                LaneVelocity {
                    key: "tools".into(),
                    name: "Tools".into(),
                    ships_24h: 3,
                    cycle_min: Some(8.0),
                },
                LaneVelocity {
                    key: "refactor".into(),
                    name: "Refactor".into(),
                    ships_24h: 1,
                    cycle_min: None,
                },
            ],
            hail_mary: false,
            error: None,
        },
        VelocityState::OverdriveHailMary => Velocity {
            state: VelocityState::OverdriveHailMary,
            ships_24h: 46,
            burst_1h: 6,
            avg_7d: 21.3,
            peak_24h_7d: 42,
            dial_max: 60,
            cycle_min: Some(7.8),
            engines_running: 6,
            engines_configured: 6,
            pace_ratio: Some(1.61),
            hourly_24: [
                1, 1, 1, 2, 2, 1, 2, 1, 2, 2, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 6,
            ],
            lanes: vec![
                LaneVelocity {
                    key: "queue".into(),
                    name: "App features".into(),
                    ships_24h: 19,
                    cycle_min: Some(8.0),
                },
                LaneVelocity {
                    key: "bugs".into(),
                    name: "App bugs".into(),
                    ships_24h: 13,
                    cycle_min: Some(7.0),
                },
                LaneVelocity {
                    key: "testfix".into(),
                    name: "Tests".into(),
                    ships_24h: 7,
                    cycle_min: Some(9.0),
                },
                LaneVelocity {
                    key: "tools".into(),
                    name: "Tools".into(),
                    ships_24h: 5,
                    cycle_min: Some(6.5),
                },
                LaneVelocity {
                    key: "refactor".into(),
                    name: "Refactor".into(),
                    ships_24h: 2,
                    cycle_min: Some(11.0),
                },
            ],
            hail_mary: true,
            error: None,
        },
    }
}

#[test]
fn velocity_compute_empty_idle_and_error() {
    let settings = Settings::default();
    let usage = usage_with(42.0, Some(50.0), false);
    let runners = vec![("queue", Ok(runner(false))), ("bugs", Ok(runner(false)))];
    let now = at("2026-12-28 14:00");

    let empty = Velocity::compute(&VelocityInputs {
        log_exists: true,
        apart: &[],
        runners: &runners,
        settings: &settings,
        usage: &usage,
        now,
    });
    assert_eq!(empty.state, VelocityState::Idle);
    assert_eq!(empty.state.label(), "Idle");
    assert_eq!(empty.ships_24h, 0);
    assert_eq!(empty.burst_1h, 0);
    assert_eq!(empty.dial_max, 20);
    assert_eq!(empty.cycle_min, None);
    assert_eq!(empty.engines_running, 0);
    assert_eq!(empty.engines_configured, 5);
    assert!((empty.pace_ratio.unwrap() - 0.84).abs() < 1e-6);

    let err = Velocity::compute(&VelocityInputs {
        log_exists: false,
        apart: &[],
        runners: &runners,
        settings: &settings,
        usage: &usage,
        now,
    });
    assert_eq!(err.state, VelocityState::Error);
    assert_eq!(err.state.label(), "Log not read");
    assert!(err.error.is_some());
}

#[test]
fn velocity_compute_cruising_metrics_dial_scale_and_per_lane_split() {
    let mut settings = Settings::default();
    settings.lanes.get_mut("").unwrap().workers = 2;
    let usage = usage_with(56.0, Some(50.0), false);
    let runners = vec![
        ("queue", Ok(runner(true))),
        ("queue2", Ok(runner(true))),
        ("bugs", Ok(runner(true))),
        ("testfix", Ok(runner(false))),
        ("tools", Ok(runner(true))),
        ("refactor", Ok(runner(false))),
    ];
    let log: Vec<String> = [
        "2026-12-26 10:00 start: Old feature",
        "2026-12-26 10:15   pushed 1111111 to main",
        "2026-12-26 11:00 start: Old feature 2",
        "2026-12-26 11:25   pushed 1111112 to main",
        "2026-12-28 08:00 start: Feature A",
        "2026-12-28 08:10   build session: READY aaa1111 Feature A",
        "2026-12-28 08:12   pushed aaa1111 to main",
        "2026-12-28 13:10 start: Feature B",
        "2026-12-28 13:20   pushed aaa2222 to main",
        "2026-12-28 13:30 [bugs] start: Bug A",
        "2026-12-28 13:38 [bugs]   pushed bbb1111 to main",
        "2026-12-28 13:40 [bugs] start: Bug B",
        "2026-12-28 13:52 [bugs]   pushed bbb2222 to main",
        "2026-12-28 11:00 [tools] start: Tool A",
        "2026-12-28 11:06 [tools]   pushed ccc1111 to main",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let apart = split(&log);
    let now = at("2026-12-28 14:00");

    let v = Velocity::compute(&VelocityInputs {
        log_exists: true,
        apart: &apart,
        runners: &runners,
        settings: &settings,
        usage: &usage,
        now,
    });
    assert_eq!(v.state, VelocityState::Cruising);
    assert_eq!(v.ships_24h, 5);
    assert_eq!(v.hourly_24.iter().sum::<u32>(), v.ships_24h);
    assert_eq!(v.burst_1h, 3);
    assert_eq!(v.peak_24h_7d, 5);
    assert!((v.avg_7d - 7.0 / 7.0).abs() < 1e-6);
    assert_eq!(v.dial_max, 20);
    assert_eq!(Velocity::dial_max_for(42), 60);
    assert_eq!(Velocity::dial_max_for(17), 30);
    assert_eq!(Velocity::dial_max_for(0), 20);
    assert_eq!(v.engines_running, 4);
    assert_eq!(v.engines_configured, 6);
    assert!((v.pace_ratio.unwrap() - 1.12).abs() < 1e-6);
    assert_eq!(v.cycle_min, Some(12.0));

    let features = v.lanes.iter().find(|l| l.key == "queue").unwrap();
    assert_eq!(features.name, "App features");
    assert_eq!(features.ships_24h, 2);
    assert_eq!(features.cycle_min, Some(13.5));

    let bugs = v.lanes.iter().find(|l| l.key == "bugs").unwrap();
    assert_eq!(bugs.ships_24h, 2);
    assert_eq!(bugs.cycle_min, Some(10.0));

    let tools = v.lanes.iter().find(|l| l.key == "tools").unwrap();
    assert_eq!(tools.ships_24h, 1);
    assert_eq!(tools.cycle_min, None, "under 2 samples yields None");
}

#[test]
fn velocity_compute_overdrive_gate_held_and_pace_edge_cases() {
    let mut settings = Settings::default();
    settings.lanes.get_mut("").unwrap().hail_mary = true;
    let log: Vec<String> = [
        "2026-12-28 13:10   pushed aaa1111 to main",
        "2026-12-28 13:20   pushed aaa2222 to main",
        "2026-12-28 13:30   pushed aaa3333 to main",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let apart = split(&log);
    let runners = vec![("queue", Ok(runner(true)))];
    let now = at("2026-12-28 14:00");

    let overdrive = Velocity::compute(&VelocityInputs {
        log_exists: true,
        apart: &apart,
        runners: &runners,
        settings: &settings,
        usage: &usage_with(80.5, Some(50.0), false),
        now,
    });
    assert_eq!(overdrive.state, VelocityState::OverdriveHailMary);
    assert_eq!(overdrive.state.label(), "Overdrive · Hail Mary");

    let held = Velocity::compute(&VelocityInputs {
        log_exists: true,
        apart: &apart,
        runners: &runners,
        settings: &settings,
        usage: &usage_with(80.5, Some(50.0), true),
        now,
    });
    assert_eq!(held.state, VelocityState::GateHeld);
    assert_eq!(held.state.label(), "Gate held");

    let low_cal = Velocity::compute(&VelocityInputs {
        log_exists: true,
        apart: &apart,
        runners: &runners,
        settings: &settings,
        usage: &usage_with(5.0, Some(0.5), false),
        now,
    });
    assert_eq!(low_cal.pace_ratio, None);

    let no_cal = Velocity::compute(&VelocityInputs {
        log_exists: true,
        apart: &apart,
        runners: &runners,
        settings: &settings,
        usage: &usage_with(5.0, None, false),
        now,
    });
    assert_eq!(no_cal.pace_ratio, None);
}

fn render_strip(
    palette: &'static Palette,
    width: f32,
    velocity: &Velocity,
    stale: bool,
) -> Harness<'static, Board> {
    let mut r = saved();
    if let Some(obj) = r.as_object_mut() {
        obj.remove("pace");
    }
    r["velocity"] = json!(velocity);
    let mut b = Board::new(r);
    b.read_failed = stale;
    let mut h = Harness::builder()
        .with_size(vec2(width, 420.0))
        .with_pixels_per_point(1.0)
        .with_render_cursor(false)
        .build_ui_state(
            move |ui, b: &mut Board| {
                egui_extras::install_image_loaders(ui.ctx());
                Fonts::install(ui.ctx());
                theme::install(ui.ctx(), palette);
                parts::start(ui.ctx());
                egui::Panel::top("strip_wrap")
                    .frame(egui::Frame::new().fill(palette.bg))
                    .show(ui, |ui| {
                        let v = std::sync::Arc::clone(&b.snap);
                        VelocityStrip::show(ui, b, &v.velocity);
                    });
            },
            b,
        );
    settle(&mut h);
    h
}

#[test]
fn velocity_strip_renders_every_state_in_dark_and_light_at_desktop_and_narrow_without_clipping() {
    let cases = [
        (VelocityState::Loading, false, "Reading"),
        (VelocityState::Idle, false, "Idle"),
        (VelocityState::Cruising, false, "Cruising"),
        (VelocityState::GateHeld, false, "Gate held"),
        (VelocityState::OverdriveHailMary, false, "Overdrive"),
        (VelocityState::Error, false, "Log not read"),
        (VelocityState::Cruising, true, "Stale"),
    ];
    for (palette_name, palette) in [("SPRING_NIGHT", &SPRING_NIGHT), ("SPRING_D2", &SPRING)] {
        for width in [760.0_f32, 340.0_f32] {
            for (state, stale, expected_word) in cases {
                let sample = sample_velocity(state);
                let h = render_strip(palette, width, &sample, stale);
                let frame = card(&h, FOLD).frame;
                assert!(
                    frame.right() <= width + 1.0,
                    "{palette_name} w={width} {state:?} overflowed right: {frame:?}"
                );
                assert!(
                    frame.height() >= 24.0,
                    "{palette_name} w={width} {state:?} too short: {frame:?}"
                );
                let (texts, _) = texts_and_dots(&h);
                assert!(
                    texts.iter().any(|t| t.words.contains(expected_word)),
                    "{palette_name} w={width} {state:?} missing {expected_word:?} in {:?}",
                    texts.iter().map(|t| &t.words).collect::<Vec<_>>()
                );
                if state == VelocityState::Error {
                    assert!(
                        !texts.iter().any(|t| t.words == "/24h"),
                        "error state must not show 0 /24h"
                    );
                }
                for t in &texts {
                    assert!(
                        t.rect.right() <= frame.right() + 1.5,
                        "{palette_name} w={width} {state:?} text {:?} clipped right {:?} > {:?}",
                        t.words,
                        t.rect,
                        frame
                    );
                }
            }
        }
    }
}

#[test]
fn clicking_velocity_strip_in_lanes_toggles_per_lane_breakdown_drawer() {
    let mut r = saved();
    if let Some(obj) = r.as_object_mut() {
        obj.remove("pace");
    }
    r["velocity"] = json!(sample_velocity(VelocityState::Cruising));
    let b = Board::new(r);
    assert!(
        b.folded.contains(FOLD),
        "velocity drawer starts collapsed by default"
    );

    let mut h = Harness::builder()
        .with_size(vec2(760.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_render_cursor(false)
        .build_ui_state(
            |ui, b: &mut Board| {
                egui_extras::install_image_loaders(ui.ctx());
                Fonts::install(ui.ctx());
                theme::install(ui.ctx(), &SPRING_NIGHT);
                parts::start(ui.ctx());
                egui::CentralPanel::default().show(ui, |ui| {
                    Lanes::body(ui, b);
                });
            },
            b,
        );
    settle(&mut h);

    let vel_frame = card(&h, FOLD).frame;
    if let Some(nr) = prw_dev_ui::drawn(&h.ctx)
        .into_iter()
        .find(|d| d.key == "NEXT RELEASE")
    {
        assert!(
            vel_frame.bottom() <= nr.frame.top() + 1.0,
            "velocity strip must sit above NextReleaseStrip"
        );
    }

    let button = h.get_by_role_and_label(Role::Button, "Velocity");
    assert!(button.rect().height() >= 24.0);
    button.click();
    settle(&mut h);

    assert!(!h.state().folded.contains(FOLD));
    let open_frame = card(&h, FOLD).frame;
    assert!(open_frame.height() > vel_frame.height());
    let (texts, _) = texts_and_dots(&h);
    let in_drawer: Vec<&str> = texts
        .iter()
        .filter(|t| open_frame.contains(t.rect.center()))
        .map(|t| t.words.as_str())
        .collect();
    for lane_name in ["App features", "App bugs", "Tests", "Tools", "Refactor"] {
        assert!(
            in_drawer.contains(&lane_name),
            "missing {lane_name} in velocity drawer: {in_drawer:?}"
        );
    }
    assert!(in_drawer.contains(&"11/24h"), "{in_drawer:?}");
    assert!(in_drawer.contains(&"12.0m"), "{in_drawer:?}");
    assert!(in_drawer.contains(&"—"), "{in_drawer:?}");

    h.get_by_role_and_label(Role::Button, "Velocity").click();
    settle(&mut h);
    assert!(h.state().folded.contains(FOLD));
}
