use prw_dev_reader::reader::partsrow::PartsRow;
use prw_dev_reader::reader::queue::{excluded_for_lane, matches_in_flight, QueueRow};
use prw_dev_reader::reader::runner::{Runner, State};
use prw_dev_reader::reader::shipping::{Ship, StageState};
use prw_dev_reader::Error;

fn row(id: &str, after: &[&str]) -> QueueRow {
    QueueRow {
        id: id.into(),
        after: after.iter().map(std::string::ToString::to_string).collect(),
        ..QueueRow::default()
    }
}

#[test]
fn a_row_that_waits_sits_right_after_the_item_it_needs() {
    let (a, b, c) = (row("a", &["c"]), row("b", &[]), row("c", &[]));
    let order: Vec<&str> = QueueRow::by_needs(vec![&a, &b, &c])
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(order, ["b", "c", "a"]);
    let next = QueueRow::by_needs(vec![&a, &b, &c]);
    assert_eq!(a.after_note(&next), "after c");
    assert_eq!(b.after_note(&next), "", "no need, no note");
    let looped = (row("x", &["y"]), row("y", &["x"]));
    assert_eq!(
        QueueRow::by_needs(vec![&looped.0, &looped.1]).len(),
        2,
        "a loop of needs: as it stood"
    );
}

#[test]
fn a_claim_costs_the_estimate_left_for_the_parts_after_the_running_one() {
    let at = |building: bool, parts: Option<(u32, u32)>| QueueRow {
        building,
        cost: Some(3.0),
        parts: parts.map(|(part, total)| PartsRow {
            part,
            total: Some(total),
            ..PartsRow::default()
        }),
        ..QueueRow::default()
    };
    assert_eq!(at(false, None).claim_cost(), 3.0);
    assert_eq!(at(true, None).claim_cost(), 3.0);
    assert_eq!(at(false, Some((4, 6))).claim_cost(), 3.0);
    assert!((at(true, Some((13, 15))).claim_cost() - 0.4).abs() < 1e-9);
}

fn picture_row(drawn: bool, no_agent: bool) -> QueueRow {
    QueueRow {
        picture: vec!["sheet".into()],
        drawn,
        no_agent,
        ..QueueRow::default()
    }
}

#[test]
fn a_row_whose_picture_is_drawn_waits_for_the_yes() {
    assert_eq!(
        picture_row(true, true).picture_words(),
        "picture drawn, waits for your Yes"
    );
}

#[test]
fn a_row_whose_picture_is_missing_says_it_needs_one() {
    assert_eq!(
        picture_row(false, true).picture_words(),
        "needs a picture, start the mockup agent"
    );
    assert_eq!(picture_row(false, false).picture_words(), "needs a picture");
    assert_eq!(QueueRow::default().picture_words(), "");
}

