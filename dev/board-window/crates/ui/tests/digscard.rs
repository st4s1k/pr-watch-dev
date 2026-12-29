use prw_dev_ui::digscard::DigsCard;
use prw_dev_ui::loops::digs::Dig;
use prw_dev_ui::reader::gateheld::GatePause;
use prw_ui::theme::Tone;

fn dig(topic: &str, queued: &str) -> Dig {
    Dig {
        topic: topic.into(),
        queued: queued.into(),
        state: Dig::QUEUED.into(),
        tries: 0,
        brief: String::new(),
    }
}

#[test]
fn a_running_dig_says_running_and_its_minutes() {
    let mut d = dig("a", "2026-11-01 10:00");
    d.state = Dig::RUNNING.into();
    assert_eq!(
        DigsCard::words(&d, None, Some(13), None),
        [("Running · 13 min".to_string(), Tone::Green)]
    );
    assert_eq!(
        DigsCard::words(&d, None, None, None),
        [("Queued".to_string(), Tone::Plain)]
    );
}

#[test]
fn a_gated_dig_says_the_usage_gate_and_when() {
    let gate = GatePause {
        until: "17:35".into(),
        next_look: "18:00".into(),
    };
    assert_eq!(
        DigsCard::words(&dig("a", "x"), None, None, Some(&gate)),
        [
            ("Waits for the usage gate".to_string(), Tone::Amber),
            ("back 17:35".to_string(), Tone::Plain)
        ]
    );
}

#[test]
fn a_queued_dig_names_the_one_ahead() {
    assert_eq!(
        DigsCard::words(&dig("b", "x"), Some("a"), None, None),
        [
            ("Queued".to_string(), Tone::Plain),
            ("next after a".to_string(), Tone::Plain)
        ]
    );
}

#[test]
fn digs_card_log_button_toggles_independently_of_sessions_log() {
    use crate::common::{saved, settle};
    use eframe::egui::accesskit::Role;
    use egui_kittest::kittest::{By, Queryable};
    use prw_dev_ui::panes::DevCard;
    use prw_dev_ui::Board;
    use serde_json::json;

    let mut r = saved();
    r["digs"] = json!([{"topic": "alpha-dig", "queued": "2026-11-01 10:00", "state": "running", "tries": 0, "brief": ""}]);
    r["sessions"]["runner"] = json!([{
        "lane": "",
        "label": "dig",
        "pid": "99",
        "minutes": 5,
        "cost": {"Err": "n"},
        "runs_on": {"Err": "n"}
    }]);
    r["log"] = json!({"Ok": ["2026-11-01 10:01 dig line"]});
    let mut b = Board::new(r);
    b.log = false;
    assert!(!b.digs_log.is_open());

    let mut h = crate::paneswidth::draw_card(DevCard::Topics, 600.0, b);
    h.get(By::new().label("Log").role(Role::Button)).click();
    settle(&mut h);

    assert!(h.state().digs_log.is_open());
    assert!(!h.state().log);
    h.get_by_label("2026-11-01 10:01 dig line");

    h.get(By::new().label("Close log").role(Role::Button))
        .click();
    settle(&mut h);

    assert!(!h.state().digs_log.is_open());
    assert!(!h.state().log);
    assert!(h.query_by_label("2026-11-01 10:01 dig line").is_none());
}
