mod partfiles;
mod pictures;

use crate::common::{at, Tools};
use jiff::tz::TimeZone;
use jiff::SignedDuration;
use serde_json::json;
use std::fs;

fn hours_ago(hours: i64) -> String {
    (at("2026-10-30 12:00") - SignedDuration::from_hours(hours))
        .to_zoned(TimeZone::system())
        .strftime("%Y-%m-%d %H:%M")
        .to_string()
}

#[test]
fn a_park_ends_the_running_session_for_that_item_only() {
    let t = Tools::new("park-ends-session");
    t.file("sessions/20261124-010000-build.txt.pid", "101\n");
    t.file(
        "sessions/20261124-010000-build.txt.item",
        "app\nParked item.\n",
    );
    t.file("sessions/20261124-010001-build.txt.pid", "102\n");
    t.file(
        "sessions/20261124-010001-build.txt.item",
        "app\nParked item\n",
    );
    t.file("sessions/20261124-010002-build.txt.pid", "103\n");
    t.file(
        "sessions/20261124-010002-build.txt.item",
        "bugs\nParked item.\n",
    );
    t.file("sessions/20261124-010003-build.txt.pid", "104\n");
    t.file(
        "sessions/20261124-010003-build.txt.item",
        "app\nOther item.\n",
    );
    t.file("sessions/20261124-010004-build.txt.pid", "105\n");
    let pids =
        prw_dev::queue::Queue::at(t.path()).parked_session_pids("app", "Parked item", |_, pid| {
            [101, 103, 104, 105].contains(&pid)
        });
    assert_eq!(pids, vec![101]);
}

#[test]
fn a_real_park_ends_its_running_session_and_leaves_another_item_s() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Command, Stdio};
    let t = Tools::new("park-kills-session");
    t.item(
        "app",
        "oak",
        json!({"title": "The oak table", "queued": hours_ago(1)}),
    );
    t.item(
        "app",
        "elm",
        json!({"title": "The elm chair", "queued": hours_ago(1)}),
    );
    let script = t.path().join("claude");
    fs::write(&script, "#!/bin/sh\nread line\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let session = |name: &str, title: &str| -> Child {
        let child = Command::new("/bin/sh")
            .arg(&script)
            .args(["-p", name])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        t.file(
            &format!("sessions/{name}.txt.pid"),
            &format!("{}\n", child.id()),
        );
        t.file(
            &format!("sessions/{name}.txt.item"),
            &format!("app\n{title}\n"),
        );
        child
    };
    let (mut oak, mut elm) = (
        session("oak", "The oak table"),
        session("elm", "The elm chair"),
    );
    std::thread::sleep(std::time::Duration::from_millis(300));
    prw_dev::queue::Queue::at(t.path())
        .park("app", "oak", "the maintainer parked it")
        .unwrap();
    let ended = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        oak.try_wait().unwrap().is_some()
    });
    let other_runs = elm.try_wait().unwrap().is_none();
    let _ = (oak.kill(), elm.kill(), oak.wait(), elm.wait());
    assert!(ended, "the parked item's session got no end");
    assert!(other_runs, "another item's session was ended too");
}

#[test]
fn a_park_removes_the_items_part_files() {
    let t = Tools::new("park-part-files");
    t.item(
        "app",
        "oak",
        json!({"title": "The oak table", "queued": hours_ago(1)}),
    );
    for file in [
        "app-the-oak-table.part-1.item",
        "app-the-oak-table.part-2.item",
        "app-the-elm-chair.part-1.item",
        "app-the-oak-table.item",
    ] {
        t.file(&format!("state/items/{file}"), "text\n");
    }
    prw_dev::queue::Queue::at(t.path())
        .park("app", "oak", "the maintainer parked it")
        .unwrap();
    let left = |file: &str| t.path().join("state/items").join(file).exists();
    assert!(
        !left("app-the-oak-table.part-1.item") && !left("app-the-oak-table.part-2.item"),
        "the item's part files stay"
    );
    assert!(
        left("app-the-elm-chair.part-1.item") && left("app-the-oak-table.item"),
        "another item's file or the plain one went"
    );
}

#[test]
fn an_item_file_is_written_whole_past_a_stale_folder_at_the_old_temp_name() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("queue-stale-temp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("a.json.tmp")).unwrap();
    let file = dir.join("a.json");
    assert!(
        prw_dev::queue::pairs::Pairs::write_whole(&file, "x\n").is_ok(),
        "the write must not use the fixed name a.json.tmp"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "x\n");
    let _ = fs::remove_dir_all(&dir);
}
