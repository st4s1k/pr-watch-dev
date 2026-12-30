use crate::controls::{Controls, Kind};
use crate::reader::settings::{auto_scale_warnings, AutoScaleConfig, Settings};
use crate::reader::sources::Step;
use crate::run::cmd;
use crate::runners::AUTO_SCALE;
use crate::Board;
use eframe::egui::{self, Label, RichText, Ui};
use prw_ui::icons::Icon;
use prw_ui::theme::{self, semibold, Tone, BODY};

const LOAD_UP_OPTIONS: [&str; 11] = [
    "0.5", "1.0", "1.5", "2.0", "2.5", "3.0", "3.5", "4.0", "5.0", "6.0", "8.0",
];
const LOAD_DOWN_OPTIONS: [&str; 13] = [
    "1.0", "1.5", "2.0", "2.5", "3.0", "3.5", "4.0", "5.0", "6.0", "8.0", "10.0", "11.0", "12.0",
];
const DISK_OPTIONS: [&str; 12] = [
    "5", "10", "15", "20", "25", "30", "40", "50", "75", "100", "150", "200",
];

fn lane_title(id: &str) -> &str {
    match id {
        "bugs" => "Bugs",
        "tests" => "Tests",
        "app" => "App",
        "tools" => "Tools",
        "refactor" => "Refactor",
        other => other,
    }
}

fn format_float(v: f64, decimals: usize) -> String {
    if decimals == 0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

fn options_with_current(base: &[&str], shown: &str) -> Vec<String> {
    let mut out: Vec<String> = base.iter().map(|s| (*s).to_string()).collect();
    if !out.iter().any(|s| s == shown) {
        out.push(shown.to_string());
    }
    out
}

pub fn auto_pick_bar(ui: &mut Ui, b: &mut Board, tab: &str, source: Option<Step>, owner: &str) {
    let t = theme::tokens(ui.ctx());
    let entry = b
        .snap
        .auto_pick
        .entry(tab, source.as_ref().map(Step::word))
        .cloned();
    let live_pane = format!("auto-pick-{tab}");
    let running = entry.as_ref().is_some_and(|e| e.running)
        || b.snap.sessions.runner.iter().any(|s| s.lane == live_pane);
    if running {
        ui.add_enabled_ui(false, |ui| {
            Controls::action_button(ui, Icon::Refresh, "Picking…", owner, Kind::Plain)
        });
        ui.spinner();
        return;
    }
    let mut run_args = vec!["auto-pick", tab];
    if let Some(step) = source {
        run_args.push("--source");
        run_args.push(step.word());
    }
    Controls::action(
        ui,
        b,
        Icon::Refresh,
        "Auto-pick",
        owner,
        Kind::Plain,
        cmd(&run_args),
    );
    if let Some(entry) = entry {
        if !entry.summary.is_empty() {
            ui.add(Label::new(RichText::new(&entry.summary).color(t.muted)).wrap());
        }
        if entry.has_undo {
            let mut undo_args = vec!["auto-pick", "undo", tab];
            if let Some(step) = source {
                undo_args.push("--source");
                undo_args.push(step.word());
            }
            Controls::action(
                ui,
                b,
                Icon::CleanUp,
                "Undo",
                owner,
                Kind::Plain,
                cmd(&undo_args),
            );
        }
    }
}

pub fn auto_scale_section(ui: &mut Ui, b: &mut Board, s: &Settings) {
    let t = theme::tokens(ui.ctx());
    let cfg = &s.auto_scale;
    let auto_on = b
        .switches
        .get(AUTO_SCALE)
        .copied()
        .unwrap_or(s.auto_scale_workers);

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(AUTO_SCALE)
                .font(semibold(BODY))
                .color(t.muted),
        );
        Controls::flip(ui, b, AUTO_SCALE, s.auto_scale_workers, |on| {
            cmd(&[
                "set-setting",
                "autoScaleWorkers",
                if on { "true" } else { "false" },
            ])
        });
        auto_pick_bar(ui, b, "autoscale", None, "autoscale");
    });

    ui.add_space(theme::SMALL_GAP);

    let max_workers_opts: Vec<String> = (1..=16).map(|n| n.to_string()).collect();
    let max_per_lane_opts: Vec<String> = (1..=8).map(|n| n.to_string()).collect();
    let up_shown = format_float(cfg.scale_up_load, 1);
    let down_shown = format_float(cfg.scale_down_load, 1);
    let disk_shown = format_float(cfg.min_disk_gb, 0);
    let up_opts = options_with_current(&LOAD_UP_OPTIONS, &up_shown);
    let down_opts = options_with_current(&LOAD_DOWN_OPTIONS, &down_shown);
    let disk_opts = options_with_current(&DISK_OPTIONS, &disk_shown);

    egui::Grid::new("auto scale rules grid")
        .num_columns(4)
        .spacing(egui::vec2(theme::GAP.x, theme::SMALL_GAP))
        .show(ui, |ui| {
            ui.label(RichText::new("Max total workers").color(t.muted));
            Controls::pick(
                ui,
                b,
                "Max total workers",
                &cfg.max_workers.to_string(),
                &max_workers_opts,
                None,
                |v| cmd(&["set-setting", "autoScale", "maxWorkers", v]),
            );
            ui.label(RichText::new("Max per lane").color(t.muted));
            Controls::pick(
                ui,
                b,
                "Max per lane",
                &cfg.max_per_lane.to_string(),
                &max_per_lane_opts,
                None,
                |v| cmd(&["set-setting", "autoScale", "maxPerLane", v]),
            );
            ui.end_row();

            ui.label(RichText::new("Scale up below load (× cores)").color(t.muted));
            Controls::pick(
                ui,
                b,
                "Scale up below load",
                &up_shown,
                &up_opts,
                None,
                |v| cmd(&["set-setting", "autoScale", "scaleUpLoad", v]),
            );
            ui.label(RichText::new("Scale down above load (× cores)").color(t.muted));
            Controls::pick(
                ui,
                b,
                "Scale down above load",
                &down_shown,
                &down_opts,
                None,
                |v| cmd(&["set-setting", "autoScale", "scaleDownLoad", v]),
            );
            ui.end_row();

            ui.label(RichText::new("Min free disk (GB)").color(t.muted));
            Controls::pick(ui, b, "Min free disk", &disk_shown, &disk_opts, None, |v| {
                cmd(&["set-setting", "autoScale", "minDiskGb", v])
            });
            ui.label("");
            ui.label("");
            ui.end_row();
        });

    ui.add_space(theme::SMALL_GAP);
    priority_order_row(ui, b, cfg);

    let cores = std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get);
    let warnings = auto_scale_warnings(cfg, auto_on, cores);
    if !warnings.is_empty() {
        ui.add_space(theme::SMALL_GAP);
        for warning in warnings {
            ui.add(Label::new(RichText::new(warning).color(Tone::Amber.colour(t))).wrap());
        }
    }
}

