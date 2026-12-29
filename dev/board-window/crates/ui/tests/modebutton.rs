use crate::common;
use eframe::egui::{accesskit::Role, vec2};
use egui_kittest::kittest::Queryable;
use prw_dev_ui::away::{Away, DevMode};
use prw_dev_ui::modebutton::ModeButton;
use prw_dev_ui::{header, Board};
use prw_ui::theme::{self, Palette};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("modebutton-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("dev-mode.json")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn away_reads_and_toggles_dev_mode_file() {
    let dir = TempDir::new("away-file");
    let away = Away { file: dir.file() };
    assert_eq!(away.dev_mode(), DevMode::Normal);
    assert!(!away.is_away());
    assert!(!away.decides_alone());

    away.set_mode("auto").unwrap();
    assert_eq!(away.dev_mode(), DevMode::Auto);
    assert!(!away.is_away());
    assert!(away.decides_alone());
    assert_eq!(away.mode().as_deref(), Some("auto"));

    away.set_mode("away").unwrap();
    assert_eq!(away.dev_mode(), DevMode::Away);
    assert!(away.is_away());
    assert!(away.decides_alone());
    assert_eq!(away.mode().as_deref(), Some("away"));

    for legacy in ["night", "remote", "backpack"] {
        away.set_mode(legacy).unwrap();
        assert_eq!(away.dev_mode(), DevMode::Away, "{legacy}");
        assert!(away.is_away(), "{legacy}");
        assert!(away.decides_alone(), "{legacy}");
    }

    away.set_mode("normal").unwrap();
    assert_eq!(away.dev_mode(), DevMode::Normal);
    assert!(!away.is_away());
    assert!(!away.decides_alone());
    assert_eq!(away.mode(), None);
}

#[test]
fn mode_button_renders_lowercase_and_cycles_across_all_three_modes() {
    let dir = TempDir::new("toggle");
    let file = dir.file();
    let mut board = Board::new(common::saved());
    board.away_file = Some(file.clone());

    let mut harness =
        prw_ui::kit_harness::builder(&theme::SPRING_NIGHT, crate::common::card_set_up)
            .with_size(vec2(240.0, 80.0))
            .with_pixels_per_point(2.0)
            .build_ui_state(
                |ui, b: &mut Board| {
                    ModeButton::show(ui, b, false);
                },
                board,
            );
    harness.run_steps(3);
    harness
        .get_by_role_and_label(Role::Button, "normal")
        .click();
    harness.run_steps(3);

    assert_eq!(harness.state().snap.dev_mode, DevMode::Auto);
    assert_eq!(Away { file: file.clone() }.dev_mode(), DevMode::Auto);
    harness.get_by_role_and_label(Role::Button, "auto").click();
    harness.run_steps(3);

    assert_eq!(harness.state().snap.dev_mode, DevMode::Away);
    assert!(Away { file: file.clone() }.is_away());
    harness.get_by_role_and_label(Role::Button, "away").click();
    harness.run_steps(3);

    assert_eq!(harness.state().snap.dev_mode, DevMode::Normal);
    assert_eq!(Away { file }.dev_mode(), DevMode::Normal);
    assert!(harness
        .query_by_role_and_label(Role::Button, "normal")
        .is_some());
}

#[test]
fn standalone_header_shows_mode_toggle_and_accounts_for_width() {
    for (mode, expected) in [("auto", "auto"), ("away", "away")] {
        let mut r = common::saved();
        r["dev_mode"] = json!(mode);
        let mut board = Board::new(r);
        let dir = TempDir::new(&format!("header-{mode}"));
        board.away_file = Some(dir.file());

        let mut harness =
            prw_ui::kit_harness::builder(&theme::SPRING_NIGHT, crate::common::card_set_up)
                .with_size(vec2(1200.0, 80.0))
                .with_pixels_per_point(2.0)
                .build_ui_state(
                    |ui, b: &mut Board| {
                        header::Header::show(ui, b);
                    },
                    board,
                );
        harness.run_steps(3);
        assert!(harness
            .query_by_role_and_label(Role::Button, expected)
            .is_some());
    }
}

#[test]
fn mode_button_contrast_passes_in_light_and_dark_themes() {
    let light = Palette::spring_d2();
    for palette in [&light, &theme::SPRING_NIGHT] {
        for mode in [DevMode::Normal, DevMode::Auto, DevMode::Away] {
            let on_chrome = ModeButton::colour(mode, palette, true);
            assert!(
                theme::contrast(on_chrome, palette.chrome) >= 4.5,
                "chrome contrast too low for mode={mode:?}: {}",
                theme::contrast(on_chrome, palette.chrome)
            );
            let on_surface = ModeButton::colour(mode, palette, false);
            assert!(
                theme::contrast(on_surface, palette.bg) >= 4.5,
                "surface contrast too low for mode={mode:?}: {}",
                theme::contrast(on_surface, palette.bg)
            );
        }
    }
}
