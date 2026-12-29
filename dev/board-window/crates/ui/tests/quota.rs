use crate::common::at;
use prw_dev_ui::reader::quota::{Limit, Quota, Span};
use prw_dev_ui::usage::UsageCard;
use prw_ui::theme::SPRING_NIGHT;
use prw_ui::themes::LIGHT;

#[test]
fn usage_card_shows_agy_signin_quota_apart_from_claude_week() {
    assert!(UsageCard::agy_rows(false, None, &SPRING_NIGHT).is_empty());

    let unread = UsageCard::agy_rows(true, None, &SPRING_NIGHT);
    assert_eq!(unread.len(), 1);
    assert_eq!(
        (
            unread[0].name.as_str(),
            unread[0].words.as_str(),
            unread[0].colour
        ),
        ("Antigravity", "not read yet", SPRING_NIGHT.faint)
    );

    let failed = Quota {
        at: at("2026-12-05 14:30").as_second(),
        limits: vec![],
        error: Some("agy /usage timed out after 20 s".into()),
    };
    let err_rows = UsageCard::agy_rows(true, Some(&failed), &SPRING_NIGHT);
    assert_eq!(err_rows.len(), 1);
    assert_eq!(
        (
            err_rows[0].name.as_str(),
            err_rows[0].words.as_str(),
            err_rows[0].colour
        ),
        (
            "Antigravity",
            "agy /usage timed out after 20 s",
            SPRING_NIGHT.red
        )
    );

    let ok = Quota {
        at: at("2026-12-05 14:30").as_second(),
        limits: vec![
            Limit {
                family: "Claude".into(),
                span: Span::FiveHours,
                left: Some(90.0),
                refill: "2026-12-05T19:00:00Z".into(),
            },
            Limit {
                family: "Claude".into(),
                span: Span::Week,
                left: Some(45.0),
                refill: "2026-12-10T07:00:00Z".into(),
            },
            Limit {
                family: "Gemini".into(),
                span: Span::FiveHours,
                left: Some(0.0),
                refill: "2026-12-05T19:00:00Z".into(),
            },
            Limit {
                family: "Gemini".into(),
                span: Span::Week,
                left: Some(72.0),
                refill: "2026-12-10T07:00:00Z".into(),
            },
        ],
        error: None,
    };
    let resets = "2026-12-10T07:00:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::system())
        .strftime("resets %a %H:%M")
        .to_string();
    let rows = UsageCard::agy_rows(true, Some(&ok), &SPRING_NIGHT);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].name, "Antigravity Claude");
    assert_eq!(
        rows[0].words,
        format!("55.0 % week used · 10 % 5h used · {resets} · read 14:30")
    );
    assert_eq!(rows[0].colour, SPRING_NIGHT.muted);
    assert_eq!(rows[1].name, "Antigravity Gemini");
    assert_eq!(
        rows[1].words,
        format!("28.0 % week used · 100 % 5h used · {resets} · read 14:30")
    );
    assert_eq!(rows[1].colour, SPRING_NIGHT.red);
}

#[test]
fn agy_rows_formats_decimal_and_whole_percent() {
    let q = Quota {
        at: at("2026-12-13 10:00").as_second(),
        limits: vec![
            Limit {
                family: "Claude".into(),
                span: Span::Week,
                left: Some(99.43),
                refill: "2026-12-20T00:00:00Z".into(),
            },
            Limit {
                family: "Gemini".into(),
                span: Span::Week,
                left: Some(99.0),
                refill: "2026-12-20T00:00:00Z".into(),
            },
        ],
        error: None,
    };
    let rows = UsageCard::agy_rows(true, Some(&q), &LIGHT);
    assert_eq!(rows.len(), 2);
    assert!(
        rows[0].words.starts_with("0.6 % week used"),
        "got {}",
        rows[0].words
    );
    assert!(
        rows[1].words.starts_with("1.0 % week used"),
        "got {}",
        rows[1].words
    );
}