#[test]
fn shipping_workers_are_excluded_from_queue_and_waiting_count() {
    let shipping = |title: &str| Runner {
        running: true,
        state: State::Shipping,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: None,
        ship: Some(Ship::begun(
            "abc1234".into(),
            title.into(),
            StageState::Running,
        )),
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let runners: Vec<(&'static str, Result<Runner, Error>)> = vec![
        (
            "bugs",
            Ok(shipping("First bug title (from its parked build def5678)")),
        ),
        ("bugs2", Ok(shipping("Second bug title shortened"))),
        ("bugs3", Ok(shipping("Third bug title full"))),
    ];
    let excluded = excluded_for_lane("bugs", &runners);
    let queued = [
        "First bug title",
        "Second bug title shortened in commit subject",
        "Third bug title full",
    ];
    let remaining: Vec<&&str> = queued
        .iter()
        .filter(|item| !excluded.iter().any(|t| matches_in_flight(t, item)))
        .collect();
    assert_eq!(remaining, Vec::<&&str>::new());
}

#[test]
fn excluded_for_lane_covers_all_five_lanes_and_extra_workers() {
    use prw_dev_reader::reader::building::{Building, Session};
    use prw_dev_reader::reader::sessions::Cost;
    let building = |title: &str| Runner {
        running: true,
        state: State::Building,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: Some(Building {
            item: title.into(),
            minutes: 2,
            seconds: 120,
            ran: 2,
            stage: Session::Build,
            label: "build".into(),
            pid: "1".into(),
            cost: Ok(Cost::Units(0.1)),
            note: String::new(),
        }),
        ship: None,
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let shipping = |title: &str| Runner {
        running: true,
        state: State::Shipping,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: None,
        ship: Some(Ship::begun(
            "abc1234".into(),
            title.into(),
            StageState::Running,
        )),
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let runners: Vec<(&'static str, Result<Runner, Error>)> = vec![
        ("queue", Ok(shipping("App ship one"))),
        ("queue2", Ok(building("App build two"))),
        ("bugs", Ok(shipping("Bug ship one"))),
        ("bugs2", Ok(building("Bug build two"))),
        ("testfix", Ok(shipping("Test ship one"))),
        ("testfix2", Ok(building("Test build two"))),
        ("refactor", Ok(shipping("Refactor ship one"))),
        ("refactor2", Ok(building("Refactor build two"))),
        ("tools", Ok(building("Tools build one"))),
        ("tools2", Ok(building("Tools build two"))),
        ("tools3", Ok(shipping("Tools ship three"))),
    ];
    for (lane, want) in [
        ("queue", vec!["App build two", "App ship one"]),
        ("bugs", vec!["Bug build two", "Bug ship one"]),
        ("testfix", vec!["Test build two", "Test ship one"]),
        ("refactor", vec!["Refactor build two", "Refactor ship one"]),
        (
            "tools",
            vec!["Tools build two", "Tools ship three", "Tools build one"],
        ),
    ] {
        let got = excluded_for_lane(lane, &runners);
        for title in want {
            assert!(got.contains(&title), "{lane} missing {title} in {got:?}");
        }
    }
}

#[test]
fn non_tools_lanes_exclude_workers_shipping_and_claims_from_queue_rows() {
    use crate::common::{at, Tools};
    use prw_dev_reader::reader::building::{Building, Session};
    use prw_dev_reader::reader::itemcosts::Costs;
    use prw_dev_reader::reader::queue::{self, Prices};
    use prw_dev_reader::reader::sessions::Cost;
    use prw_dev_reader::reader::Kept;
    use serde_json::json;

    let t = Tools::new("non-tools-multi-workers-queue");
    for (folder, prefix) in [
        ("app", "App"),
        ("bugs", "Bug"),
        ("tests", "Test"),
        ("refactor", "Refactor"),
    ] {
        for n in 1..=6 {
            t.item(
                folder,
                &format!("item-{n}"),
                json!({"title": format!("{prefix} item {n}."), "size": "S", "kind": "bug"}),
            );
        }
    }
    t.file(
        "state/shipping-bugs.json",
        r#"{"titles":["Bug item 4."],"sha":"1111111","behind":{"titles":["Bug item 5."],"sha":"2222222"}}"#,
    );
    t.file(
        "state/workers-queue.json",
        r#"{"2":["App item 4. · App item 5."],"3":["App item 6."]}"#,
    );
    let building = |title: &str| Runner {
        running: true,
        state: State::Building,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: Some(Building {
            item: title.into(),
            minutes: 2,
            seconds: 120,
            ran: 2,
            stage: Session::Build,
            label: "build".into(),
            pid: "1".into(),
            cost: Ok(Cost::Units(0.1)),
            note: String::new(),
        }),
        ship: None,
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let shipping = |title: &str| Runner {
        running: true,
        state: State::Shipping,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: None,
        ship: Some(Ship::begun(
            "abc1234".into(),
            title.into(),
            StageState::Running,
        )),
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let stopped = Runner {
        running: false,
        state: State::Off,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: None,
        ship: None,
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let runners: Vec<(&'static str, Result<Runner, Error>)> = vec![
        ("queue", Ok(building("App item 1."))),
        ("queue2", Ok(building("App item 2."))),
        ("queue3", Ok(stopped)),
        ("bugs", Ok(building("Bug item 1."))),
        ("bugs2", Ok(shipping("Bug item 2."))),
        ("bugs3", Ok(building("Bug item 3."))),
        ("testfix", Ok(shipping("Test item 1."))),
        ("testfix2", Ok(building("Test item 2."))),
        ("refactor", Ok(building("Refactor item 1."))),
        ("refactor2", Ok(shipping("Refactor item 2."))),
    ];
    let prices = Prices {
        built: &[],
        items: &Costs::default(),
        usual: &[],
        unit: None,
        tools_ran: None,
        tools_spent: None,
        settings: None,
        log: &[],
    };
    let all = queue::read(
        &mut Kept::default(),
        t.path(),
        &runners,
        &[],
        &prices,
        at("2026-10-30 12:00"),
    );
    let waiting = |key: &str| -> Vec<String> {
        all.iter()
            .find(|(k, _)| *k == key)
            .unwrap()
            .1
            .rows
            .iter()
            .filter(|r| !r.building)
            .map(|r| r.title.clone())
            .collect()
    };
    let building_titles = |key: &str| -> Vec<String> {
        all.iter()
            .find(|(k, _)| *k == key)
            .unwrap()
            .1
            .rows
            .iter()
            .filter(|r| r.building)
            .map(|r| r.title.clone())
            .collect()
    };
    assert_eq!(building_titles("queue"), vec!["App item 1"]);
    assert_eq!(waiting("queue"), vec!["App item 3", "App item 6"]);
    assert_eq!(building_titles("bugs"), vec!["Bug item 1"]);
    assert_eq!(waiting("bugs"), vec!["Bug item 6"]);
    assert_eq!(building_titles("testfix"), Vec::<String>::new());
    assert_eq!(
        waiting("testfix"),
        vec!["Test item 3", "Test item 4", "Test item 5", "Test item 6"]
    );
    assert_eq!(building_titles("refactor"), vec!["Refactor item 1"]);
    assert_eq!(
        waiting("refactor"),
        vec![
            "Refactor item 3",
            "Refactor item 4",
            "Refactor item 5",
            "Refactor item 6",
        ]
    );
    let counts = |key: &str| {
        let l = &all.iter().find(|(k, _)| *k == key).unwrap().1;
        (l.rows.len(), l.excluded)
    };
    assert_eq!(counts("queue"), (3, 3));
    assert_eq!(counts("bugs"), (2, 4));
    assert_eq!(counts("testfix"), (4, 2));
    assert_eq!(counts("refactor"), (5, 1));
}

#[test]
fn hail_mary_batch_excludes_all_five_items_from_waiting_queue_rows() {
    use crate::common::{at, Tools};
    use prw_dev_reader::reader::building::{Building, Session};
    use prw_dev_reader::reader::flight::By;
    use prw_dev_reader::reader::itemcosts::Costs;
    use prw_dev_reader::reader::queue::{self, Prices};
    use prw_dev_reader::reader::sessions::Cost;
    use prw_dev_reader::reader::stages::StageName;
    use prw_dev_reader::reader::tools::Record;
    use prw_dev_reader::reader::Kept;
    use prw_dev_reader::standing::{Stage as StandingStage, Standing};
    use serde_json::json;
    use std::collections::BTreeMap;

    let t = Tools::new("hail-mary-batch-queue");
    for n in 1..=7 {
        t.item(
            "tools",
            &format!("tool-{n}"),
            json!({"title": format!("Tool item {n}."), "size": "S", "kind": "bug", "priority": "high"}),
        );
        t.item(
            "bugs",
            &format!("bug-{n}"),
            json!({"title": format!("Bug item {n}."), "size": "S", "kind": "bug", "priority": "high"}),
        );
    }

    let tools_batch: Vec<String> = (1..=5).map(|n| format!("Tool item {n}")).collect();
    let tools_records = vec![(
        1,
        Ok(Some(Record {
            item: "Tool item 1".into(),
            size: None,
            kind: None,
            by: By::Runner,
            stage: StageName::Build,
            since: None,
            note: String::new(),
            at: BTreeMap::new(),
            held: BTreeMap::new(),
            failed: None,
            branch: "tools/tool-1".into(),
            hail_mary: true,
            batch: tools_batch,
            grooming: false,
        })),
    )];

    let mut bugs_standing = Standing::new("bugs", "bugs", StandingStage::Build, 100);
    bugs_standing.item = "Bug item 1".into();
    bugs_standing.hail_mary = true;
    bugs_standing.batch = (1..=5).map(|n| format!("Bug item {n}")).collect();
    t.file(
        "state/standing-bugs.json",
        &serde_json::to_string(&bugs_standing).unwrap(),
    );

    let bugs_runner = Runner {
        running: true,
        state: State::Building,
        paused: None,
        stopped: None,
        bugs_wait: 0,
        building: Some(Building {
            item: "Bug item 1.".into(),
            minutes: 2,
            seconds: 120,
            ran: 2,
            stage: Session::Build,
            label: "build".into(),
            pid: "1".into(),
            cost: Ok(Cost::Units(0.1)),
            note: String::new(),
        }),
        ship: None,
        mac_held: String::new(),
        wait_for: String::new(),
        release_suite: false,
    };
    let runners: Vec<(&'static str, Result<Runner, Error>)> = vec![("bugs", Ok(bugs_runner))];
    let prices = Prices {
        built: &[],
        items: &Costs::default(),
        usual: &[],
        unit: None,
        tools_ran: None,
        tools_spent: None,
        settings: None,
        log: &[],
    };
    let all = queue::read(
        &mut Kept::default(),
        t.path(),
        &runners,
        &tools_records,
        &prices,
        at("2026-10-30 12:00"),
    );

    let waiting = |key: &str| -> Vec<String> {
        all.iter()
            .find(|(k, _)| *k == key)
            .unwrap()
            .1
            .rows
            .iter()
            .filter(|r| !r.building)
            .map(|r| r.title.clone())
            .collect()
    };
    let excluded = |key: &str| all.iter().find(|(k, _)| *k == key).unwrap().1.excluded;

    assert_eq!(waiting("tools"), vec!["Tool item 6", "Tool item 7"]);
    assert_eq!(excluded("tools"), 4);
    assert_eq!(waiting("bugs"), vec!["Bug item 6", "Bug item 7"]);
    assert_eq!(excluded("bugs"), 4);
}

#[test]
fn is_blocked_distinguishes_active_queued_chains_from_parked_missing_or_picture_waits() {
    let chained = QueueRow {
        id: "b".into(),
        after: vec!["a".into()],
        waits: "waits for Title of a.".into(),
        ..QueueRow::default()
    };
    assert!(chained.held());
    assert!(!chained.is_blocked());

    let missing = QueueRow {
        id: "c".into(),
        after: vec!["gone".into()],
        after_blocked: vec!["gone".into()],
        waits: "waits for gone: not in the queue".into(),
        ..QueueRow::default()
    };
    assert!(missing.is_blocked());

    let parked = QueueRow {
        id: "d".into(),
        after: vec!["p".into()],
        after_parked: vec!["p".into()],
        waits: "waits for Title of p. (parked)".into(),
        ..QueueRow::default()
    };
    assert!(parked.is_blocked());

    let pic = QueueRow {
        id: "e".into(),
        picture: vec!["shot.png".into()],
        ..QueueRow::default()
    };
    assert!(pic.is_blocked());
}