fn swapped_order(order: &[String], a: usize, b: usize) -> String {
    let mut next = order.to_vec();
    next.swap(a, b);
    next.join(",")
}

fn priority_order_row(ui: &mut Ui, b: &mut Board, cfg: &AutoScaleConfig) {
    let t = theme::tokens(ui.ctx());
    let order = &cfg.priority_order;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Lane priority order").color(t.muted));
        for (i, lane) in order.iter().enumerate() {
            let first = (i == 0).then_some("Already highest priority.");
            let last = (i + 1 == order.len()).then_some("Already lowest priority.");
            ui.label(
                RichText::new(format!("{}. {}", i + 1, lane_title(lane)))
                    .font(semibold(BODY))
                    .color(t.text),
            );
            let up_cmd = if i > 0 {
                let next = swapped_order(order, i - 1, i);
                cmd(&["set-setting", "autoScale", "priorityOrder", &next])
            } else {
                vec![]
            };
            Controls::quiet_why(ui, b, Icon::Up, "Move lane up", lane, first, up_cmd);
            let down_cmd = if i + 1 < order.len() {
                let next = swapped_order(order, i, i + 1);
                cmd(&["set-setting", "autoScale", "priorityOrder", &next])
            } else {
                vec![]
            };
            Controls::quiet_why(ui, b, Icon::Down, "Move lane down", lane, last, down_cmd);
        }
    });
}
