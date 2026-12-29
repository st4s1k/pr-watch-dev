use crate::common::{self, saved, Text};
use crate::lanehead::runner;
use eframe::egui::vec2;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use prw_dev_ui::cards::fit_title;
use prw_dev_ui::panes::DevCard;
use prw_dev_ui::reader::estimate::{CostUnit, Estimate};
use prw_dev_ui::reader::flight::InFlight;
use prw_dev_ui::reader::queue::QueueRow;
use prw_dev_ui::reader::runner::State;
use prw_dev_ui::reader::shipping::StageState::{Running, Waits};
use prw_dev_ui::reader::sources::{Pool, Step, Way};
use prw_dev_ui::Board;

const WIDTHS: [f32; 4] = [30.0, 30.0, 30.0, 30.0];
const ZERO: [bool; 4] = [false, true, false, false];

#[test]
fn a_title_that_fits_keeps_its_full_pill_and_every_fact() {
    assert_eq!(
        fit_title(&[60.0, 20.0], &WIDTHS, &ZERO, 4.0, 200.0),
        (0, vec![0, 1, 2, 3])
    );
}

#[test]
fn a_tight_title_hides_zeros_before_it_shortens_the_pill() {
    assert_eq!(
        fit_title(&[60.0, 20.0], &WIDTHS, &ZERO, 4.0, 160.0),
        (0, vec![0, 2, 3])
    );
}

#[test]
fn a_tighter_title_shortens_the_pill_before_it_drops_a_fact() {
    assert_eq!(
        fit_title(&[60.0, 20.0], &WIDTHS, &ZERO, 4.0, 130.0),
        (1, vec![0, 2, 3])
    );
}

#[test]
fn a_title_too_tight_for_the_short_pill_drops_facts_from_the_end() {
    assert_eq!(
        fit_title(&[60.0, 20.0], &WIDTHS, &ZERO, 4.0, 60.0),
        (1, vec![0])
    );
}

#[test]
fn a_pill_with_no_short_form_drops_facts_as_before() {
    assert_eq!(
        fit_title(&[60.0], &WIDTHS, &ZERO, 4.0, 130.0),
        (0, vec![0, 2])
    );
}

fn building_bugs() -> serde_json::Value {
    let mut r = saved();
    common::runner(&mut r, "bugs", |x| {
        (x.running, x.state, x.building, x.paused, x.bugs_wait) =
            (true, State::Building, None, None, 0);
    });
    common::flight(&mut r, "bugs", |f| {
        *f = InFlight::Item(Box::new(runner([Running, Waits, Waits, Waits], "")));
    });
    let gemini = Step::Agy(Pool::Gemini, Way::Subscription);
    common::queue(&mut r, "bugs", |q| {
        q.rows = (0..12)
            .map(|n| QueueRow {
                id: format!("row-{n}"),
                source: Some(gemini),
                estimate: Some(Estimate {
                    source: gemini,
                    unit: CostUnit::QuotaPct,
                    value: Some(1.0),
                    has_fallback: false,
                }),
                ..QueueRow::default()
            })
            .collect();
    });
    r
}

fn lanes(width: f32) -> Harness<'static, Board> {
    common::card_alone(DevCard::Lanes, width, 2400.0, Board::new(building_bugs()))
}

fn title_items(h: &Harness<'static, Board>) -> Vec<Text> {
    let all = common::texts_and_dots(h).0;
    let y = all
        .iter()
        .find(|t| t.words == "App bugs" && t.rect.min.x < 120.0)
        .map(|t| t.rect.center().y)
        .expect("the App bugs title is drawn");
    let mut row: Vec<Text> = all
        .into_iter()
        .filter(|t| (t.rect.center().y - y).abs() < 6.0 && !t.words.trim().is_empty())
        .collect();
    row.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
    row
}

fn title_row(h: &Harness<'static, Board>) -> Vec<String> {
    title_items(h).into_iter().map(|t| t.words).collect()
}

fn narrow_lanes() -> Harness<'static, Board> {
    let wide = 1400.0;
    let mut h = lanes(wide);
    let row = title_items(&h);
    assert!(
        row.iter().any(|t| t.words == "Building · since 05:51"),
        "wide pane should fit full pill: {:?}",
        row.iter().map(|t| &t.words).collect::<Vec<_>>()
    );
    let quota_end = row
        .iter()
        .find(|t| t.words.contains("Gemini quota"))
        .map(|t| t.rect.max.x)
        .expect("Gemini quota in wide pane");
    let right_start = row
        .iter()
        .find(|t| t.words.starts_with("Hail Mary"))
        .map(|t| t.rect.min.x)
        .expect("Hail Mary toggle in wide pane");
    let narrow = (quota_end + (wide - right_start)).ceil();
    h.set_size(vec2(narrow, 2400.0));
    h.run_steps(4);
    h
}

#[test]
fn a_building_lane_keeps_its_quota_figure_in_a_narrow_pane() {
    let row = title_row(&narrow_lanes());
    assert!(
        row.iter().any(|t| t.contains("Gemini quota")),
        "the quota is gone: {row:?}"
    );
    assert!(row.iter().any(|t| t == "Building"), "{row:?}");
}

#[test]
fn a_building_lane_shows_since_when_the_pane_is_wide() {
    let row = title_row(&lanes(1000.0));
    assert!(row.iter().any(|t| t.contains("Gemini quota")), "{row:?}");
    assert!(row.iter().any(|t| t == "Building · since 05:51"), "{row:?}");
}

#[test]
fn the_short_pill_says_its_full_words_on_hover() {
    let mut h = narrow_lanes();
    assert!(h.query_by_label_contains("since 05:51").is_none());
    h.query_all_by_label("Building")
        .next()
        .expect("the pill")
        .hover();
    h.run_steps(8);
    assert!(h
        .query_by_label_contains("Building · since 05:51")
        .is_some());
}
