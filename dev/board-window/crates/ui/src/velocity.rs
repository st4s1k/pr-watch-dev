pub use crate::reader::velocity::{
    LaneVelocity, Velocity, VelocityInputs, VelocityState, VELOCITY_LANES,
};

use crate::parts::{self, cut, pill};
use crate::Board;
use eframe::egui::{
    accesskit::Role, collapsing_header::CollapsingState, pos2, vec2, Align, Align2, Color32,
    CornerRadius, Frame, Id, Label, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui,
    UiBuilder, WidgetInfo,
};
use num_traits::ToPrimitive;
use prw_ui::icons::Icon;
use prw_ui::theme::{
    self, regular, semibold, Palette, Tone, BADGE_TEXT, BODY, CAPTION, CARD_PAD_Y, PAGE_TITLE, ROW,
    ROW_GAP, SMALL_GAP, SMALL_MARGIN, TIGHT_GAP,
};
use std::f32::consts::{FRAC_PI_2, PI};

pub const FOLD: &str = "VELOCITY";

const STRIP_H: f32 = 68.0;
const DIAL_W: f32 = 78.0;
const DIAL_RADIUS: f32 = 27.0;
const DIAL_STROKE: f32 = 4.5;
const DIAL_START_DEG: f32 = 160.0;
const DIAL_SWEEP_DEG: f32 = 220.0;
const DIAL_SEGMENTS: usize = 36;
const WIDE_MIN: f32 = 490.0;
const SPARK_W_WIDE: f32 = 168.0;
const SPARK_W_MID: f32 = 136.0;
const SPARK_BAR_H: f32 = 24.0;
const SPARK_LABEL_H: f32 = 12.0;
const CHEVRON_SIZE: f32 = 12.0;
const PIVOT: f32 = 0.5;
const DOT_RADIUS: f32 = 3.5;
const BAR_H: f32 = 4.0;
const DRAWER_STAT_W: f32 = 104.0;
const DRAWER_NAME_W: f32 = 96.0;

pub struct VelocityStrip;

