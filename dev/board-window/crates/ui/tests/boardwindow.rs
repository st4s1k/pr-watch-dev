use crate::common;
use eframe::egui::{self, accesskit::Role};
use egui_kittest::kittest::{By, Queryable};
use egui_kittest::Harness;
use prw_dev_ui::boardwindow::{BoardWindow, TABS};
use prw_dev_ui::panes::DevCard;
use prw_dev_ui::Board;

#[test]
fn board_window_renders_every_tab_and_switches_cleanly() {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1240.0, 860.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, win: &mut BoardWindow| win.show(ui),
            BoardWindow::new(Board::new(common::saved())),
        );
    h.run_ok();
    assert_eq!(h.state().active(), DevCard::Lanes);
    for card in TABS {
        h.get(By::new().label(card.title()).role(Role::Tab)).click();
        h.run_ok();
        assert_eq!(h.state().active(), card);
    }
}

#[test]
fn board_window_icon_renders_dev_svg() {
    let icon = BoardWindow::icon().expect("icon-dev.svg renders");
    assert_eq!(icon.width, 128);
    assert_eq!(icon.height, 128);
    assert_eq!(icon.rgba.len(), 128 * 128 * 4);
    assert!(icon.rgba.iter().any(|&b| b != 0));
}
