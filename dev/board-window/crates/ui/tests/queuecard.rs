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
fn queue_excludes_all_five_active_hail_mary_batch_items_and_counts() {
    use crate::common::{self, card, saved, settle, tall, texts_and_dots, WIDE};
    use prw_dev_ui::lanehead::LaneHead;
    use prw_dev_ui::reader::flight::{Flight, InFlight};
    use prw_dev_ui::reader::items::{Kind, Priority, Size};
    use prw_dev_ui::snapshot::Snapshot;
    use prw_dev_ui::Board;
    use serde_json::json;

    let mut r = saved();
    r["settings"]["lanes"]["tools"]["hail_mary"] = json!(true);
    r["usage"]["week_unit"] = json!(10.0);
    let batch: Vec<String> = ["Alpha", "Beta", "Gamma", "Delta", "Epsilon"]
        .into_iter()
        .map(String::from)
        .collect();
    let flight = Flight {
        item: "Alpha".into(),
        commit: String::new(),
        pushed: None,
        size: Some(Size::S),
        kind: Some(Kind::Bug),
        units: None,
        usual: None,
        stages: vec![],
        since: "10:00".into(),
        by: None,
        release_eta: String::new(),
        priority: Priority::High,
        check_logs: vec![],
        parts: None,
        step: None,
        earlier: String::new(),
        source: None,
        estimate: None,
        hail_mary: true,
        batch: batch.clone(),
    };
    r["flights"]["tools"] = json!(Ok::<_, String>(InFlight::Item(Box::new(flight))));
    let make = |id: &str, title: &str, priority: Priority, building: bool| QueueRow {
        id: id.into(),
        title: title.into(),
        size: Some(Size::S),
        kind: Some(Kind::Bug),
        priority,
        building,
        cost: Some(10.0),
        ..QueueRow::default()
    };
    common::queue(&mut r, "tools", |q| {
        q.rows = vec![
            make("alpha", "Alpha", Priority::High, true),
            make("beta", "Beta", Priority::High, false),
            make("gamma", "Gamma", Priority::High, false),
            make("delta", "Delta", Priority::Urgent, false),
            make("epsilon", "Epsilon", Priority::Medium, false),
            make("zeta", "Zeta", Priority::High, false),
            make("eta", "Eta", Priority::Medium, false),
        ];
    });
    let snap = Snapshot::of(&r);
    let tools_lane = snap.lane("tools").unwrap();
    let head = LaneHead::of(tools_lane, &snap);
    let fact_val = |what: &str| {
        head.facts
            .iter()
            .find(|f| f.what == what)
            .map(|f| f.value.clone())
    };
    assert_eq!(fact_val("waiting").as_deref(), Some("2"));
    assert_eq!(fact_val("urgent"), None);
    assert_eq!(fact_val("Claude week").as_deref(), Some("≈ 2\u{a0}%"));

    let mut b = Board::new(r);
    b.folded.remove("TOOLS");
    let mut h = common::drawn_from(b, WIDE);
    tall(&mut h);
    settle(&mut h);
    let queue_frame = card(&h, "TOOLS QUEUE").frame;
    let queue_texts: Vec<String> = texts_and_dots(&h)
        .0
        .into_iter()
        .filter(|t| queue_frame.contains_rect(t.rect))
        .map(|t| t.words)
        .collect();
    for title in &batch {
        assert!(
            !queue_texts.iter().any(|w| w == title),
            "batched item {title} must not appear in Queue: {queue_texts:?}"
        );
    }
    assert!(
        !queue_texts.iter().any(|w| w == "In batch"),
        "dead In batch pill must not appear: {queue_texts:?}"
    );
    assert!(queue_texts.iter().any(|w| w == "Zeta"));
    assert!(queue_texts.iter().any(|w| w == "Eta"));
    assert!(
        queue_texts.iter().any(|w| w == "2") && queue_texts.iter().any(|w| w == "waiting"),
        "Queue header must show 2 waiting: {queue_texts:?}"
    );
    assert!(
        queue_texts.iter().any(|w| w == "1") && queue_texts.iter().any(|w| w == "high"),
        "Queue header must show 1 high: {queue_texts:?}"
    );
    assert!(
        !queue_texts.iter().any(|w| w == "urgent"),
        "batched urgent item must not inflate Queue header: {queue_texts:?}"
    );
}
