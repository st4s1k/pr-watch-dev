use prw_dev_ui::queuecard::QueueCard;
use prw_dev_ui::reader::queue::QueueRow;

#[test]
fn the_builds_mark_skips_a_row_that_needs_a_picture() {
    let held = QueueRow {
        id: "a".into(),
        picture: vec!["~/.pr-watch-dev/mockups/a.png".into()],
        ..QueueRow::default()
    };
    let plain = QueueRow {
        id: "b".into(),
        ..QueueRow::default()
    };
    assert_eq!(QueueCard::gate_row(&[&held, &plain]), Some(1));
}

#[test]
fn yes_is_an_action_only_when_a_row_is_drawn() {
    let plain = QueueRow {
        id: "a".into(),
        ..QueueRow::default()
    };
    let held = QueueRow {
        id: "b".into(),
        picture: vec!["~/.pr-watch-dev/mockups/b.png".into()],
        ..QueueRow::default()
    };
    let drawn = QueueRow {
        id: "c".into(),
        picture: vec!["~/.pr-watch-dev/mockups/c.png".into()],
        drawn: true,
        ..QueueRow::default()
    };
    assert_eq!(QueueCard::actions(&[plain.clone(), held]), []);
    assert_eq!(QueueCard::actions(&[plain, drawn]).len(), 1);
}

#[test]
fn missing_path_line_drops_once_file_exists_on_disk() {
    std::env::remove_var("PR_WATCH_DEV_HOME");
    let home = std::env::temp_dir().join(format!("prw-queuecard-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let drawn_path = "~/.pr-watch-dev/mockups/card/drawn.png";
    let absent_path = "~/.pr-watch-dev/mockups/card/absent.png";
    let file = home.join(".pr-watch-dev/mockups/card/drawn.png");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"png").unwrap();

    let row = QueueRow {
        id: "card".into(),
        picture: vec![drawn_path.into(), absent_path.into()],
        drawn: false,
        ..QueueRow::default()
    };
    let lines = QueueCard::queued(&row, &home);
    let _ = std::fs::remove_dir_all(&home);
    assert!(!lines.iter().any(|l| l.contains(drawn_path)));
    assert!(lines
        .iter()
        .any(|l| l == &format!("Missing: {absent_path}.")));
}

#[test]
fn queue_marks_batched_items_with_in_batch_pill() {
    use crate::common::{self, card, saved, settle, tall, texts_and_dots, WIDE};
    use prw_dev_ui::reader::flight::{Flight, InFlight};
    use prw_dev_ui::reader::items::{Kind, Priority, Size};
    use prw_dev_ui::Board;
    use serde_json::json;

    let mut r = saved();
    r["settings"]["lanes"]["tools"]["hail_mary"] = json!(true);
    let flight = Flight {
        item: "Alpha".into(),
        commit: String::new(),
        pushed: None,
        size: Some(Size::M),
        kind: Some(Kind::Feature),
        units: None,
        usual: None,
        stages: vec![],
        since: "10:00".into(),
        by: None,
        release_eta: String::new(),
        priority: Priority::Medium,
        check_logs: vec![],
        parts: None,
        step: None,
        earlier: String::new(),
        source: None,
        estimate: None,
        hail_mary: true,
        batch: vec!["Alpha".into(), "Beta".into(), "Gamma".into()],
    };
    r["flights"]["tools"] = json!(Ok::<_, String>(InFlight::Item(Box::new(flight))));
    common::queue(&mut r, "tools", |q| {
        q.rows = vec![
            QueueRow {
                id: "beta".into(),
                title: "Beta".into(),
                size: Some(Size::S),
                kind: Some(Kind::Bug),
                ..QueueRow::default()
            },
            QueueRow {
                id: "gamma".into(),
                title: "Gamma".into(),
                size: Some(Size::S),
                kind: Some(Kind::Bug),
                ..QueueRow::default()
            },
            QueueRow {
                id: "delta".into(),
                title: "Delta".into(),
                size: Some(Size::S),
                kind: Some(Kind::Bug),
                ..QueueRow::default()
            },
        ];
    });
    let mut b = Board::new(r);
    b.folded.remove("TOOLS");
    let mut h = common::drawn_from(b, WIDE);
    tall(&mut h);
    settle(&mut h);
    let queue_frame = card(&h, "TOOLS QUEUE").frame;
    let texts = texts_and_dots(&h).0;
    let in_batch_pills = texts
        .iter()
        .filter(|t| t.words == "In batch" && queue_frame.contains_rect(t.rect))
        .count();
    assert_eq!(
        in_batch_pills, 2,
        "Beta and Gamma should show In batch pills"
    );
}
