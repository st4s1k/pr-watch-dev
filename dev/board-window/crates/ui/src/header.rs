use crate::controls::dot;
use crate::loadmeter;
use crate::modebutton::ModeButton;
use crate::reader::when::When;
use crate::status;
use crate::whatsnew::BoardUpdate;
use crate::widths::Widths;
use crate::Board;
use eframe::egui::{self, Color32, Label, Popup, PopupCloseBehavior, RichText, ScrollArea, Ui};
use jiff::{Timestamp, Zoned};
use prw_ui::splitrow::SplitRow;
use prw_ui::theme::{self, regular, semibold, BODY, CONTROL_HIGH, SMALL};

const FOLLOWS: &str = "follows changes";
const SUBTITLE: &str = "What the development flow runs";
const GAP: f32 = 8.0;
const SIDES: f32 = 40.0;
const BETWEEN: f32 = 12.0;
const DOT_W: f32 = 8.0;
const WEEK_FALLBACK_W: f32 = 28.0;

struct WeekFace {
    name: String,
    figure: String,
    colour: Color32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RightParts(u8);

impl RightParts {
    const DONE: u8 = 1 << 0;
    const TIME: u8 = 1 << 1;
    const CORES: u8 = 1 << 2;
    const FOLLOWS: u8 = 1 << 3;
    const MODE: u8 = 1 << 4;

    fn from_fit(show_mode: bool, show_done: bool, fitted: [bool; 4]) -> Self {
        let mut bits = 0;
        if show_mode {
            bits |= Self::MODE;
        }
        if show_done {
            bits |= Self::DONE;
        }
        if fitted[0] {
            bits |= Self::TIME;
        }
        if fitted[1] {
            bits |= Self::CORES;
        }
        if fitted[3] {
            bits |= Self::FOLLOWS;
        }
        Self(bits)
    }

    fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RightKey {
    parts: RightParts,
    words: &'static str,
    now: String,
    status_w: u32,
    mode_w: u32,
    done_w: u32,
    week_w: u32,
}

#[derive(Clone)]
struct RightMeasured {
    key: RightKey,
    width: f32,
}

struct RightArgs<'a> {
    parts: RightParts,
    words: &'static str,
    colour: Color32,
    now: &'a str,
}

#[derive(Clone, Copy)]
enum VersionAction {
    Check,
    Update,
    Relaunch,
}

pub struct Header;

impl Header {
    pub fn fit(room: f32, fixed: f32, parts: [f32; 4]) -> [bool; 4] {
        let mut kept = [false; 4];
        let mut used = fixed;
        for (i, w) in parts.iter().enumerate() {
            used += w + GAP;
            if used > room {
                break;
            }
            kept[i] = true;
        }
        kept
    }

    pub fn strip(ui: &mut Ui, b: &Board) {
        let colours = loadmeter::MeterColours::from_palette(prw_ui::theme::tokens(ui.ctx()));
        let source = loadmeter::MeterSource {
            about: prw_ui::loadpanel::LoadFor::Builds,
            limit: b.snap.load_limit,
            read_reading: crate::buildsdisk::reading,
            run_command: prw_core::process::command_output,
        };
        let show_load = |ui: &mut Ui| {
            loadmeter::show_with(
                ui,
                loadmeter::MeterShow {
                    cores: true,
                    cells: true,
                },
                colours,
                source,
            );
        };
        if ui.layout().prefer_right_to_left() {
            show_load(ui);
            ui.add_space(BETWEEN);
            crate::donebutton::show(ui, b);
            ui.add_space(BETWEEN);
            status::show(ui, b);
        } else {
            status::show(ui, b);
            ui.add_space(BETWEEN);
            crate::donebutton::show(ui, b);
            ui.add_space(BETWEEN);
            show_load(ui);
        }
    }