impl VelocityStrip {
    pub fn show(ui: &mut Ui, b: &mut Board, v: &Velocity) {
        let t = theme::tokens(ui.ctx());
        let open = !b.folded.contains(FOLD);
        let state_id = Id::unique(("fold", FOLD));
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), state_id, open);
        state.set_open(open);
        let openness = state.openness(ui.ctx());
        state.store(ui.ctx());
        let stale = b.read_failed;

        let frame = Frame::new()
            .fill(t.panel)
            .stroke(Stroke::new(1.0, t.hair))
            .corner_radius(theme::corner())
            .inner_margin(Margin::symmetric(CARD_PAD_Y, SMALL_MARGIN));
        let drawn = frame.show(ui, |ui| {
            let avail = ui.available_width().max(120.0);
            ui.set_min_width(avail);
            let top_left = ui.cursor().min;
            if avail >= WIDE_MIN {
                Self::wide_header(ui, v, stale, openness, avail, t);
            } else {
                Self::narrow_header(ui, v, stale, openness, avail, t);
            }
            let bottom = ui.cursor().min.y.max(top_left.y + ROW);
            let hit_rect = Rect::from_min_max(top_left, pos2(top_left.x + avail, bottom));
            let row = ui.interact(hit_rect, Id::unique(("header", FOLD)), Sense::click());
            row.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Velocity"));
            if row.clicked() {
                b.fold(FOLD);
            }
            if open {
                Self::drawer(ui, v, stale, t);
            }
        });
        let rect = drawn.response.rect;
        parts::record(ui, FOLD, rect, rect);
    }

    fn state_tone(state: VelocityState) -> Tone {
        match state {
            VelocityState::Loading | VelocityState::Idle => Tone::Muted,
            VelocityState::GateHeld => Tone::Amber,
            VelocityState::Cruising => Tone::Green,
            VelocityState::OverdriveHailMary => Tone::Violet,
            VelocityState::Error => Tone::Red,
        }
    }

    fn state_mark(state: VelocityState, t: &Palette) -> Color32 {
        match state {
            VelocityState::Loading | VelocityState::Idle => t.dim,
            VelocityState::GateHeld => t.amber_mark,
            VelocityState::Cruising => t.green_mark,
            VelocityState::OverdriveHailMary => t.violet_mark,
            VelocityState::Error => t.red_mark,
        }
    }

    fn format_cycle(cycle: Option<f64>) -> String {
        match cycle {
            Some(m) => format!("{m:.1}m"),
            None => "—".to_string(),
        }
    }

    fn format_pace(pace: Option<f64>) -> String {
        match pace {
            Some(p) => format!("{p:.2}x"),
            None => "—".to_string(),
        }
    }

    fn wide_header(ui: &mut Ui, v: &Velocity, stale: bool, openness: f32, avail: f32, t: &Palette) {
        let spark_w = if avail >= 580.0 {
            SPARK_W_WIDE
        } else {
            SPARK_W_MID
        };
        let center_w = (avail - DIAL_W - spark_w - SMALL_GAP * 2.0).max(120.0);
        let (rect, _) = ui.allocate_exact_size(vec2(avail, STRIP_H), Sense::hover());

        let dial_rect = Rect::from_min_size(rect.min, vec2(DIAL_W, STRIP_H));
        Self::paint_dial(ui, dial_rect, v, t);

        let center_rect = Rect::from_min_size(
            pos2(dial_rect.right() + SMALL_GAP, rect.min.y),
            vec2(center_w, STRIP_H),
        );
        Self::paint_metrics(ui, center_rect, v, t);

        let right_rect = Rect::from_min_size(
            pos2(center_rect.right() + SMALL_GAP, rect.min.y),
            vec2(spark_w, STRIP_H),
        );
        Self::paint_right_zone(ui, right_rect, v, stale, openness, t);
    }

    fn narrow_header(
        ui: &mut Ui,
        v: &Velocity,
        stale: bool,
        openness: f32,
        avail: f32,
        t: &Palette,
    ) {
        let (top_rect, _) = ui.allocate_exact_size(vec2(avail, STRIP_H), Sense::hover());
        let dial_rect = Rect::from_min_size(top_rect.min, vec2(DIAL_W, STRIP_H));
        Self::paint_dial(ui, dial_rect, v, t);

        let right_w = (avail - DIAL_W - SMALL_GAP).max(80.0);
        let right_rect = Rect::from_min_size(
            pos2(dial_rect.right() + SMALL_GAP, top_rect.min.y),
            vec2(right_w, STRIP_H),
        );
        Self::paint_right_zone(ui, right_rect, v, stale, openness, t);

        ui.add_space(ROW_GAP);
        let metrics_h = if avail < 320.0 { ROW * 3.0 } else { ROW * 2.0 };
        let (metrics_rect, _) = ui.allocate_exact_size(vec2(avail, metrics_h), Sense::hover());
        Self::paint_metrics(ui, metrics_rect, v, t);
    }

    fn paint_dial(ui: &Ui, rect: Rect, v: &Velocity, t: &Palette) {
        let painter = ui.painter();
        let center = pos2(rect.center().x, rect.top() + DIAL_RADIUS + 7.0);
        let r = DIAL_RADIUS;
        let track_pts = Self::arc_points(center, r, 0.0, 1.0);
        painter.add(eframe::egui::Shape::line(
            track_pts,
            Stroke::new(DIAL_STROKE, t.hair),
        ));

        let dial_max = v.dial_max.max(20);
        let frac = if matches!(v.state, VelocityState::Loading | VelocityState::Error) {
            0.0
        } else {
            (v.ships_24h.to_f32().unwrap_or(0.0) / dial_max.to_f32().unwrap_or(20.0))
                .clamp(0.0, 1.0)
        };
        let mark = Self::state_mark(v.state, t);

        if !matches!(v.state, VelocityState::Loading | VelocityState::Error) && v.ships_24h > 0 {
            let active_pts = Self::arc_points(center, r, 0.0, frac);
            painter.add(eframe::egui::Shape::line(
                active_pts,
                Stroke::new(DIAL_STROKE, mark),
            ));
        }

        if !matches!(v.state, VelocityState::Loading | VelocityState::Error) && v.peak_24h_7d > 0 {
            let peak_frac = (v.peak_24h_7d.to_f32().unwrap_or(0.0)
                / dial_max.to_f32().unwrap_or(20.0))
            .clamp(0.0, 1.0);
            let peak_angle = Self::dial_angle(peak_frac);
            let p_in = Self::polar(center, r - 4.0, peak_angle);
            let p_out = Self::polar(center, r + 4.0, peak_angle);
            painter.line_segment([p_in, p_out], Stroke::new(1.5, t.faint));
        }

        if !matches!(v.state, VelocityState::Loading | VelocityState::Error) {
            let angle = Self::dial_angle(frac);
            let tip_in = Self::polar(center, r - 5.5, angle);
            let tip_out = Self::polar(center, r + 4.0, angle);
            let needle_colour = if v.ships_24h == 0 { t.muted } else { t.text };
            painter.line_segment([tip_in, tip_out], Stroke::new(2.0, needle_colour));
            painter.circle_filled(tip_out, 2.0, needle_colour);
        }

        match v.state {
            VelocityState::Loading => {
                painter.text(
                    pos2(center.x, center.y - 2.0),
                    Align2::CENTER_CENTER,
                    "—",
                    semibold(PAGE_TITLE),
                    t.muted,
                );
            }
            VelocityState::Error => {
                painter.text(
                    pos2(center.x, center.y - 2.0),
                    Align2::CENTER_CENTER,
                    "!",
                    semibold(PAGE_TITLE),
                    t.red,
                );
            }
            _ => {
                let num_colour = if v.ships_24h == 0 { t.muted } else { t.text };
                painter.text(
                    pos2(center.x, center.y - 3.0),
                    Align2::CENTER_CENTER,
                    v.ships_24h.to_string(),
                    semibold(PAGE_TITLE),
                    num_colour,
                );
                painter.text(
                    pos2(center.x, center.y + 11.0),
                    Align2::CENTER_CENTER,
                    "/24h",
                    regular(BADGE_TEXT),
                    t.faint,
                );
            }
        }

        let low_y = rect.bottom() - 2.0;
        painter.text(
            pos2(rect.left() + 6.0, low_y),
            Align2::LEFT_BOTTOM,
            "0",
            regular(BADGE_TEXT),
            t.faint,
        );
        painter.text(
            pos2(rect.right() - 6.0, low_y),
            Align2::RIGHT_BOTTOM,
            dial_max.to_string(),
            regular(BADGE_TEXT),
            t.faint,
        );
    }

    fn dial_angle(frac: f32) -> f32 {
        (DIAL_START_DEG + frac.clamp(0.0, 1.0) * DIAL_SWEEP_DEG) * PI / 180.0
    }

    fn polar(center: Pos2, radius: f32, angle: f32) -> Pos2 {
        pos2(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        )
    }

    fn arc_points(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
        let steps = (DIAL_SEGMENTS.to_f32().unwrap_or(36.0) * (to - from).abs())
            .ceil()
            .to_usize()
            .unwrap_or(2)
            .max(2);
        (0..=steps)
            .map(|i| {
                let frac = from
                    + (to - from) * (i.to_f32().unwrap_or(0.0) / steps.to_f32().unwrap_or(1.0));
                Self::polar(center, radius, Self::dial_angle(frac))
            })
            .collect()
    }

    fn paint_metrics(ui: &mut Ui, rect: Rect, v: &Velocity, t: &Palette) {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        match v.state {
            VelocityState::Loading => {
                child.add_space((rect.height() - ROW).max(0.0) * 0.5);
                child.add(
                    Label::new(RichText::new("Reading").font(regular(BODY)).color(t.muted))
                        .truncate(),
                );
                return;
            }
            VelocityState::Error => {
                child.add_space((rect.height() - ROW * 2.0).max(0.0) * 0.5);
                child.add(
                    Label::new(
                        RichText::new("Log not read")
                            .font(semibold(BODY))
                            .color(t.red),
                    )
                    .truncate(),
                );
                if let Some(detail) = &v.error {
                    let (res, elided) = cut(&mut child, detail, regular(CAPTION), t.muted);
                    if elided {
                        res.on_hover_text(detail);
                    }
                }
                return;
            }
            _ => {}
        }

        let cols = if rect.width() < 260.0 { 2 } else { 3 };
        let rows = if cols == 2 { 3 } else { 2 };
        let row_h = (rect.height() / rows.to_f32().unwrap_or(2.0)).min(ROW + 4.0);
        let top_pad = ((rect.height() - row_h * rows.to_f32().unwrap_or(2.0)) * 0.5).max(0.0);
        let col_w = ((rect.width() - SMALL_GAP * (cols - 1).to_f32().unwrap_or(2.0))
            / cols.to_f32().unwrap_or(3.0))
        .max(40.0);

        let burst_val = format!("{}/h", v.burst_1h);
        let avg_val = format!("{:.1}/d", v.avg_7d);
        let peak_val = format!("{}/d", v.peak_24h_7d);
        let cycle_val = Self::format_cycle(v.cycle_min);
        let engines_val = format!("{}/{}", v.engines_running, v.engines_configured);
        let pace_val = Self::format_pace(v.pace_ratio);

        let pace_colour = match v.pace_ratio {
            None => t.faint,
            Some(_) => Self::state_tone(v.state).colour(t),
        };
        let cycle_colour = if v.cycle_min.is_some() {
            t.text
        } else {
            t.faint
        };
        let dot_colour = if v.state == VelocityState::GateHeld {
            t.amber_mark
        } else if v.engines_running > 0 {
            t.green_mark
        } else {
            t.dim
        };

        let items: [(&str, &str, Color32, Option<Color32>); 6] = [
            ("1h burst", &burst_val, t.text, None),
            ("7d avg", &avg_val, t.text, None),
            ("7d peak", &peak_val, t.text, None),
            ("Cycle", &cycle_val, cycle_colour, None),
            ("Engines", &engines_val, t.text, Some(dot_colour)),
            ("Pace", &pace_val, pace_colour, None),
        ];

        for (idx, &(label, value, val_colour, dot)) in items.iter().enumerate() {
            let r_i = idx / cols;
            let c_i = idx % cols;
            let cell_rect = Rect::from_min_size(
                pos2(
                    rect.left() + c_i.to_f32().unwrap_or(0.0) * (col_w + SMALL_GAP),
                    rect.top() + top_pad + r_i.to_f32().unwrap_or(0.0) * row_h,
                ),
                vec2(col_w, row_h),
            );
            Self::paint_metric_cell(&mut child, cell_rect, label, value, val_colour, dot, t);
        }
    }

    fn paint_metric_cell(
        ui: &mut Ui,
        rect: Rect,
        label: &str,
        value: &str,
        val_colour: Color32,
        dot: Option<Color32>,
        t: &Palette,
    ) {
        let mut cell = ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        cell.set_clip_rect(rect);
        cell.spacing_mut().item_spacing.x = TIGHT_GAP * 2.0;
        cell.add(Label::new(RichText::new(label).font(regular(CAPTION)).color(t.faint)).truncate());
        if let Some(dot_c) = dot {
            let (dot_rect, _) = cell.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            cell.painter()
                .circle_filled(dot_rect.center(), DOT_RADIUS, dot_c);
        }
        cell.add(
            Label::new(RichText::new(value).font(semibold(BODY)).color(val_colour)).truncate(),
        );
    }

    fn paint_right_zone(
        ui: &mut Ui,
        rect: Rect,
        v: &Velocity,
        stale: bool,
        openness: f32,
        t: &Palette,
    ) {
        let top_rect = Rect::from_min_size(rect.min, vec2(rect.width(), ROW));
        let mut top = ui.new_child(
            UiBuilder::new()
                .max_rect(top_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        top.set_clip_rect(top_rect);
        top.spacing_mut().item_spacing.x = TIGHT_GAP * 2.0;

        let pill_label = if rect.width() < 165.0 && v.state == VelocityState::OverdriveHailMary {
            "Overdrive"
        } else {
            v.state.label()
        };
        pill(&mut top, pill_label, Self::state_tone(v.state), false);
        if stale {
            pill(&mut top, "Stale", Tone::Amber, false);
        }

        top.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = TIGHT_GAP;
            let (chevron_rect, _) =
                ui.allocate_exact_size(vec2(CHEVRON_SIZE, CHEVRON_SIZE), Sense::hover());
            Icon::Right
                .image(CHEVRON_SIZE)
                .tint(t.faint)
                .rotate(openness * FRAC_PI_2, vec2(PIVOT, PIVOT))
                .paint_at(ui, chevron_rect);
            let galley =
                ui.painter()
                    .layout_no_wrap("Lanes".to_string(), regular(CAPTION), t.muted);
            if ui.available_width() >= galley.size().x {
                let (label_rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                ui.painter().galley(label_rect.min, galley, t.muted);
            }
        });

        let spark_top = top_rect.bottom() + ROW_GAP;
        let spark_h = (rect.bottom() - spark_top).max(SPARK_BAR_H + SPARK_LABEL_H);
        let spark_rect =
            Rect::from_min_size(pos2(rect.left(), spark_top), vec2(rect.width(), spark_h));
        Self::paint_spark_strip(ui, spark_rect, v, t);
    }

    fn paint_spark_strip(ui: &Ui, rect: Rect, vel: &Velocity, palette: &Palette) {
        let painter = ui.painter();
        let bars_h = (rect.height() - SPARK_LABEL_H - TIGHT_GAP).max(8.0);
        let bars_rect = Rect::from_min_size(rect.min, vec2(rect.width(), bars_h));
        painter.hline(
            bars_rect.x_range(),
            bars_rect.bottom(),
            Stroke::new(1.0, palette.hair),
        );

        let bar_colour = match vel.state {
            VelocityState::Loading | VelocityState::Error => palette.hair,
            VelocityState::Idle => palette.dim,
            VelocityState::GateHeld => palette.amber_mark,
            VelocityState::Cruising => palette.blue_mark,
            VelocityState::OverdriveHailMary => palette.violet_mark,
        };

        let max_val = vel.hourly_24.iter().copied().max().unwrap_or(0).max(1);
        let count = 24.0_f32;
        let gap = 1.5_f32;
        let bar_w = ((bars_rect.width() - gap * (count - 1.0)) / count).max(1.0);

        for (idx, &val) in vel.hourly_24.iter().enumerate() {
            let bar_x = bars_rect.left() + idx.to_f32().unwrap_or(0.0) * (bar_w + gap);
            let active =
                !matches!(vel.state, VelocityState::Loading | VelocityState::Error) && val > 0;
            let bar_h = if active {
                let ratio = val.to_f32().unwrap_or(0.0) / max_val.to_f32().unwrap_or(1.0);
                (ratio * (bars_h - 2.0)).max(3.0)
            } else {
                1.5
            };
            let bar_rect = Rect::from_min_max(
                pos2(bar_x, bars_rect.bottom() - bar_h),
                pos2((bar_x + bar_w).min(bars_rect.right()), bars_rect.bottom()),
            );
            painter.rect_filled(
                bar_rect,
                CornerRadius::same(1),
                if active { bar_colour } else { palette.hair },
            );
        }

        let label_y = rect.bottom();
        painter.text(
            pos2(rect.left(), label_y),
            Align2::LEFT_BOTTOM,
            "-24h",
            regular(BADGE_TEXT),
            palette.faint,
        );
        if rect.width() >= 96.0 {
            painter.text(
                pos2(rect.center().x, label_y),
                Align2::CENTER_BOTTOM,
                "-12h",
                regular(BADGE_TEXT),
                palette.faint,
            );
        }
        painter.text(
            pos2(rect.right(), label_y),
            Align2::RIGHT_BOTTOM,
            "now",
            regular(BADGE_TEXT),
            palette.faint,
        );
    }

    fn drawer(ui: &mut Ui, v: &Velocity, stale: bool, t: &Palette) {
        ui.add_space(SMALL_GAP);
        let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(sep, CornerRadius::ZERO, t.hair);
        ui.add_space(SMALL_GAP);

        if stale {
            ui.add(
                Label::new(
                    RichText::new("Stale · last read failed")
                        .font(regular(CAPTION))
                        .color(t.amber),
                )
                .truncate(),
            );
            ui.add_space(TIGHT_GAP);
        }

        let max_ships = v
            .lanes
            .iter()
            .map(|l| l.ships_24h)
            .max()
            .unwrap_or(0)
            .max(1);
        let bar_colour = match v.state {
            VelocityState::GateHeld => t.amber_mark,
            VelocityState::OverdriveHailMary => t.violet_mark,
            VelocityState::Cruising => t.blue_mark,
            VelocityState::Error => t.red_mark,
            VelocityState::Loading | VelocityState::Idle => t.dim,
        };

        for lane in &v.lanes {
            Self::lane_row(ui, lane, max_ships, bar_colour, t);
        }
    }

    fn lane_row(
        ui: &mut Ui,
        lane: &LaneVelocity,
        max_ships: u32,
        bar_colour: Color32,
        t: &Palette,
    ) {
        let avail = ui.available_width().max(120.0);
        let (rect, _) = ui.allocate_exact_size(vec2(avail, ROW), Sense::hover());
        let name_w = DRAWER_NAME_W.min(avail * 0.42);
        let stat_w = DRAWER_STAT_W.min(avail * 0.46);
        let bar_w = (avail - name_w - stat_w - SMALL_GAP * 2.0).max(0.0);

        let name_rect = Rect::from_min_size(rect.min, vec2(name_w, ROW));
        let mut name_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(name_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        name_ui.set_clip_rect(name_rect);
        let (res, elided) = cut(&mut name_ui, &lane.name, regular(BODY), t.text);
        if elided {
            res.on_hover_text(&lane.name);
        }

        if bar_w >= 24.0 {
            let track_y = rect.center().y - BAR_H * 0.5;
            let track = Rect::from_min_size(
                pos2(name_rect.right() + SMALL_GAP, track_y),
                vec2(bar_w, BAR_H),
            );
            ui.painter()
                .rect_filled(track, CornerRadius::same(2), t.hair);
            if lane.ships_24h > 0 {
                let frac = (lane.ships_24h.to_f32().unwrap_or(0.0)
                    / max_ships.to_f32().unwrap_or(1.0))
                .clamp(0.0, 1.0);
                let fill = Rect::from_min_size(track.min, vec2((bar_w * frac).max(3.0), BAR_H));
                ui.painter()
                    .rect_filled(fill, CornerRadius::same(2), bar_colour);
            }
        }

        let stat_rect =
            Rect::from_min_size(pos2(rect.right() - stat_w, rect.min.y), vec2(stat_w, ROW));
        let mut stat_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(stat_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        stat_ui.set_clip_rect(stat_rect);
        stat_ui.spacing_mut().item_spacing.x = SMALL_GAP;
        let cycle = Self::format_cycle(lane.cycle_min);
        let cycle_colour = if lane.cycle_min.is_some() {
            t.muted
        } else {
            t.faint
        };
        stat_ui.add(
            Label::new(RichText::new(cycle).font(regular(BODY)).color(cycle_colour)).truncate(),
        );
        let ships_colour = if lane.ships_24h > 0 { t.text } else { t.faint };
        stat_ui.add(
            Label::new(
                RichText::new(format!("{}/24h", lane.ships_24h))
                    .font(semibold(BODY))
                    .color(ships_colour),
            )
            .truncate(),
        );
    }
}
