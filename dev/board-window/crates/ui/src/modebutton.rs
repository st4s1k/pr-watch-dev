use crate::away::DevMode;
use crate::widths::Widths;
use eframe::egui::{Color32, FontId, RichText, Ui};
use prw_ui::theme::{self, regular, semibold, Palette, Tone, BODY};

pub struct ModeButton;

impl ModeButton {
    pub fn label(mode: DevMode) -> &'static str {
        mode.word()
    }

    pub fn tooltip(mode: DevMode) -> &'static str {
        match mode {
            DevMode::Normal => {
                "Dev chat mode: normal (asks before decisions and sends notifications). Click to switch to auto."
            }
            DevMode::Auto => {
                "Dev chat mode: auto (decides reversible choices alone, no quiz or open question; no away notes). Click to switch to away."
            }
            DevMode::Away => {
                "Dev chat mode: away (decides reversible choices alone, no quiz, no phone push, writes away notes). Click to switch to normal."
            }
        }
    }

    pub fn font(mode: DevMode) -> FontId {
        match mode {
            DevMode::Normal => regular(BODY),
            DevMode::Auto | DevMode::Away => semibold(BODY),
        }
    }

    pub fn colour(mode: DevMode, t: &Palette, on_chrome: bool) -> Color32 {
        match mode {
            DevMode::Normal => {
                if on_chrome {
                    t.on_chrome_muted
                } else {
                    t.muted
                }
            }
            DevMode::Auto => {
                if on_chrome {
                    t.on_chrome_tone(Tone::Blue)
                } else {
                    t.blue
                }
            }
            DevMode::Away => {
                if on_chrome {
                    t.on_chrome_tone(Tone::Amber)
                } else {
                    t.amber
                }
            }
        }
    }

    pub fn width(ui: &Ui, b: &crate::Board) -> f32 {
        let mode = b.snap.dev_mode;
        Widths::text(ui.ctx(), Self::label(mode), Self::font(mode))
            + 2.0 * ui.spacing().button_padding.x
    }

    pub fn show(ui: &mut Ui, b: &mut crate::Board, on_chrome: bool) {
        let t = theme::tokens(ui.ctx());
        let mode = b.snap.dev_mode;
        let text = RichText::new(Self::label(mode))
            .font(Self::font(mode))
            .color(Self::colour(mode, t, on_chrome));
        let response = ui
            .add(prw_ui::controls::button(text).frame_when_inactive(false))
            .on_hover_text(Self::tooltip(mode));
        if response.clicked() {
            b.cycle_mode(ui.ctx());
        }
    }
}
