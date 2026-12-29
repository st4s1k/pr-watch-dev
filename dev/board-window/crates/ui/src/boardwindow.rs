use crate::badges::TabBadge;
use crate::cards;
use crate::confirm;
use crate::header::Header;
use crate::panes::DevCard;
use crate::run;
use crate::runners;
use crate::selfwatch::SelfWatch;
use crate::Board;
use eframe::egui::{self, Ui};
use num_traits::ToPrimitive;
use prw_ui::theme;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ICON_SVG: &[u8] = include_bytes!("../../../assets/icons/icon-dev.svg");
const ICON_SIZE: u32 = 128;
const USAGE: &str = "usage: prw-dev board [tools folder]";

pub const TABS: [DevCard; 6] = [
    DevCard::Lanes,
    DevCard::BuildUsage,
    DevCard::BuildActivity,
    DevCard::BuildAlerts,
    DevCard::Topics,
    DevCard::BuildSettings,
];

pub struct BoardWindow {
    board: Board,
    active: DevCard,
    tools: Option<PathBuf>,
    watch: Option<SelfWatch>,
    relaunching: bool,
}

impl BoardWindow {
    pub fn new(board: Board) -> Self {
        Self {
            board,
            active: DevCard::Lanes,
            tools: None,
            watch: None,
            relaunching: false,
        }
    }

    pub fn live(tools: &Path, ctx: &egui::Context) -> Self {
        Board::set_up(ctx);
        ctx.global_style_mut(|s| s.spacing.scroll.kinetic.rubber_band = false);
        let mut win = Self::new(Board::connect_live(tools, ctx));
        win.tools = Some(tools.to_path_buf());
        win.watch = SelfWatch::current();
        win
    }

    pub fn active(&self) -> DevCard {
        self.active
    }

    pub fn select(&mut self, card: DevCard) {
        self.active = card;
    }

    pub fn board(&self) -> &Board {
        &self.board
    }

    pub fn board_mut(&mut self) -> &mut Board {
        &mut self.board
    }