    pub fn show(ui: &mut Ui, b: &mut Board) {
        let t = theme::tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        let now = b.snap.now.clone();
        let update = b.board_update();
        let update_label = update.chip_label();
        let version_w = if update_label.is_empty() {
            0.0
        } else {
            Self::version_w(ui, &update, &update_label) + GAP
        };
        let fixed = Widths::text(&ctx, "pr-watch dev", semibold(BODY))
            + Widths::text(&ctx, "Read failed", regular(BODY))
            + GAP
            + loadmeter::width(&ctx)
            + Widths::text(&ctx, "Week 100.0 %", semibold(BODY))
            + WEEK_FALLBACK_W
            + status::width(ui, b)
            + SIDES;
        let show_version = version_w > 0.0
            && (update.needs_attention() || fixed + version_w <= ui.available_width());
        let fixed = if show_version {
            fixed + version_w
        } else {
            fixed
        };
        let mode = ModeButton::width(ui, b) + BETWEEN;
        let show_mode = fixed + mode <= ui.available_width();
        let fixed = if show_mode { fixed + mode } else { fixed };
        let done = crate::donebutton::width(ui, b) + BETWEEN;
        let show_done = fixed + done <= ui.available_width();
        let fixed = if show_done { fixed + done } else { fixed };
        let parts = [
            Widths::text(&ctx, &now, semibold(BODY)),
            loadmeter::cores_width(&ctx),
            Widths::text(&ctx, SUBTITLE, regular(BODY)),
            Widths::text(&ctx, FOLLOWS, regular(SMALL)),
        ];
        let fitted = Self::fit(ui.available_width(), fixed, parts);
        let subtitle = fitted[2];
        let (words, colour) = Self::status_words(b, t);
        let right_args = RightArgs {
            parts: RightParts::from_fit(show_mode, show_done, fitted),
            words,
            colour,
            now: &now,
        };
        let (est_right_w, key) = Self::right_plan(ui, b, &right_args);
        let cache_id = egui::Id::unique("header-right-w");
        let cached: Option<RightMeasured> = ui.ctx().data(|d| d.get_temp(cache_id));
        let right_w = cached
            .as_ref()
            .filter(|c| c.key == key)
            .map_or(est_right_w, |c| c.width);
        let mut measured = 0.0f32;
        let mut version_action = None;
        let checking = b.busy(ui.ctx(), "Check for updates");
        SplitRow::single(right_w)
            .min_height(CONTROL_HIGH)
            .gap(GAP)
            .show(
                ui,
                |ui| {
                    ui.add_space(theme::ROW_GAP);
                    ui.add(
                        Label::new(
                            RichText::new("pr-watch dev")
                                .font(semibold(BODY))
                                .color(t.text),
                        )
                        .truncate(),
                    );
                    if show_version {
                        version_action = Self::version_button(ui, &update, &update_label, checking);
                    }
                    if subtitle {
                        ui.add(Label::new(RichText::new(SUBTITLE).color(t.faint)).truncate());
                    }
                },
                |ui| {
                    measured = Self::draw_right(ui, b, &right_args, t);
                },
            );
        match version_action {
            Some(VersionAction::Check) => b.check_board_updates(),
            Some(VersionAction::Update) => {
                b.press("Update now", crate::run::cmd(&["setup", "board"]));
            }
            Some(VersionAction::Relaunch) => b.request_relaunch(),
            None => {}
        }
        if measured > 0.0
            && ((measured - right_w).abs() > 0.5 || cached.as_ref().is_none_or(|c| c.key != key))
        {
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    cache_id,
                    RightMeasured {
                        key,
                        width: measured,
                    },
                )
            });
            if (measured - right_w).abs() > 0.5 {
                ui.ctx().request_repaint();
            }
        }
    }

    fn right_plan(ui: &Ui, b: &Board, args: &RightArgs<'_>) -> (f32, RightKey) {
        let ctx = ui.ctx();
        let show_mode = args.parts.has(RightParts::MODE);
        let show_done = args.parts.has(RightParts::DONE);
        let status_w = status::width(ui, b);
        let mode_w = if show_mode {
            ModeButton::width(ui, b)
        } else {
            0.0
        };
        let done_w = if show_done {
            crate::donebutton::width(ui, b)
        } else {
            0.0
        };
        let week_w = Self::week_w(ui, b);
        let load_w = loadmeter::width(ctx)
            + if args.parts.has(RightParts::CORES) {
                loadmeter::cores_width(ctx)
            } else {
                0.0
            };
        let state_w = Widths::text(ctx, args.words, regular(BODY));
        let now_w = if args.parts.has(RightParts::TIME) {
            Widths::text(ctx, args.now, semibold(BODY))
        } else {
            0.0
        };
        let follows_w = if args.parts.has(RightParts::FOLLOWS) {
            Widths::text(ctx, FOLLOWS, regular(SMALL))
        } else {
            0.0
        };
        let between_spaces = f32::from(2 + u8::from(show_mode) + u8::from(show_done)) * BETWEEN;
        let est_right_w = SplitRow::sum_w(
            ui,
            &[
                status_w, mode_w, done_w, week_w, load_w, DOT_W, state_w, now_w, follows_w,
            ],
        ) + between_spaces
            + theme::ROW_GAP;
        let key = RightKey {
            parts: args.parts,
            words: args.words,
            now: args.now.to_owned(),
            status_w: status_w.to_bits(),
            mode_w: mode_w.to_bits(),
            done_w: done_w.to_bits(),
            week_w: week_w.to_bits(),
        };
        (est_right_w, key)
    }

    fn status_words(b: &Board, t: &theme::Palette) -> (&'static str, Color32) {
        if b.read_failed {
            ("Read failed", t.red)
        } else if b.snap.is_empty() {
            ("Reading", t.faint)
        } else {
            ("Live", t.green)
        }
    }

    fn draw_right(ui: &mut Ui, b: &mut Board, args: &RightArgs<'_>, t: &theme::Palette) -> f32 {
        status::show(ui, b);
        ui.add_space(BETWEEN);
        if args.parts.has(RightParts::MODE) {
            ModeButton::show(ui, b, false);
            ui.add_space(BETWEEN);
        }
        if args.parts.has(RightParts::DONE) {
            crate::donebutton::show(ui, b);
            ui.add_space(BETWEEN);
        }
        Self::week(ui, b);
        ui.add_space(BETWEEN);
        loadmeter::show_with(
            ui,
            loadmeter::MeterShow {
                cores: args.parts.has(RightParts::CORES),
                cells: true,
            },
            loadmeter::MeterColours::from_palette(prw_ui::theme::tokens(ui.ctx())),
            loadmeter::MeterSource {
                about: prw_ui::loadpanel::LoadFor::Builds,
                limit: b.snap.load_limit,
                read_reading: crate::buildsdisk::reading,
                run_command: prw_core::process::command_output,
            },
        );
        dot(ui, args.colour, true);
        ui.label(RichText::new(args.words).color(args.colour));
        if args.parts.has(RightParts::TIME) {
            ui.label(RichText::new(args.now).font(semibold(BODY)).color(t.muted));
        }
        if args.parts.has(RightParts::FOLLOWS) {
            ui.label(RichText::new(FOLLOWS).font(regular(SMALL)).color(t.faint));
        }
        ui.add_space(theme::ROW_GAP);
        ui.min_rect().width()
    }

    fn version_w(ui: &Ui, update: &BoardUpdate, label: &str) -> f32 {
        let font = if update.needs_attention() {
            semibold(SMALL)
        } else {
            regular(SMALL)
        };
        Widths::text(ui.ctx(), label, font) + 2.0 * ui.spacing().button_padding.x
    }

    fn version_button(
        ui: &mut Ui,
        update: &BoardUpdate,
        label: &str,
        checking: bool,
    ) -> Option<VersionAction> {
        let t = theme::tokens(ui.ctx());
        let attention = update.needs_attention();
        let colour = if update.updating {
            t.amber
        } else if update.binary_newer || !update.ahead.is_empty() {
            t.blue
        } else {
            t.faint
        };
        let font = if attention {
            semibold(SMALL)
        } else {
            regular(SMALL)
        };
        let text = RichText::new(label).font(font).color(colour);
        let res = ui
            .add(prw_ui::controls::button(text).frame_when_inactive(attention))
            .on_hover_text("Devboard build version and updates");
        let popup_id = egui::Id::unique("board-window-update");
        let mut action = None;
        Popup::from_toggle_button_response(&res)
            .id(popup_id)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .gap(3.0)
            .frame(egui::Frame::popup(&ui.ctx().global_style()).inner_margin(8))
            .show(|ui| {
                ui.set_max_width(theme::DIALOG_WIDTH);
                action = Self::update_popover(ui, update, checking);
            });
        action
    }

    fn format_time(at: i64) -> Option<String> {
        let ts = Timestamp::from_second(at).ok()?;
        Some(When::said(ts, &Zoned::now()))
    }

    fn update_popover(ui: &mut Ui, update: &BoardUpdate, checking: bool) -> Option<VersionAction> {
        let t = theme::tokens(ui.ctx());
        ui.spacing_mut().item_spacing.y = 4.0;
        let sha = update.short();
        let title = if sha.is_empty() {
            "Devboard".to_string()
        } else {
            format!("Devboard {sha}")
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(title).font(semibold(BODY)).color(t.text));
            if let Some(when) = update.built_at.and_then(Self::format_time) {
                ui.label(
                    RichText::new(format!("Built {when}"))
                        .font(regular(SMALL))
                        .color(t.faint),
                );
            }
        });
        if update.updating {
            ui.label(RichText::new("Updating devboard…").color(t.amber));
        } else if update.binary_newer {
            ui.label(
                RichText::new("Newer build ready on disk")
                    .font(semibold(BODY))
                    .color(t.blue),
            );
        } else if !update.ahead.is_empty() {
            let n = update.ahead.len();
            let noun = if n == 1 { "update" } else { "updates" };
            ui.label(
                RichText::new(format!("{n} {noun} available"))
                    .font(semibold(BODY))
                    .color(t.blue),
            );
            ScrollArea::vertical()
                .id_salt("board-update-ahead")
                .max_height(150.0)
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    for subject in &update.ahead {
                        ui.add(
                            Label::new(
                                RichText::new(format!("• {subject}"))
                                    .font(regular(SMALL))
                                    .color(t.text),
                            )
                            .wrap(),
                        );
                    }
                });
        } else {
            ui.label(RichText::new("Up to date").color(t.green));
        }
        let mut action = None;
        ui.horizontal(|ui| {
            let check_label = if checking {
                "Checking…"
            } else {
                "Check for updates"
            };
            if ui
                .add_enabled(!checking, prw_ui::controls::button(check_label))
                .clicked()
            {
                action = Some(VersionAction::Check);
            }
            let update_label = if update.updating {
                "Updating…"
            } else {
                "Update now"
            };
            if ui
                .add_enabled(!update.updating, prw_ui::controls::button(update_label))
                .clicked()
            {
                action = Some(if update.binary_newer {
                    VersionAction::Relaunch
                } else {
                    VersionAction::Update
                });
            }
        });
        if !update.recent.is_empty() {
            ui.separator();
            ui.label(
                RichText::new("Recent updates")
                    .font(semibold(SMALL))
                    .color(t.muted),
            );
            ScrollArea::vertical()
                .id_salt("board-update-recent")
                .max_height(180.0)
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    for entry in update.recent.iter().take(5) {
                        let short = BoardUpdate::short_sha(&entry.sha);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(short).monospace().color(t.muted));
                            if let Some(when) = entry.at.and_then(Self::format_time) {
                                ui.label(RichText::new(when).font(regular(SMALL)).color(t.faint));
                            }
                        });
                        for title in &entry.titles {
                            ui.add(
                                Label::new(
                                    RichText::new(format!("• {title}"))
                                        .font(regular(SMALL))
                                        .color(t.text),
                                )
                                .wrap(),
                            );
                        }
                    }
                });
        }
        action
    }

    fn week_parts(b: &Board, tok: &theme::Palette) -> WeekFace {
        let set = &b.snap.settings;
        let step = crate::sources::Sources::in_use(set);
        let claude = &b.snap.usage;
        let pace = b.snap.pace_usage();
        if step == crate::reader::sources::Step::Api {
            let (figure, colour) = match &claude.credit {
                Ok(Some(c)) => (crate::usage::money(c.week), tok.muted),
                Ok(None) => ("$0".into(), tok.faint),
                Err(_) => ("unknown".into(), tok.red),
            };
            WeekFace {
                name: step.short_name().to_string(),
                figure,
                colour,
            }
        } else if step.is_api() {
            WeekFace {
                name: step.short_name().to_string(),
                figure: "API".into(),
                colour: tok.muted,
            }
        } else {
            let (figure, colour) = match pace.used() {
                Some(used) => (
                    format!("{used:.1} %"),
                    crate::usage::UsageCard::tone(pace).colour(tok),
                ),
                None => ("-".into(), tok.faint),
            };
            let name = if pace.pool.is_some() {
                format!("{} · Week", step.short_name())
            } else {
                pace.line()
                    .filter(|l| !l.plan.is_empty())
                    .map_or("Week".to_string(), |l| format!("{} · Week", l.plan))
            };
            WeekFace {
                name,
                figure,
                colour,
            }
        }
    }

    fn week_w(ui: &Ui, b: &Board) -> f32 {
        let tok = theme::tokens(ui.ctx());
        let face = Self::week_parts(b, tok);
        let s = ui.spacing();
        Widths::text(ui.ctx(), &face.name, regular(BODY))
            + s.icon_spacing
            + Widths::text(ui.ctx(), &face.figure, semibold(BODY))
            + 2.0 * s.button_padding.x
    }

    fn week(ui: &mut Ui, b: &Board) {
        let tok = theme::tokens(ui.ctx());
        let set = &b.snap.settings;
        let step = crate::sources::Sources::in_use(set);
        let claude = &b.snap.usage;
        let pace = b.snap.pace_usage();
        let face = Self::week_parts(b, tok);
        let mut atoms = egui::Atoms::new(
            RichText::new(face.name)
                .font(regular(BODY))
                .color(tok.muted),
        );
        atoms.push_right(
            RichText::new(face.figure)
                .font(semibold(BODY))
                .color(face.colour),
        );
        let res = ui.add(prw_ui::controls::button(atoms).frame_when_inactive(false));
        egui::Popup::from_toggle_button_response(&res)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(3.0)
            .frame(egui::Frame::popup(&ui.ctx().global_style()).inner_margin(8))
            .show(|ui| {
                ui.set_max_width(theme::DIALOG_WIDTH);
                if step.is_api() {
                    crate::usage::UsageCard::api_figures(ui, step, claude);
                } else {
                    crate::usage::UsageCard::figures(ui, pace);
                }
            });
    }
}