    pub fn icon() -> Option<egui::IconData> {
        let tree = resvg::usvg::Tree::from_data(ICON_SVG, &resvg::usvg::Options::default()).ok()?;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(ICON_SIZE, ICON_SIZE)?;
        let size = tree.size();
        let side = ICON_SIZE.to_f32()?;
        let scale = (side / size.width()).min(side / size.height());
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let rgba = pixmap
            .pixels()
            .iter()
            .flat_map(|px| {
                let c = px.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect();
        Some(egui::IconData {
            rgba,
            width: ICON_SIZE,
            height: ICON_SIZE,
        })
    }

    pub fn show(&mut self, ui: &mut Ui) {
        Board::set_up(ui.ctx());
        ui.ctx()
            .global_style_mut(|s| s.spacing.scroll.kinetic.rubber_band = false);
        self.board.tick(
            ui.ctx(),
            ui.ctx().input(|i| i.viewport().visible()) != Some(false),
        );
        if !self.relaunching {
            let exe = self.watch.as_mut().and_then(SelfWatch::poll).or_else(|| {
                self.board.take_relaunch().then(|| {
                    self.watch
                        .as_ref()
                        .map(|w| w.path().to_path_buf())
                        .or_else(|| std::env::current_exe().ok())
                })?
            });
            if let Some(exe) = exe {
                let tools_arg = self
                    .tools
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let is_board_bin = exe
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "prw-dev-board");
                let launched = match (is_board_bin, tools_arg.is_empty()) {
                    (true, true) => SelfWatch::spawn_detached(&exe, &[]),
                    (true, false) => SelfWatch::spawn_detached(&exe, &[&tools_arg]),
                    (false, true) => SelfWatch::spawn_detached(&exe, &["board"]),
                    (false, false) => SelfWatch::spawn_detached(&exe, &["board", &tools_arg]),
                };
                if launched {
                    self.relaunching = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        let t = theme::tokens(ui.ctx());
        egui::Panel::top("board-window-header")
            .frame(
                egui::Frame::new()
                    .fill(t.bg)
                    .inner_margin(egui::Margin::symmetric(
                        cards::SIDE - theme::ROW_MARGIN,
                        theme::ROW_MARGIN,
                    )),
            )
            .show(ui, |ui| Header::show(ui, &mut self.board));
        egui::Panel::top("board-window-tabs")
            .frame(
                egui::Frame::new()
                    .fill(t.bg)
                    .inner_margin(egui::Margin::symmetric(cards::SIDE, 0)),
            )
            .show(ui, |ui| self.tab_bar(ui, t));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t.bg))
            .show(ui, |ui| {
                self.active.draw(ui, &mut self.board);
            });
        if !self.board.snap.is_empty() && confirm::take_stop_now(ui.ctx()) {
            confirm::ask(
                ui.ctx(),
                runners::stop_now(&self.board, run::cmd(&["stop-all", "now"])),
            );
        }
        confirm::show(ui, &mut self.board);
    }

    fn tab_bar(&mut self, ui: &mut Ui, t: &theme::Palette) {
        let full_x = ui.available_rect_before_wrap().x_range();
        let bar = ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = theme::NO_GAP;
            let mut active_rect = None;
            for card in TABS {
                let active = self.active == card;
                let badge = TabBadge::of(card, &self.board);
                let title = match &badge {
                    Some(badge) => format!("{} ({})", card.title(), badge.count),
                    None => card.title().to_string(),
                };
                let font = if active {
                    theme::semibold(theme::BODY)
                } else {
                    theme::regular(theme::BODY)
                };
                let galley = ui.painter().layout_no_wrap(title, font, theme::INHERITED);
                let size = egui::vec2(
                    galley.size().x + theme::PAD + theme::PAD,
                    theme::CONTROL_HIGH + theme::TIGHT_GAP,
                );
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::accesskit::Role::Tab,
                        true,
                        active,
                        card.title(),
                    )
                });
                let colour = if active || response.hovered() {
                    t.text
                } else if let Some(badge) = &badge {
                    match badge.tone {
                        theme::Tone::Red => t.red,
                        theme::Tone::Amber => t.amber,
                        _ => t.muted,
                    }
                } else {
                    t.muted
                };
                let pos = egui::pos2(
                    rect.left() + theme::PAD,
                    rect.center().y - galley.size().y / 2.0,
                );
                ui.painter().galley(pos, galley, colour);
                if response.clicked() {
                    self.active = card;
                }
                if self.active == card {
                    active_rect = Some(rect);
                }
            }
            active_rect
        });
        let y = bar.response.rect.bottom();
        ui.painter()
            .hline(full_x, y, egui::Stroke::new(theme::TAB_EDGE, t.hair));
        if let Some(rect) = bar.inner {
            ui.painter().hline(
                rect.x_range(),
                y,
                egui::Stroke::new(theme::TIGHT_GAP, t.blue),
            );
        }
    }
}

impl eframe::App for BoardWindow {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn save(&mut self, s: &mut dyn eframe::Storage) {
        self.board.keep(s);
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

pub fn main(args: &[String]) -> i32 {
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "--help" | "-h"))
    {
        println!("{USAGE}");
        return 0;
    }
    if args.len() > 1 {
        eprintln!("{USAGE}");
        return 2;
    }
    let Some(tools) = args
        .first()
        .map(PathBuf::from)
        .or_else(crate::cmds::tools_folder)
    else {
        eprintln!("prw-dev board: no tools folder (set PR_WATCH_TOOLS)");
        return 1;
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("PR Watch Devboard")
        .with_inner_size([1240.0, 860.0])
        .with_min_inner_size([720.0, 480.0]);
    if let Some(icon) = BoardWindow::icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    match eframe::run_native(
        "pr-watch-devboard",
        options,
        Box::new(move |cc| {
            let mut win = BoardWindow::live(&tools, &cc.egui_ctx);
            if let Some(storage) = cc.storage {
                win.board_mut().restore(storage);
            }
            Ok(Box::new(win))
        }),
    ) {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("prw-dev board: {why}");
            1
        }
    }
}
