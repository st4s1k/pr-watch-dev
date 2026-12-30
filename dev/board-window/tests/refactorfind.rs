use crate::queueworld::{files, ready};
use prw_dev::cmds::queueadd::add_job;
use prw_dev::cmds::refactorfind::{
    counted_files, find_item, finder_pass, finder_pass_now, functions_of, lints_of, read_answer,
    repaired_of, start, unused_of, worst_crates, worst_first, FinderWorld, Kind, Measure,
    RefactorAudit, SilentDrops, CLIPPY_ARGS, MOST_ITEMS,
};
use prw_dev::control::SessionHost;
use prw_dev::reader::jobclock::{DAY, WEEK};
use prw_dev::session::End;
use prw_dev::watchdog::daily::FINDER;
use std::cell::RefCell;
use std::fs;
use std::path::Path;

struct Made {
    queued: usize,
    queued_tools: usize,
    measures: Option<Vec<Measure>>,
    added: Vec<(String, String, String)>,
    said: Vec<String>,
    refuse: usize,
    unread: Vec<String>,
    seconds: i64,
    last_read: i64,
    last_diff_read: i64,
    recent_diff: String,
    reply: Option<String>,
    sessions: usize,
    prompts: Vec<String>,
    paused: bool,
    stamped: Option<i64>,
    diff_stamped: Option<i64>,
    needs_let_underscore_lint: bool,
}

fn made(queued: usize, measures: Option<Vec<Measure>>) -> Made {
    Made {
        queued,
        queued_tools: queued,
        measures,
        added: vec![],
        said: vec![],
        refuse: 0,
        unread: vec![],
        seconds: 1_000_000,
        last_read: 1_000_000,
        last_diff_read: 1_000_000,
        recent_diff: String::new(),
        reply: None,
        sessions: 0,
        prompts: vec![],
        paused: false,
        stamped: None,
        diff_stamped: None,
        needs_let_underscore_lint: false,
    }
}

fn measure(kind: Kind, what: &str, number: u64) -> Measure {
    Measure {
        kind,
        what: what.to_string(),
        number,
    }
}

fn fixture() -> Vec<Measure> {
    vec![
        measure(Kind::Lint, "clippy::too_many_lines", 14),
        measure(Kind::File, "crates/core/src/big.rs", 1800),
        measure(Kind::Unused, "prw-unused", 0),
        measure(Kind::Function, "run_all", 210),
        measure(Kind::Lint, "clippy::must_use_candidate", 9),
    ]
}

impl FinderWorld for Made {
    fn queued(&mut self, lane: &str) -> usize {
        if lane == "tools" {
            self.queued_tools
        } else {
            self.queued
        }
    }
    fn measures(&mut self) -> Vec<Measure> {
        self.measures.take().expect("read the measures")
    }
    fn unread(&mut self) -> Vec<String> {
        self.unread.clone()
    }
    fn paused(&mut self) -> bool {
        self.paused
    }
    fn seconds(&mut self) -> i64 {
        self.seconds
    }
    fn last_read(&mut self) -> i64 {
        self.last_read
    }
    fn read_done(&mut self, at: i64) {
        (self.last_read, self.stamped) = (at, Some(at));
    }
    fn last_diff_read(&mut self) -> i64 {
        self.last_diff_read
    }
    fn diff_read_done(&mut self, at: i64) {
        (self.last_diff_read, self.diff_stamped) = (at, Some(at));
    }
    fn recent_diff(&mut self) -> String {
        self.recent_diff.clone()
    }
    fn decisions(&mut self) -> String {
        "- **The Refactor lane makes the code better and changes no behaviour**\n\
         - **New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).**\n"
            .to_string()
    }
    fn places(&mut self) -> (String, String) {
        ("dev".to_string(), "repo".to_string())
    }
    fn read(&mut self, task: &str) -> Option<String> {
        self.sessions += 1;
        self.prompts.push(task.to_string());
        self.reply.clone()
    }
    fn add(&mut self, name: &str, text: &str, lane: &str) -> (bool, String) {
        if self.refuse > 0 {
            self.refuse -= 1;
            return (false, "not queued: already queued".to_string());
        }
        self.added
            .push((name.to_string(), text.to_string(), lane.to_string()));
        (true, "refactor place 1 of 1".to_string())
    }
    fn now(&mut self) -> String {
        "2026-11-08 04:12".to_string()
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
    fn needs_let_underscore_lint(&mut self) -> bool {
        self.needs_let_underscore_lint
    }
}

#[test]
fn an_empty_lane_gets_the_first_three_measures_with_a_number() {
    let mut w = made(0, Some(fixture()));
    finder_pass(&mut w);
    assert_eq!(w.added.len(), MOST_ITEMS);
    let names: Vec<&str> = w.added.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "refactor-find-lint-clippy-too-many-lines",
            "refactor-find-file-crates-core-src-big-rs",
            "refactor-find-function-run-all"
        ]
    );
    let lint = "**Clear the clippy pedantic lint clippy::too_many_lines.** *(S · refactor)* Found by the finder pass (2026-11-08 04:12), \
                measure: lint clippy::too_many_lines, 14. It changes no behaviour: the tests pass unchanged.\nGain: 14 lints cleared; say the new number in the commit.\n\
                Follows: DECISIONS \"The Refactor lane makes the code better and changes no behaviour\"\n";
    assert_eq!(w.added[0].1, lint);
    assert!(
        w.added[1]
            .1
            .starts_with("**Split crates/core/src/big.rs.** *(S · refactor)* ")
            && w.added[1]
                .1
                .contains("Gain: 1800 lines in the biggest file go down;")
    );
    assert!(
        w.added[2]
            .1
            .starts_with("**Cut run_all into smaller functions.** ")
            && w.added[2]
                .1
                .contains("Gain: 210 lines in the biggest function go down;")
    );
    assert_eq!(
        w.said[0],
        "finder: Clear the clippy pedantic lint clippy::too_many_lines. refactor place 1 of 1"
    );
    assert_eq!(w.said.len(), 3);

    assert!(find_item(&measure(Kind::Unused, "prw-unused", 0), "2026-11-08 04:12").is_none());
    let (_, title, text) =
        find_item(&measure(Kind::Unused, "prw-unused", 4), "2026-11-08 04:12").unwrap();
    assert_eq!(title, "Remove the unused dependencies of prw-unused.");
    assert!(
        text.contains("Gain: 4 unused dependencies removed;"),
        "{text}"
    );
}

#[test]
fn a_full_lane_gets_nothing_and_reads_no_measure() {
    let mut w = made(3, None);
    finder_pass(&mut w);
    assert!(w.added.is_empty() && w.said.is_empty());
}

#[test]
fn no_measure_with_a_number_is_one_line_and_no_item() {
    let mut w = made(0, Some(vec![measure(Kind::File, "a.rs", 0)]));
    finder_pass(&mut w);
    assert_eq!(w.added, []);
    assert_eq!(
        w.said,
        ["finder: the Refactor lane holds 0 of 3 and the measures show nothing to queue"]
    );
}

#[test]
fn a_reader_that_failed_is_named_and_the_lane_is_not_called_clean() {
    let mut w = made(1, Some(vec![]));
    w.unread = vec!["cargo machete ended with 101: no such command".to_string()];
    finder_pass(&mut w);
    assert_eq!(w.said, ["finder: the Refactor lane holds 1 of 3; could not read: cargo machete ended with 101: no such command"]);
    let mut w = made(1, Some(vec![measure(Kind::File, "a.rs", 40)]));
    w.unread = vec!["clippy ran past 600 s".to_string()];
    finder_pass(&mut w);
    assert_eq!(w.added.len(), 1);
    assert!(w.said[0].contains("could not read: clippy ran past 600 s"));
}

#[test]
fn clippy_s_lints_are_counted_by_name_most_first_and_other_lines_skipped() {
    let line = |code: &str| {
        format!(
            "{{\"reason\":\"compiler-message\",\"message\":{{\"code\":{{\"code\":\"{code}\"}}}}}}"
        )
    };
    let names = [
        "clippy::a",
        "clippy::b",
        "clippy::b",
        "dead_code",
        "clippy::c",
        "clippy::d",
        "clippy::c",
        "clippy::b",
    ];
    let printed = format!(
        "    Checking prw v1.0.0\n{}\n{{\"reason\":\"build-finished\"}}\n",
        names.map(line).join("\n")
    );
    let got: Vec<(String, u64)> = lints_of(&printed)
        .into_iter()
        .map(|m| (m.what, m.number))
        .collect();
    assert_eq!(
        got,
        [
            ("clippy::b".to_string(), 3),
            ("clippy::c".to_string(), 2),
            ("clippy::a".to_string(), 1)
        ]
    );
    assert_eq!(lints_of("warning: no json here\n"), []);
}

#[test]
fn a_lane_with_2_items_gets_one_item_and_a_lane_with_3_gets_none() {
    let mut w = made(2, Some(fixture()));
    finder_pass(&mut w);
    assert_eq!(w.added.len(), 1);
    let mut w = made(3, None);
    finder_pass(&mut w);
    assert!(w.added.is_empty() && w.said.is_empty());
}

#[test]
fn a_refused_add_leaves_its_room_to_the_next_measure() {
    let more = [
        fixture(),
        vec![
            measure(Kind::File, "crates/core/src/b.rs", 900),
            measure(Kind::File, "crates/core/src/c.rs", 800),
        ],
    ]
    .concat();
    let mut w = made(0, Some(more));
    w.refuse = 1;
    finder_pass(&mut w);
    assert_eq!(w.added.len(), 3, "{:?}", w.said);
    assert_eq!(w.added[0].0, "refactor-find-file-crates-core-src-big-rs");
}

#[test]
fn a_file_in_a_tests_folder_is_not_counted() {
    let listed = "crates/a/src/big.rs\ncrates/a/tests/all.rs\ncrates/a/tests/testsuite/x.rs\ncrates/features/pr/src/read/tests/probe.rs\n";
    assert_eq!(counted_files(listed), ["crates/a/src/big.rs"]);
}

#[test]
fn a_file_whose_name_only_holds_the_word_tests_is_counted() {
    let listed = "crates/a/src/tests.rs\ncrates/a/src/latests/x.rs\n";
    assert_eq!(
        counted_files(listed),
        ["crates/a/src/tests.rs", "crates/a/src/latests/x.rs"]
    );
}

#[test]
fn long_and_complex_functions_are_read_from_clippy_s_lines() {
    let line = |code: &str, file: &str, at: u32, source: &str, text: &str| {
        format!("{{\"reason\":\"compiler-message\",\"message\":{{\"code\":{{\"code\":\"{code}\"}},\"message\":\"{text}\",\"spans\":[{{\"file_name\":\"{file}\",\"line_start\":{at},\"is_primary\":true,\"text\":[{{\"text\":\"{source}\"}}]}}]}}}}")
    };
    let printed = [
        line(
            "clippy::too_many_lines",
            "crates/a/src/x.rs",
            10,
            "pub fn big(a: u8) {",
            "this function has too many lines (210/100)",
        ),
        line(
            "clippy::too_many_lines",
            "crates/a/src/y.rs",
            5,
            "    fn medium() -> u8 {",
            "this function has too many lines (130/100)",
        ),
        line(
            "clippy::cognitive_complexity",
            "crates/a/src/z.rs",
            7,
            "fn tangled() {",
            "the function has a cognitive complexity of (40/25)",
        ),
        line(
            "clippy::too_many_lines",
            "crates/a/src/w.rs",
            3,
            "no name here",
            "this function has too many lines (120/100)",
        ),
        line(
            "clippy::pedantic",
            "crates/a/src/z.rs",
            7,
            "fn tangled() {",
            "no",
        ),
    ]
    .join("\n");
    let got: Vec<(Kind, String, u64)> = functions_of(&printed)
        .into_iter()
        .map(|m| (m.kind, m.what, m.number))
        .collect();
    assert_eq!(
        got,
        [
            (Kind::Function, "crates/a/src/x.rs::big".to_string(), 210),
            (Kind::Function, "crates/a/src/y.rs::medium".to_string(), 130),
            (Kind::Function, "crates/a/src/w.rs:3".to_string(), 120),
            (Kind::Complex, "crates/a/src/z.rs::tangled".to_string(), 40)
        ]
    );
    assert!(lints_of(&printed)
        .iter()
        .all(|m| m.what != "clippy::too_many_lines" && m.what != "clippy::cognitive_complexity"));
    let moved = line(
        "clippy::too_many_lines",
        "crates/a/src/x.rs",
        14,
        "pub fn big(a: u8) {",
        "this function has too many lines (210/100)",
    );
    assert_eq!(functions_of(&moved)[0].what, "crates/a/src/x.rs::big");
}

#[test]
fn unused_dependencies_are_counted_by_crate() {
    let printed = "Analyzing dependencies of crates in this directory...\ncargo-machete found the following unused dependencies in this directory:\n\
                   prw -- ./crates/prw/Cargo.toml:\n\tserde\n\tregex\ncore -- ./crates/core/Cargo.toml:\n\tlibc\nDone!\n";
    let got: Vec<(Kind, String, u64)> = unused_of(printed)
        .into_iter()
        .map(|m| (m.kind, m.what, m.number))
        .collect();
    assert_eq!(
        got,
        [
            (Kind::Unused, "prw".to_string(), 2),
            (Kind::Unused, "core".to_string(), 1)
        ]
    );
    assert_eq!(unused_of("didn't find any unused dependencies\n"), []);
}

#[test]
fn the_measures_take_turns_by_kind() {
    let got = worst_first(vec![
        vec![
            measure(Kind::Function, "f1", 3),
            measure(Kind::Function, "f2", 2),
        ],
        vec![],
        vec![measure(Kind::Complex, "s1", 1)],
        vec![
            measure(Kind::Unused, "t1", 4),
            measure(Kind::Unused, "t2", 3),
            measure(Kind::Unused, "t3", 2),
        ],
    ]);
    let names: Vec<&str> = got.iter().map(|m| m.what.as_str()).collect();
    assert_eq!(names, ["f1", "s1", "t1", "f2", "t2", "t3"]);
}

fn block(lane: &str, name: &str, gain: &str) -> String {
    format!(
        "ITEM {lane} {name}\n**Cut {name}.** *(S · refactor)* In crates/core/src/big.rs:10.\nGain: {gain}\n\
         Follows: DECISIONS \"The Refactor lane makes the code better and changes no behaviour\"\nEND ITEM\n"
    )
}

fn from_read(w: &Made) -> Vec<&(String, String, String)> {
    w.added
        .iter()
        .filter(|a| !a.0.starts_with("refactor-find-"))
        .collect()
}

#[test]
fn a_second_pass_inside_one_week_starts_no_session() {
    let mut w = made(0, Some(fixture()));
    w.last_read = 0;
    w.reply = Some(block("refactor", "split-big", "40 lines cut"));
    finder_pass(&mut w);
    assert_eq!((w.sessions, w.stamped), (1, Some(w.seconds)));
    assert_eq!(from_read(&w).len(), 1);
    assert!(
        w.said
            .iter()
            .any(|s| s.starts_with("finder: the model read of core starts")),
        "{:?}",
        w.said
    );
    let stamped = w.seconds;
    w.measures = Some(fixture());
    w.seconds = stamped + WEEK - DAY;
    finder_pass(&mut w);
    assert_eq!(w.sessions, 1);
    w.measures = Some(fixture());
    w.seconds = stamped + WEEK;
    finder_pass(&mut w);
    assert_eq!(w.sessions, 2);

    let mut w = made(0, Some(fixture()));
    w.last_read = 0;
    finder_pass(&mut w);
    assert_eq!((w.sessions, w.stamped), (1, None));
    assert!(w
        .said
        .iter()
        .any(|s| s == "finder: the model read was cut; the next pass tries again"));
}

#[test]
fn an_item_without_gain_or_file_line_is_not_queued() {
    let mut w = made(0, Some(fixture()));
    w.last_read = 0;
    w.reply = Some(format!(
        "ITEM refactor vague\n**Cut vague.** *(S · refactor)* No location given.\nGain: fewer lines\n\
         Follows: DECISIONS \"The Refactor lane makes the code better and changes no behaviour\"\nEND ITEM\n{}",
        block("refactor", "sharp", "40 lines cut")
    ));
    finder_pass(&mut w);
    let read = from_read(&w);
    assert_eq!(read.len(), 1);
    assert_eq!(
        (read[0].0.as_str(), read[0].2.as_str()),
        ("sharp", "refactor")
    );
    assert!(
        w.said
            .iter()
            .any(|s| s == "finder: vague not queued: no gain as a number or file:line evidence"),
        "{:?}",
        w.said
    );
    w.last_read = 0;
    w.measures = Some(fixture());
    w.reply = Some(
        "ITEM refactor no-rule\n**Cut it.** *(S · refactor)*\nGain: 3 lines\nEND ITEM\n"
            .to_string(),
    );
    finder_pass(&mut w);
    assert!(w
        .said
        .iter()
        .any(|s| s == "finder: no-rule not queued: no DECISIONS line"));
    w.last_read = 0;
    w.measures = Some(fixture());
    w.reply = Some("ITEM refactor made-up\n**Cut it.** *(S · refactor)*\nGain: 3 lines\nFollows: DECISIONS \"A rule nobody wrote\"\nEND ITEM\n".to_string());
    finder_pass(&mut w);
    assert!(
        w.said
            .iter()
            .any(|s| s == "finder: made-up not queued: DECISIONS has no such entry"),
        "{:?}",
        w.said
    );
}

#[test]
fn bugs_refactor_and_tools_findings_route_to_their_lanes_and_unknown_lanes_are_refused() {
    let mut w = made(0, Some(fixture()));
    w.last_read = 0;
    w.reply = Some(
        "ITEM app elsewhere\n**Wrong lane.** *(S · bug)* In crates/core/src/big.rs:10.\nEND ITEM\n\
         ITEM bugs dropped-err\n**Stop dropping store read error.** *(S · bug)* In crates/core/src/big.rs:42.\nEND ITEM\n\
         ITEM tools dev-crutch\n**Remove caller workaround in finder.** *(M · bug)* In dev/board-window/src/cmds/refactorfind.rs:90.\nEND ITEM\n\
         ITEM refactor rewrite-mod\n**Rewrite tangled state module.** *(L · refactor)* In crates/core/src/state.rs:12.\n\
         Follows: DECISIONS \"New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).\"\nEND ITEM\n\
         ITEM bugs fourth-capped\n**Capped fourth item.** *(S · bug)* In crates/core/src/big.rs:99.\nEND ITEM\n"
            .to_string(),
    );
    finder_pass(&mut w);
    let read = from_read(&w);
    let routed: Vec<(&str, &str)> = read.iter().map(|a| (a.0.as_str(), a.2.as_str())).collect();
    assert_eq!(
        routed,
        [
            ("dropped-err", "bugs"),
            ("dev-crutch", "tools"),
            ("rewrite-mod", "refactor"),
        ]
    );
    assert!(
        w.said
            .iter()
            .any(|s| s == "finder: elsewhere not queued: lane app"),
        "{:?}",
        w.said
    );

    let mut w = made(0, Some(fixture()));
    w.last_read = 0;
    w.reply = Some(
        "ITEM bugs has-follows\n**Bug with follows.** *(S · bug)* In crates/core/src/big.rs:10.\n\
         Follows: DECISIONS \"The Refactor lane makes the code better and changes no behaviour\"\nEND ITEM\n\
         ITEM tools dev-rewrite\n**Rewrite finder helper cleanly.** *(L · refactor)* In dev/board-window/src/cmds/refactorfind.rs:20.\n\
         Follows: DECISIONS \"New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).\"\nEND ITEM\n"
            .to_string(),
    );
    finder_pass(&mut w);
    let read = from_read(&w);
    assert_eq!(read.len(), 1);
    assert_eq!(
        (read[0].0.as_str(), read[0].2.as_str()),
        ("dev-rewrite", "tools")
    );
    assert!(
        w.said
            .iter()
            .any(|s| s == "finder: has-follows not queued: bug item takes no DECISIONS line"),
        "{:?}",
        w.said
    );
}

#[test]
fn the_worst_crates_are_the_ones_the_measures_name_most() {
    let all = vec![
        measure(Kind::File, "crates/a/src/x.rs", 100),
        measure(Kind::Function, "crates/b/src/y.rs::f", 20),
        measure(Kind::Function, "crates/a/src/z.rs::g", 10),
        measure(Kind::Unused, "prw-c", 5),
        measure(Kind::Unused, "prw-d", 0),
        measure(Kind::Lint, "clippy::pedantic", 30),
        measure(Kind::Complex, "crates/c/src/w.rs::h", 7),
        measure(Kind::Unused, "prw-b", 1),
    ];
    let worst = worst_crates(&all);
    let names: Vec<&str> = worst.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(worst[0].1.len(), 2);
    let deep = measure(
        Kind::Function,
        "crates/features/ticketboard/src/subtask.rs::read",
        90,
    );
    assert_eq!(worst_crates(&[deep])[0].0, "ticketboard");
}

#[test]
fn a_read_gives_the_answer_files_text_and_a_cut_one_gives_none() {
    let dir = std::env::temp_dir().join(format!("finder-read-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("answer.md");
    std::fs::write(&file, "ITEM refactor x\nEND ITEM\n").unwrap();
    let end = End {
        result: "READY finder".to_string(),
        answer: file.display().to_string(),
        ..End::default()
    };
    assert_eq!(
        read_answer(&end).as_deref(),
        Some("ITEM refactor x\nEND ITEM\n")
    );
    for cut in [
        End {
            cutoff: prw_dev::session::end::Cutoff {
                credit: true,
                ..Default::default()
            },
            ..end.clone()
        },
        End {
            stopped: true,
            ..end.clone()
        },
        End {
            limited: true,
            ..end.clone()
        },
        End {
            answer: String::new(),
            ..end.clone()
        },
        End {
            result: String::new(),
            ..end.clone()
        },
        End {
            result: "FAILED finder · timed out".to_string(),
            ..end.clone()
        },
        End {
            result: "READY".to_string(),
            ..end.clone()
        },
    ] {
        assert_eq!(read_answer(&cut), None, "{cut:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_pause_pressed_during_the_measures_holds_the_read() {
    let mut w = made(0, Some(fixture()));
    w.last_read = 0;
    w.paused = true;
    w.reply = Some(block("refactor", "split-big", "40 lines cut"));
    finder_pass(&mut w);
    assert_eq!((w.sessions, w.stamped), (0, None));
    assert_eq!(w.added.len(), MOST_ITEMS);
}

#[test]
fn an_unwrap_the_gate_allows_under_a_tests_folder_is_not_counted() {
    let line = |file: &str| {
        serde_json::json!({"reason": "compiler-message", "message": {
            "code": {"code": "clippy::unwrap_used"},
            "spans": [{"is_primary": true, "file_name": file}],
        }})
        .to_string()
    };
    let printed = format!("{}\n{}\n", line("tests/a.rs"), line("src/a.rs"));
    let got: Vec<u64> = lints_of(&printed).into_iter().map(|m| m.number).collect();
    assert_eq!(got, [1]);
}

#[test]
fn the_finder_turns_on_each_function_lint_it_measures() {
    for lint in ["clippy::too_many_lines", "clippy::cognitive_complexity"] {
        assert!(
            CLIPPY_ARGS.windows(2).any(|pair| pair == ["-W", lint]),
            "{lint} is not turned on: {CLIPPY_ARGS:?}"
        );
    }
}

#[test]
fn repaired_files_are_counted_per_crate_top_three_for_app_and_dev_without_tests() {
    let commits = vec![
        vec![
            "crates/a/src/b.rs".to_string(),
            "crates/a/src/a.rs".to_string(),
            "crates/a/src/c.rs".to_string(),
            "crates/a/src/d.rs".to_string(),
            "crates/a/tests/it.rs".to_string(),
            "crates/a/src/tests.rs".to_string(),
            "dev/board-window/src/main.rs".to_string(),
            "dev/ticketboard/crates/ticketboard/src/lib.rs".to_string(),
            "dev/cargo-slot/src/main.rs".to_string(),
            "dev/board-window/tests/all.rs".to_string(),
            "crates/a/Cargo.toml".to_string(),
        ],
        vec![
            "crates/a/src/d.rs".to_string(),
            "crates/a/src/c.rs".to_string(),
            "crates/features/guard/src/roweval.rs".to_string(),
            "dev/board-window/src/main.rs".to_string(),
        ],
        vec!["crates/a/src/d.rs".to_string()],
    ];
    let got: Vec<(Kind, String, u64)> = repaired_of(&commits)
        .into_iter()
        .map(|m| (m.kind, m.what, m.number))
        .collect();
    assert_eq!(
        got,
        [
            (Kind::Repaired, "crates/a/src/d.rs".to_string(), 3),
            (Kind::Repaired, "crates/a/src/c.rs".to_string(), 2),
            (Kind::Repaired, "crates/a/src/a.rs".to_string(), 1),
            (Kind::Repaired, "dev/cargo-slot/src/main.rs".to_string(), 1),
            (
                Kind::Repaired,
                "crates/features/guard/src/roweval.rs".to_string(),
                1
            ),
            (
                Kind::Repaired,
                "dev/board-window/src/main.rs".to_string(),
                2
            ),
            (
                Kind::Repaired,
                "dev/ticketboard/crates/ticketboard/src/lib.rs".to_string(),
                1
            ),
        ]
    );
    let dev_measures = vec![
        measure(Kind::File, "dev/board-window/src/a.rs", 500),
        measure(Kind::Function, "dev/board-window/src/b.rs::f", 120),
        measure(Kind::Repaired, "dev/cargo-slot/src/main.rs", 2),
        measure(
            Kind::File,
            "dev/ticketboard/crates/ticketboard/src/lib.rs",
            300,
        ),
    ];
    let worst = worst_crates(&dev_measures);
    let names: Vec<&str> = worst.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["prw-dev", "cargo-slot", "ticketboard"]);
}

#[test]
fn repaired_measures_never_queue_an_item_by_themselves() {
    let m = measure(Kind::Repaired, "crates/features/guard/src/roweval.rs", 9);
    assert!(find_item(&m, "2026-12-17 01:00").is_none());
    let mut w = made(0, Some(vec![m]));
    finder_pass(&mut w);
    assert_eq!(w.added, []);
}

#[test]
fn repaired_measures_rank_crates_like_other_measures() {
    let all = vec![
        measure(Kind::File, "crates/other/src/a.rs", 500),
        measure(Kind::Function, "crates/other/src/a.rs::big", 120),
        measure(Kind::Repaired, "crates/features/guard/src/a.rs", 6),
        measure(Kind::Repaired, "crates/features/guard/src/b.rs", 4),
        measure(Kind::Repaired, "crates/features/guard/src/c.rs", 2),
    ];
    let worst = worst_crates(&all);
    let names: Vec<&str> = worst.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["guard", "other"]);
}

#[test]
fn read_prompt_lists_the_decisions_as_titles_from_the_repo_it_reads() {
    let crates = vec![(
        "guard".to_string(),
        vec![measure(Kind::File, "crates/features/guard/src/big.rs", 400)],
    )];
    let prompt = RefactorAudit::read_prompt("/t", "/r", &crates);
    for words in [
        "](decisions.*/\\1/p' /r/DECISIONS.md`",
        "grep -lF \"<some words of the title>\" /r/decisions/*.md`",
    ] {
        assert!(prompt.contains(words), "{words}: {prompt}");
    }
}

#[test]
fn read_prompt_names_repaired_files_and_tells_the_read_to_start_with_them() {
    let crates = vec![
        (
            "guard".to_string(),
            vec![
                measure(Kind::Repaired, "crates/features/guard/src/roweval.rs", 6),
                measure(Kind::File, "crates/features/guard/src/big.rs", 400),
            ],
        ),
        (
            "other".to_string(),
            vec![measure(Kind::File, "crates/other/src/a.rs", 500)],
        ),
    ];
    let prompt = RefactorAudit::read_prompt("dev", "repo", &crates);
    assert!(
        prompt.contains("repaired crates/features/guard/src/roweval.rs: 6 fix commits in 30 days"),
        "{prompt}"
    );
    assert!(
        prompt.contains("Read the repaired files first, in that order."),
        "{prompt}"
    );
    let guard_section = prompt.split("- other:").next().expect("guard before other");
    let other_section = prompt.split("- other:").nth(1).expect("other section");
    assert!(guard_section.contains("Read the repaired files first, in that order."));
    assert!(!other_section.contains("Read the repaired files first, in that order."));
}

#[test]
fn a_found_item_is_queued_once_even_when_its_number_moved() {
    let w = ready("refactorfind-add");
    std::fs::write(
        w.clone.join("DECISIONS.md"),
        "- **[The Refactor lane makes the code better and changes no behaviour (2026-11-08).](decisions/the-refactor-lane-makes-the-code-better-and.md)** — 2026-11-08\n",
    )
    .unwrap();
    let lint = Measure {
        kind: Kind::Lint,
        what: "clippy::too_many_lines".to_string(),
        number: 14,
    };
    let (_, _, text) = find_item(&lint, "2026-11-08 04:12").unwrap();
    let (ok, said) = add_job(&w.q, &text, "refactor", false);
    assert!(ok && said.starts_with("refactor place 1 of 1"), "{said}");
    assert_eq!(
        files(&w.q, "refactor"),
        ["clear-the-clippy-pedantic-lint-clippy-to.json"]
    );
    let (ok, said) = add_job(&w.q, &text, "refactor", false);
    assert!(!ok && said.starts_with("not queued:"), "{said}");
    let moved = Measure { number: 15, ..lint };
    let (_, _, text) = find_item(&moved, "2026-11-09 04:12").unwrap();
    let (ok, said) = add_job(&w.q, &text, "refactor", false);
    assert!(!ok && said.contains("already queued"), "{said}");
}

#[test]
fn daily_diff_audit_runs_when_full_respects_day_pause_and_empty_diff() {
    assert_eq!(RefactorAudit::DIFF_READ_STAMP, ".finder-diff-read");
    let diff =
        "abc1234 2026-12-24 10:00:00 +0000 Fix state\n crates/core/src/state.rs | 12 ++++++\n";

    let mut w = made(MOST_ITEMS, None);
    w.last_diff_read = 0;
    w.recent_diff = diff.to_string();
    w.reply = Some(
        "ITEM bugs state-err\n**Handle error in state reader.** *(S · bug)* In crates/core/src/state.rs:12.\nEND ITEM\n"
            .to_string(),
    );
    finder_pass(&mut w);
    assert_eq!((w.sessions, w.diff_stamped), (1, Some(w.seconds)));
    assert_eq!(w.added.len(), 1);
    assert_eq!(
        (w.added[0].0.as_str(), w.added[0].2.as_str()),
        ("state-err", "bugs")
    );

    let stamped = w.seconds;
    w.seconds = stamped + DAY - 60;
    finder_pass(&mut w);
    assert_eq!(w.sessions, 1, "inside DAY skips diff audit");

    w.seconds = stamped + DAY;
    finder_pass(&mut w);
    assert_eq!(w.sessions, 2, "at DAY runs diff audit again");

    let mut paused = made(MOST_ITEMS, None);
    paused.last_diff_read = 0;
    paused.paused = true;
    paused.recent_diff = diff.to_string();
    finder_pass(&mut paused);
    assert_eq!((paused.sessions, paused.diff_stamped), (0, None));

    let mut empty = made(MOST_ITEMS, None);
    empty.last_diff_read = 0;
    empty.recent_diff = "   \n".to_string();
    finder_pass(&mut empty);
    assert_eq!((empty.sessions, empty.diff_stamped), (0, None));

    let mut cut = made(MOST_ITEMS, None);
    cut.last_diff_read = 0;
    cut.recent_diff = diff.to_string();
    cut.reply = None;
    finder_pass(&mut cut);
    assert_eq!((cut.sessions, cut.diff_stamped), (1, None));
    assert!(cut
        .said
        .iter()
        .any(|s| s == "finder: the daily diff audit was cut; the next pass tries again"));
}

#[test]
fn read_and_diff_prompts_cover_dev_crates_all_five_quality_checks_and_large_rewrites() {
    let crates = vec![(
        "prw-dev".to_string(),
        vec![measure(
            Kind::File,
            "dev/board-window/src/cmds/refactorfind.rs",
            600,
        )],
    )];
    let weekly = RefactorAudit::read_prompt("/t", "/r", &crates);
    assert!(
        !weekly.contains("Leave the dev tools"),
        "weekly prompt must not exclude dev tools: {weekly}"
    );
    let daily = RefactorAudit::diff_prompt(
        "/t",
        "/r",
        "abc1234 2026-12-24 10:00 +0000 Fix\n dev/board-window/src/cmds/refactorfind.rs | 4 ++--\n",
    );
    for prompt in [&weekly, &daily] {
        for needle in [
            "copied faulty",
            "workaround",
            "Result",
            "missing tests",
            "rewrite",
            "ITEM <refactor|bugs|tools>",
            "L · refactor",
        ] {
            assert!(
                prompt.to_lowercase().contains(&needle.to_lowercase()),
                "missing '{needle}' in prompt:\n{prompt}"
            );
        }
    }
    assert!(weekly.contains("prw-dev"), "{weekly}");
    assert!(daily.contains("abc1234"), "{daily}");
}

#[test]
fn add_job_accepts_finder_rewrite_and_dev_findings_with_file_line_and_no_numeric_gain() {
    let w = ready("refactorfind-rewrite-add");
    std::fs::write(
        w.clone.join("DECISIONS.md"),
        "- **[New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).](decisions/new-code-is-written-clean.md)** — 2026-12-24\n",
    )
    .unwrap();
    let rewrite = "**Rewrite tangled state module cleanly.** *(L · refactor)* In crates/core/src/state.rs:12 the parser mixes IO and state transitions.\n\
                   Follows: DECISIONS \"New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).\"\n";
    let (ok, said) = add_job(&w.q, rewrite, "refactor", false);
    assert!(ok, "rewrite bounced by add_job: {said}");

    let app_bug = "**Handle dropped store error in state reader.** *(S · bug)* In crates/core/src/state.rs:42 `let _ =` hides read failure.\n";
    let (ok, said) = add_job(&w.q, app_bug, "bugs", false);
    assert!(ok, "bug bounced by add_job: {said}");

    let dev_bug = "**Fix dropped error in finder.** *(S · bug)* In dev/board-window/src/cmds/refactorfind.rs:90.\n";
    let (ok, said) = add_job(&w.q, dev_bug, "tools", false);
    assert!(ok, "dev bug bounced by add_job: {said}");

    let dev_rewrite = "**Rewrite finder loop cleanly.** *(L · refactor)* In dev/board-window/src/cmds/refactorfind.rs:20.\n\
                       Follows: DECISIONS \"New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).\"\n";
    let (ok, said) = add_job(&w.q, dev_rewrite, "tools", false);
    assert!(ok, "dev rewrite bounced by add_job: {said}");
}

struct FakeHost {
    running: RefCell<bool>,
    starts_ok: bool,
    started: RefCell<Vec<(String, String)>>,
}

impl SessionHost for FakeHost {
    fn has(&self, name: &str) -> bool {
        name == FINDER && *self.running.borrow()
    }
    fn start(&self, name: &str, command: &str) {
        self.started
            .borrow_mut()
            .push((name.to_string(), command.to_string()));
        if self.starts_ok && name == FINDER {
            *self.running.borrow_mut() = true;
        }
    }
    fn kill(&self, _name: &str) {}
    fn list(&self) -> Vec<String> {
        if *self.running.borrow() {
            vec![FINDER.to_string()]
        } else {
            vec![]
        }
    }
}

#[test]
fn start_spawns_finder_with_now_refuses_duplicate_and_errors_on_host_failure() {
    let tools = Path::new("/tmp/tools");
    let host = FakeHost {
        running: RefCell::new(false),
        starts_ok: true,
        started: RefCell::new(vec![]),
    };
    let said = start(tools, &host).expect("start idle finder");
    assert!(said.contains(FINDER), "{said}");
    let started = host.started.borrow();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, FINDER);
    assert!(
        started[0].1.starts_with("LANE=refactor ")
            && started[0].1.ends_with(" refactor-find --now"),
        "{}",
        started[0].1
    );
    drop(started);

    let again = start(tools, &host).expect("already running returns ok");
    assert!(again.contains("already runs"), "{again}");
    assert_eq!(host.started.borrow().len(), 1);

    let broken = FakeHost {
        running: RefCell::new(false),
        starts_ok: false,
        started: RefCell::new(vec![]),
    };
    assert!(start(tools, &broken).is_err());
}

#[test]
fn finder_pass_now_bypasses_daily_diff_cooldown() {
    let mut w = made(MOST_ITEMS, None);
    w.last_diff_read = w.seconds - 60;
    w.recent_diff =
        "abc1234 2026-12-24 10:00 +0000 Fix\n crates/core/src/state.rs | 4 ++--\n".to_string();
    w.reply = Some(
        "ITEM bugs state-err\n**Handle error in state reader.** *(S · bug)* In crates/core/src/state.rs:12.\nEND ITEM\n"
            .to_string(),
    );
    finder_pass(&mut w);
    assert_eq!(w.sessions, 0, "regular pass honors 24h cooldown");

    finder_pass_now(&mut w, true);
    assert_eq!((w.sessions, w.diff_stamped), (1, Some(w.seconds)));
    assert_eq!(w.added.len(), 1);
}

fn write_file(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn silent_drop_counter_scans_app_and_dev_src_ignoring_tests_and_literals() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactorfind-drops-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write_file(
        &dir,
        "crates/core/src/a.rs",
        "fn a() {\n    let _ = f();\n    g().ok();\n    let x = h().ok();\n    let s = \"let _ = x; y().ok();\";\n    let r = r#\"let _ = z; w().ok();\"#;\n}\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = ignored(); ignored().ok(); }\n}\n",
    );
    write_file(
        &dir,
        "crates/core/src/tests.rs",
        "fn t() { let _ = ignored(); ignored().ok(); }\n",
    );
    write_file(
        &dir,
        "crates/core/src/tests/sub.rs",
        "fn t() { let _ = ignored(); ignored().ok(); }\n",
    );
    write_file(
        &dir,
        "crates/core/tests/it.rs",
        "fn t() { let _ = ignored(); ignored().ok(); }\n",
    );
    write_file(
        &dir,
        "dev/board-window/src/a.rs",
        "fn b() { let _ = one(); let _ = two(); three().ok(); }\n",
    );
    write_file(
        &dir,
        "dev/ticketboard/crates/ticketboard/src/lib.rs",
        "fn c() { let _ = one(); }\n",
    );
    write_file(
        &dir,
        "dev/cargo-slot/src/main.rs",
        "fn d() -> Option<i32> { let _ = one(); let _ = two(); let _ = three(); let _ = four(); return x().ok(); }\n",
    );

    let scan = SilentDrops::scan(&dir);
    assert_eq!(scan.let_underscores, 8);
    let got: Vec<(Kind, String, u64)> = scan
        .measures
        .iter()
        .map(|m| (m.kind, m.what.clone(), m.number))
        .collect();
    assert_eq!(
        got,
        [
            (Kind::SilentDrop, "cargo-slot".to_string(), 4),
            (Kind::SilentDrop, "prw-dev".to_string(), 3),
            (Kind::SilentDrop, "core".to_string(), 2),
        ]
    );
    assert_eq!(worst_crates(&scan.measures)[0].0, "cargo-slot");

    let mut w = made(0, Some(scan.measures));
    finder_pass(&mut w);
    assert_eq!(w.added.len(), 3);
    assert_eq!(w.added[0].2, "tools");
    assert_eq!(w.added[1].2, "tools");
    assert_eq!(w.added[2].2, "refactor");
    assert!(
        w.added[0]
            .1
            .contains("Gain: 4 silent drops removed in cargo-slot"),
        "{}",
        w.added[0].1
    );
    assert!(
        w.added[0].1.to_lowercase().contains("propagate")
            && w.added[0].1.to_lowercase().contains("crutches"),
        "{}",
        w.added[0].1
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dev_measures_route_to_tools_and_app_measures_route_to_refactor() {
    let measures = vec![
        measure(Kind::SilentDrop, "prw-dev", 5),
        measure(Kind::File, "dev/board-window/src/cmds/refactorfind.rs", 900),
        measure(Kind::File, "crates/core/src/big.rs", 800),
    ];
    let mut w = made(0, Some(measures));
    finder_pass(&mut w);
    let routed: Vec<(&str, &str)> = w
        .added
        .iter()
        .map(|a| (a.0.as_str(), a.2.as_str()))
        .collect();
    assert_eq!(
        routed,
        [
            ("refactor-find-silent-drop-prw-dev", "tools"),
            (
                "refactor-find-file-dev-board-window-src-cmds-refactorfind-r",
                "tools"
            ),
            ("refactor-find-file-crates-core-src-big-rs", "refactor"),
        ]
    );

    let more = vec![
        measure(
            Kind::Function,
            "dev/board-window/src/cmds/refactorfind.rs::finder_pass_now",
            120,
        ),
        measure(Kind::Unused, "cargo-slot", 2),
        measure(Kind::SilentDrop, "ticketboard", 3),
    ];
    let mut w = made(0, Some(more));
    finder_pass(&mut w);
    assert_eq!(
        w.added.iter().map(|a| a.2.as_str()).collect::<Vec<_>>(),
        ["tools", "tools", "tools"]
    );
}

#[test]
fn silent_drop_counter_keeps_scanning_after_mid_file_cfg_test() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactorfind-mid-cfg-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write_file(
        &dir,
        "crates/core/src/mid.rs",
        "#[cfg(test)]\nuse std::cell::RefCell;\n\n#[cfg(test)]\nstatic FLAG: bool = false;\n\nfn shipped_one() {\n    let _ = first();\n    second().ok();\n}\n\n#[cfg(test)]\n#[allow(dead_code)]\nfn test_helper() {\n    let _ = ignored_helper();\n    ignored_helper().ok();\n}\n\nfn shipped_two() {\n    let _ = third();\n}\n\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let _ = ignored_mod();\n        ignored_mod().ok();\n    }\n}\n",
    );

    let scan = SilentDrops::scan(&dir);
    assert_eq!(scan.let_underscores, 2);
    assert_eq!(scan.measures, vec![measure(Kind::SilentDrop, "core", 3)]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn let_underscore_enable_item_queues_only_at_zero_hits_and_missing_lint() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactorfind-lint-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let tables = [
        "Cargo.toml",
        "dev/board-window/Cargo.toml",
        "dev/board-window/crates/reader/Cargo.toml",
        "dev/board-window/crates/ui/Cargo.toml",
        "dev/ticketboard/crates/ticketboard/Cargo.toml",
        "dev/cargo-slot/Cargo.toml",
    ];
    for t in tables {
        write_file(&dir, t, "[lints.clippy]\nunwrap_used = \"warn\"\n");
    }
    write_file(&dir, "crates/core/src/a.rs", "fn a() { let _ = f(); }\n");
    assert!(!SilentDrops::lint_enabled(&dir));
    assert_eq!(SilentDrops::scan(&dir).let_underscores, 1);

    write_file(
        &dir,
        "crates/core/src/a.rs",
        "fn a() -> Option<()> { f().ok() }\n",
    );
    assert_eq!(SilentDrops::scan(&dir).let_underscores, 0);
    assert!(!SilentDrops::lint_enabled(&dir));

    for t in tables {
        write_file(
            &dir,
            t,
            "[lints.clippy]\nlet_underscore_must_use = \"warn\"\n",
        );
    }
    assert!(SilentDrops::lint_enabled(&dir));

    let mut w = made(MOST_ITEMS, None);
    w.needs_let_underscore_lint = true;
    finder_pass(&mut w);
    assert_eq!(w.added.len(), 1);
    assert_eq!(w.added[0].2, "tools");
    let text = &w.added[0].1;
    assert!(text.contains("*(S · refactor)*"), "{text}");
    assert!(
        text.contains("Gain: 6 lint tables enforce let_underscore_must_use"),
        "{text}"
    );
    assert!(
        text.contains("New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24)."),
        "{text}"
    );

    let q = ready("refactorfind-enable-lint");
    fs::write(
        q.clone.join("DECISIONS.md"),
        "- **[New code is written clean the first time, never copies faulty patterns, and rewrites bad code instead of patching it (2026-12-24).](decisions/new-code-is-written-clean.md)** — 2026-12-24\n",
    )
    .unwrap();
    let (ok, said) = add_job(&q.q, text, "tools", false);
    assert!(ok, "enable item bounced by add_job: {said}");

    let mut w_off = made(MOST_ITEMS, None);
    w_off.needs_let_underscore_lint = false;
    finder_pass(&mut w_off);
    assert_eq!(w_off.added, []);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn board_subcrates_route_to_tools_and_join_lint_tables() {
    for name in ["prw-dev-reader", "prw-dev-ui"] {
        assert_eq!(
            prw_dev::cmds::refactorfind::lane_of(&measure(Kind::SilentDrop, name, 2)),
            "tools",
            "{name} silent-drop must route to tools"
        );
        assert_eq!(
            prw_dev::cmds::refactorfind::lane_of(&measure(Kind::Unused, name, 1)),
            "tools",
            "{name} unused must route to tools"
        );
    }

    assert!(
        prw_dev::cmds::silentdrops::LINT_TABLES
            .contains(&"dev/board-window/crates/reader/Cargo.toml"),
        "{:?}",
        prw_dev::cmds::silentdrops::LINT_TABLES
    );
    assert!(
        prw_dev::cmds::silentdrops::LINT_TABLES.contains(&"dev/board-window/crates/ui/Cargo.toml"),
        "{:?}",
        prw_dev::cmds::silentdrops::LINT_TABLES
    );

    let ui_file = measure(Kind::File, "dev/board-window/crates/ui/src/board.rs", 900);
    let reader_file = measure(
        Kind::File,
        "dev/board-window/crates/reader/src/snapshot.rs",
        700,
    );
    let grouped = worst_crates(&[ui_file, reader_file]);
    let names: Vec<&str> = grouped.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.contains(&"prw-dev-ui"), "{names:?}");
    assert!(names.contains(&"prw-dev-reader"), "{names:?}");

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactorfind-subcrates-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write_file(
        &dir,
        "dev/board-window/crates/ui/src/board.rs",
        "fn draw() { let _ = one(); let _ = two(); }\n",
    );
    write_file(
        &dir,
        "dev/board-window/crates/reader/src/snapshot.rs",
        "fn read() { let _ = one(); }\n",
    );
    let scan = SilentDrops::scan(&dir);
    assert_eq!(scan.let_underscores, 3);
    assert_eq!(
        scan.measures,
        vec![
            measure(Kind::SilentDrop, "prw-dev-ui", 2),
            measure(Kind::SilentDrop, "prw-dev-reader", 1),
        ]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn split_repos_read_decisions_and_dev_sources_from_pr_watch_dev() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactorfind-split-repos-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev_repo = root.join("pr-watch-dev");
    let tools = dev_repo.join("dev");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&tools).unwrap();

    write_file(
        &app,
        "Cargo.toml",
        "[lints.clippy]\nlet_underscore_must_use = \"warn\"\n",
    );
    write_file(
        &app,
        "crates/core/src/a.rs",
        "fn a() { let _ = app_drop(); }\n",
    );

    for table in [
        "dev/board-window/Cargo.toml",
        "dev/board-window/crates/reader/Cargo.toml",
        "dev/board-window/crates/ui/Cargo.toml",
        "dev/ticketboard/crates/ticketboard/Cargo.toml",
        "dev/cargo-slot/Cargo.toml",
    ] {
        write_file(
            &dev_repo,
            table,
            "[lints.clippy]\nlet_underscore_must_use = \"warn\"\n",
        );
    }
    write_file(
        &dev_repo,
        "dev/board-window/src/a.rs",
        "fn b() { let _ = dev_one(); let _ = dev_two(); }\n",
    );
    write_file(
        &dev_repo,
        "DECISIONS.md",
        "- **[Dev repo rule.](decisions/dev-repo-rule.md)** — 2026-12-27\n",
    );

    let scan = SilentDrops::scan_repos(&app, &dev_repo);
    assert_eq!(scan.let_underscores, 3);
    assert_eq!(
        scan.measures,
        vec![
            measure(Kind::SilentDrop, "prw-dev", 2),
            measure(Kind::SilentDrop, "core", 1),
        ]
    );
    assert!(SilentDrops::lint_enabled_in(&app, &dev_repo));
    assert!(!SilentDrops::lint_enabled(&app));

    let crates = vec![(
        "prw-dev".to_string(),
        vec![measure(Kind::File, "dev/board-window/src/a.rs", 200)],
    )];
    let weekly = RefactorAudit::read_prompt(
        &tools.display().to_string(),
        &app.display().to_string(),
        &crates,
    );
    let daily = RefactorAudit::diff_prompt(
        &tools.display().to_string(),
        &app.display().to_string(),
        "abc1234 2026-12-27 10:00 +0000 Fix\n dev/board-window/src/a.rs | 2 +-\n",
    );
    let dev_decisions = format!("{}/DECISIONS.md", dev_repo.display());
    let app_decisions = format!("{}/DECISIONS.md", app.display());
    for prompt in [&weekly, &daily] {
        assert!(prompt.contains(&dev_decisions), "{prompt}");
        assert!(!prompt.contains(&app_decisions), "{prompt}");
    }

    let git = |dir: &Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{dir:?} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&app, &["init", "-q", "-b", "main"]);
    git(&app, &["add", "-A"]);
    git(&app, &["commit", "-q", "-m", "app init"]);
    git(&dev_repo, &["init", "-q", "-b", "main"]);
    git(&dev_repo, &["add", "-A"]);
    git(&dev_repo, &["commit", "-q", "-m", "dev init"]);
    fs::create_dir_all(tools.join("state")).unwrap();

    let mut real_world = prw_dev::cmds::refactorfind::real(&tools);
    assert!(
        real_world.decisions().contains("Dev repo rule."),
        "finder real world must read DECISIONS.md from pr-watch-dev"
    );

    fs::remove_file(dev_repo.join("DECISIONS.md")).unwrap();
    assert_eq!(real_world.decisions(), "");
    let log = fs::read_to_string(tools.join("state/queue.log")).unwrap_or_default();
    assert!(
        log.contains("finder: could not read ") && log.contains("DECISIONS.md"),
        "missing DECISIONS.md must log, not silently drop: {log}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn finder_caps_tools_and_refactor_per_lane_without_starving_either() {
    let measures = vec![
        measure(Kind::SilentDrop, "prw-dev", 5),
        measure(Kind::File, "dev/board-window/src/a.rs", 900),
        measure(Kind::File, "dev/board-window/src/b.rs", 850),
        measure(Kind::File, "dev/board-window/src/c.rs", 800),
        measure(Kind::File, "crates/core/src/a.rs", 750),
        measure(Kind::File, "crates/core/src/b.rs", 700),
        measure(Kind::File, "crates/core/src/c.rs", 650),
        measure(Kind::File, "crates/core/src/d.rs", 600),
    ];

    let mut both_open = made(0, Some(measures.clone()));
    finder_pass(&mut both_open);
    let tools_added: Vec<&str> = both_open
        .added
        .iter()
        .filter(|a| a.2 == "tools")
        .map(|a| a.0.as_str())
        .collect();
    let refactor_added: Vec<&str> = both_open
        .added
        .iter()
        .filter(|a| a.2 == "refactor")
        .map(|a| a.0.as_str())
        .collect();
    assert_eq!(tools_added.len(), MOST_ITEMS, "{tools_added:?}");
    assert_eq!(refactor_added.len(), MOST_ITEMS, "{refactor_added:?}");

    let mut tools_full = made(0, Some(measures.clone()));
    tools_full.queued_tools = MOST_ITEMS;
    finder_pass(&mut tools_full);
    assert!(
        tools_full.added.iter().all(|a| a.2 == "refactor"),
        "{:?}",
        tools_full.added
    );
    assert_eq!(tools_full.added.len(), MOST_ITEMS);

    let mut refactor_full = made(MOST_ITEMS, Some(measures));
    refactor_full.queued_tools = 1;
    finder_pass(&mut refactor_full);
    assert!(
        refactor_full.added.iter().all(|a| a.2 == "tools"),
        "{:?}",
        refactor_full.added
    );
    assert_eq!(refactor_full.added.len(), 2);
}

#[test]
fn weekly_model_read_runs_when_lanes_are_full_or_only_repaired_measures_exist() {
    let mut full = made(MOST_ITEMS, Some(fixture()));
    full.last_read = 0;
    full.reply = Some(block("refactor", "split-big", "40 lines cut"));
    finder_pass(&mut full);
    assert_eq!(
        full.added
            .iter()
            .filter(|a| a.0.starts_with("refactor-find-"))
            .count(),
        0,
        "full lanes queue no measure items"
    );
    assert_eq!((full.sessions, full.stamped), (1, Some(full.seconds)));
    assert_eq!(from_read(&full).len(), 1);

    let mut repaired_only = made(
        0,
        Some(vec![measure(Kind::Repaired, "crates/core/src/a.rs", 6)]),
    );
    repaired_only.last_read = 0;
    repaired_only.reply = Some(block("refactor", "rewrite-a", "30 lines cut"));
    finder_pass(&mut repaired_only);
    assert_eq!(
        (repaired_only.sessions, repaired_only.stamped),
        (1, Some(repaired_only.seconds))
    );
    assert_eq!(from_read(&repaired_only).len(), 1);
}

#[test]
fn stamp_write_errors_are_logged_instead_of_silently_dropped() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactorfind-stamp-err-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let tools = root.join("dev");
    let state = tools.join("state");
    fs::create_dir_all(state.join(RefactorAudit::READ_STAMP)).unwrap();
    fs::create_dir_all(state.join(RefactorAudit::DIFF_READ_STAMP)).unwrap();

    let mut real_world = prw_dev::cmds::refactorfind::real(&tools);
    real_world.read_done(123);
    real_world.diff_read_done(456);

    let log = fs::read_to_string(state.join("queue.log")).unwrap_or_default();
    assert!(
        log.contains("finder: could not write ") && log.contains(RefactorAudit::READ_STAMP),
        "{log}"
    );
    assert!(
        log.contains("finder: could not write ") && log.contains(RefactorAudit::DIFF_READ_STAMP),
        "{log}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn model_read_uses_six_hour_cooldown_when_refactor_runs_dry_and_week_otherwise() {
    let six_h = RefactorAudit::READ_DEMAND_GAP;
    let one_crate = || vec![measure(Kind::File, "crates/core/src/big.rs", 900)];
    let repaired_only = || vec![measure(Kind::Repaired, "crates/core/src/a.rs", 5)];

    let mut too_soon = made(0, Some(repaired_only()));
    too_soon.last_read = too_soon.seconds - six_h + 60;
    too_soon.reply = Some(block("refactor", "rewrite-a", "30 lines cut"));
    finder_pass(&mut too_soon);
    assert_eq!(too_soon.sessions, 0, "under 6 h skips model read");

    let mut dry_zero = made(0, Some(repaired_only()));
    dry_zero.last_read = dry_zero.seconds - six_h;
    dry_zero.reply = Some(block("refactor", "rewrite-a", "30 lines cut"));
    finder_pass(&mut dry_zero);
    assert_eq!(
        (dry_zero.sessions, dry_zero.stamped),
        (1, Some(dry_zero.seconds))
    );

    let mut dry_one = made(1, Some(one_crate()));
    dry_one.last_read = dry_one.seconds - six_h;
    dry_one.reply = Some(block("refactor", "rewrite-b", "25 lines cut"));
    finder_pass(&mut dry_one);
    assert_eq!(
        dry_one
            .added
            .iter()
            .filter(|a| a.0.starts_with("refactor-find-"))
            .count(),
        1
    );
    assert_eq!(
        (dry_one.sessions, dry_one.stamped),
        (1, Some(dry_one.seconds))
    );

    let mut full_refactor = made(2, Some(repaired_only()));
    full_refactor.last_read = full_refactor.seconds - six_h;
    full_refactor.reply = Some(block("refactor", "rewrite-c", "20 lines cut"));
    finder_pass(&mut full_refactor);
    assert_eq!(
        full_refactor.sessions, 0,
        "Refactor >= 2 keeps 7 d cooldown"
    );

    let mut two_mech = made(0, Some(fixture()));
    two_mech.last_read = two_mech.seconds - six_h;
    two_mech.reply = Some(block("refactor", "rewrite-d", "20 lines cut"));
    finder_pass(&mut two_mech);
    assert_eq!(
        two_mech.sessions, 0,
        "mechanical queued >= 2 keeps 7 d cooldown"
    );

    let mut week_due = made(2, Some(repaired_only()));
    week_due.last_read = week_due.seconds - WEEK;
    week_due.reply = Some(block("refactor", "rewrite-e", "20 lines cut"));
    finder_pass(&mut week_due);
    assert_eq!(week_due.sessions, 1, "7 d cooldown still triggers");
}

#[test]
fn useless_test_smell_scanner_flags_all_hollow_and_tautological_patterns_without_false_positives() {
    use prw_dev::cmds::refactorfind::lane_of;
    use prw_dev::cmds::uselesstests::{scan_source, SmellKind};

    let src = r#"
#[test]
fn hollow_no_assert() {
    let x = 1 + 1;
    let _ = x;
}

#[test]
fn hollow_is_ok_only() {
    let res: Result<i32, ()> = Ok(42);
    assert!(res.is_ok());
}

#[test]
fn tautology_true_and_self_eq() {
    let x = 5;
    assert!(true);
    assert_eq!(x, x);
}

#[test]
fn tautology_struct_literal_self_check() {
    let cfg = Config { port: 8080 };
    assert_eq!(cfg.port, 8080);
}

#[test]
fn source_text_grep_detector() {
    let body = include_str!("../src/lib.rs");
    assert!(body.contains("fn main"));
}

#[test]
fn dup_one() {
    assert_eq!(compute(1), 2);
    assert_eq!(compute(2), 4);
}

#[test]
fn dup_two() {
    assert_eq!(compute(1), 2);
    assert_eq!(compute(2), 4);
}

#[test]
#[should_panic]
fn panics_on_bad_input() {
    panic_fn();
}

#[test]
fn real_behaviour_assertion() {
    assert_eq!(add(2, 3), 5);
}

#[test]
fn mockall_expectation_counts() {
    let mut m = MockStore::new();
    m.expect_load().returning(|| Ok(1));
    run(&m);
}

#[test]
fn helper_assertion_counts() {
    check_invariants(&state);
    assert_valid(&out);
}
"#;
    let smells = scan_source("core", "crates/core/tests/sample.rs", src);
    let pairs: Vec<(&str, SmellKind)> = smells
        .iter()
        .map(|s| (s.test_name.as_str(), s.kind))
        .collect();
    assert!(
        pairs.contains(&("hollow_no_assert", SmellKind::HollowNoAssert)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("hollow_is_ok_only", SmellKind::HollowIsOkOnly)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("tautology_true_and_self_eq", SmellKind::Tautology)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("tautology_struct_literal_self_check", SmellKind::Tautology)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("source_text_grep_detector", SmellKind::SourceTextGrep)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("dup_two", SmellKind::RedundantBlock)),
        "{pairs:?}"
    );
    for clean in [
        "panics_on_bad_input",
        "real_behaviour_assertion",
        "mockall_expectation_counts",
        "helper_assertion_counts",
    ] {
        assert!(
            !pairs.iter().any(|(name, _)| *name == clean),
            "false positive on {clean}: {pairs:?}"
        );
    }

    let app_m = measure(Kind::UselessTests, "core", 4);
    assert_eq!(lane_of(&app_m), "refactor");
    let (_, _, text) = find_item(&app_m, "2026-12-30 06:00").unwrap();
    assert!(
        text.contains("Gain: 4 useless tests removed in core"),
        "{text}"
    );
    assert!(text.contains("cargo mutants"), "{text}");

    let dev_m = measure(Kind::UselessTests, "prw-dev", 3);
    assert_eq!(lane_of(&dev_m), "tools");
}

struct MissingMutantRunner;

impl prw_dev::cmds::uselesstests::MutantRunner for MissingMutantRunner {
    fn run_in_diff(
        &mut self,
        _repo: &Path,
        _diff_file: &Path,
    ) -> prw_dev::cmds::uselesstests::MutantExecResult {
        prw_dev::cmds::uselesstests::MutantExecResult {
            missing: true,
            outcomes_json: None,
            detail: "not installed".into(),
        }
    }
    fn run_crate(
        &mut self,
        _repo: &Path,
        _manifest: Option<&Path>,
        _crate_name: &str,
        _shard: Option<&str>,
    ) -> prw_dev::cmds::uselesstests::MutantExecResult {
        prw_dev::cmds::uselesstests::MutantExecResult {
            missing: true,
            outcomes_json: None,
            detail: "not installed".into(),
        }
    }
}

#[test]
fn cargo_mutants_parser_comparator_and_missing_binary_fallback_work() {
    use prw_dev::cmds::uselesstests::{
        run_diff_mutants, MutationReport, RefactorTestsState, REFACTOR_TESTS_FILE,
    };

    let before_json = r#"{
        "outcomes": [
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 10}}, "function": {"function_name": "calc"}, "replacement": "0"}}, "summary": "CaughtMutant"},
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 20}}, "function": {"function_name": "check"}, "replacement": "true"}}, "summary": "MissedMutant"},
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 30}}, "function": {"function_name": "bad"}, "replacement": "x"}}, "summary": "Unviable"},
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 40}}, "function": {"function_name": "loop_fn"}, "replacement": "false"}}, "summary": "Timeout"}
        ]
    }"#;
    let before = MutationReport::parse_outcomes(before_json).unwrap();
    assert_eq!(
        (
            before.caught,
            before.missed,
            before.unviable,
            before.timeout
        ),
        (1, 1, 1, 1)
    );
    assert!((before.score_pct() - 50.0).abs() < 0.01);
    assert_eq!(before.missed_locations().len(), 1);

    let after_ok_json = r#"{
        "outcomes": [
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 10}}, "function": {"function_name": "calc"}, "replacement": "0"}}, "summary": "CaughtMutant"},
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 20}}, "function": {"function_name": "check"}, "replacement": "true"}}, "summary": "CaughtMutant"}
        ]
    }"#;
    let after_ok = MutationReport::parse_outcomes(after_ok_json).unwrap();
    let gate_ok = MutationReport::compare(&before, &after_ok);
    assert!(gate_ok.deletion_ok);
    assert!(gate_ok.hardening_ok);
    assert_eq!(gate_ok.lost_mutants, Vec::<String>::new());

    let after_regressed_json = r#"{
        "outcomes": [
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 10}}, "function": {"function_name": "calc"}, "replacement": "0"}}, "summary": "MissedMutant"},
            {"scenario": {"Mutant": {"file": "crates/core/src/a.rs", "span": {"start": {"line": 20}}, "function": {"function_name": "check"}, "replacement": "true"}}, "summary": "MissedMutant"}
        ]
    }"#;
    let after_regressed = MutationReport::parse_outcomes(after_regressed_json).unwrap();
    let gate_bad = MutationReport::compare(&before, &after_regressed);
    assert!(!gate_bad.deletion_ok);
    assert_eq!(gate_bad.lost_mutants.len(), 1);

    let mut notices = Vec::new();
    let none = run_diff_mutants(
        &mut MissingMutantRunner,
        Path::new("/repo"),
        "diff --git a b",
        &mut |s| {
            notices.push(s.to_string());
        },
    );
    assert!(none.is_none());
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("cargo-mutants"));

    let dir = std::env::temp_dir().join(format!("refactor-tests-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(REFACTOR_TESTS_FILE);
    let mut state = RefactorTestsState::default();
    let crates = vec!["core".into(), "prw-dev".into()];
    assert_eq!(state.pick_next_crate(&crates).as_deref(), Some("core"));
    assert_eq!(state.pick_next_crate(&crates).as_deref(), Some("prw-dev"));
    assert_eq!(state.pick_next_crate(&crates).as_deref(), Some("core"));
    state.record_report("core", 1_800_000_000, &after_ok);
    state.write(&path).unwrap();
    let round = RefactorTestsState::read(&path).unwrap();
    assert_eq!(round, state);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn audit_prompts_include_useless_test_taxonomy_two_edit_rule_and_mutation_gate() {
    let crates = vec![(
        "core".to_string(),
        vec![measure(Kind::UselessTests, "core", 3)],
    )];
    let read = RefactorAudit::read_prompt("dev", "repo", &crates);
    let diff = RefactorAudit::diff_prompt_with(
        "dev",
        "repo",
        "abc1234 2026-12-30 fix",
        "Missed mutant: crates/core/src/a.rs:20",
    );
    for prompt in [&read, &diff] {
        for needle in [
            "Hollow / assertion-free",
            "Tautological / transcription",
            "Over-mocked / mock-testing",
            "Change-detector",
            "Subsumed / redundant",
            "two-edit test",
            "cargo mutants -p <crate> --test-tool nextest --profile mutants",
            "0 previously killed mutants",
        ] {
            assert!(prompt.contains(needle), "missing {needle:?} in {prompt}");
        }
    }
    assert!(diff.contains("Missed mutant: crates/core/src/a.rs:20"));
}

#[test]
fn useless_test_crate_names_resolve_real_cargo_packages_and_dev_manifests() {
    use prw_dev::cmds::refactorfind::lane_of;
    use prw_dev::cmds::uselesstests::{crate_name_for_path, scan_repos};

    for (path, want) in [
        ("crates/window/tests/look.rs", "prw-window"),
        ("crates/ui/tests/controls.rs", "prw-ui"),
        ("crates/core/src/tests/cli.rs", "prw-core"),
        (
            "crates/features/reviews/src/tests/session.rs",
            "prw-reviews",
        ),
        (
            "crates/ticket-workflow/tests/testsuite/health.rs",
            "ticket-workflow",
        ),
        ("crates/pr-watch/tests/all.rs", "pr-watch"),
        ("dev/board-window/tests/refactorfind.rs", "prw-dev"),
        (
            "dev/board-window/crates/reader/tests/readkept.rs",
            "prw-dev-reader",
        ),
        ("dev/board-window/crates/ui/tests/live.rs", "prw-dev-ui"),
        (
            "dev/ticketboard/crates/ticketboard/src/lib.rs",
            "ticketboard",
        ),
        ("dev/cargo-slot/src/main.rs", "prw-cargo-slot"),
    ] {
        assert_eq!(crate_name_for_path(path).as_deref(), Some(want), "{path}");
    }

    assert_eq!(
        lane_of(&measure(Kind::UselessTests, "prw-window", 2)),
        "refactor"
    );
    assert_eq!(lane_of(&measure(Kind::UselessTests, "prw-dev", 2)), "tools");
    assert_eq!(
        lane_of(&measure(Kind::UselessTests, "prw-cargo-slot", 2)),
        "tools"
    );

    let (_, _, app_text) = find_item(
        &measure(Kind::UselessTests, "prw-window", 3),
        "2026-12-30 19:00",
    )
    .unwrap();
    assert!(
        app_text.contains("cargo mutants -p prw-window --test-tool nextest --profile mutants"),
        "{app_text}"
    );
    let (_, _, dev_text) = find_item(
        &measure(Kind::UselessTests, "prw-dev", 2),
        "2026-12-30 19:00",
    )
    .unwrap();
    assert!(
        dev_text.contains("cargo mutants --manifest-path dev/board-window/Cargo.toml -p prw-dev --test-tool nextest --profile mutants"),
        "{dev_text}"
    );

    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("uselesstests-pkg-names-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev = root.join("pr-watch-dev");
    write_file(
        &app,
        "crates/window/Cargo.toml",
        "[package]\nname = \"prw-window\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"other-bin\"\n",
    );
    write_file(
        &app,
        "crates/window/tests/hollow.rs",
        "#[test]\nfn empty_test() {\n    let x = 1 + 1;\n    let _ = x;\n}\n",
    );
    write_file(
        &dev,
        "dev/cargo-slot/Cargo.toml",
        "[package]\nname = \"prw-cargo-slot\"\nversion = \"0.1.0\"\n",
    );
    write_file(
        &dev,
        "dev/cargo-slot/tests/hollow.rs",
        "#[test]\nfn empty_slot_test() {\n    let _ = 1;\n}\n",
    );
    let scan = scan_repos(&app, &dev);
    let names: Vec<&str> = scan.measures.iter().map(|m| m.what.as_str()).collect();
    assert!(names.contains(&"prw-window"), "{names:?}");
    assert!(names.contains(&"prw-cargo-slot"), "{names:?}");
    let _ = fs::remove_dir_all(&root);
}

struct RecordingMutantRunner {
    calls: Vec<(std::path::PathBuf, Option<std::path::PathBuf>, String)>,
    result: prw_dev::cmds::uselesstests::MutantExecResult,
}

impl prw_dev::cmds::uselesstests::MutantRunner for RecordingMutantRunner {
    fn run_in_diff(
        &mut self,
        _repo: &Path,
        _diff_file: &Path,
    ) -> prw_dev::cmds::uselesstests::MutantExecResult {
        self.result.clone()
    }

    fn run_crate(
        &mut self,
        repo: &Path,
        manifest: Option<&Path>,
        crate_name: &str,
        _shard: Option<&str>,
    ) -> prw_dev::cmds::uselesstests::MutantExecResult {
        self.calls.push((
            repo.to_path_buf(),
            manifest.map(Path::to_path_buf),
            crate_name.to_string(),
        ));
        self.result.clone()
    }
}

#[test]
fn useless_test_rotating_mutants_uses_dev_manifests_and_logs_failures() {
    use prw_dev::cmds::uselesstests::{
        run_rotating_crate_mutants, MutantExecResult, RefactorTestsState,
    };

    let app = Path::new("/app-repo");
    let dev = Path::new("/dev-repo");
    let crates = vec![
        "prw-window".to_string(),
        "prw-dev".to_string(),
        "ticketboard".to_string(),
        "prw-cargo-slot".to_string(),
    ];
    let mut state = RefactorTestsState::default();
    let mut runner = RecordingMutantRunner {
        calls: vec![],
        result: MutantExecResult {
            missing: false,
            outcomes_json: None,
            detail: "error: package ID specification `bad` did not match any packages".into(),
        },
    };
    let mut notices = Vec::new();
    for _ in 0..4 {
        let got = run_rotating_crate_mutants(
            &mut runner,
            app,
            dev,
            &mut state,
            &crates,
            1_800_000_000,
            &mut |line| notices.push(line.to_string()),
        );
        assert!(got.is_none());
    }
    assert_eq!(
        runner.calls,
        vec![
            (app.to_path_buf(), None, "prw-window".to_string()),
            (
                dev.to_path_buf(),
                Some(dev.join("dev/board-window/Cargo.toml")),
                "prw-dev".to_string(),
            ),
            (
                dev.to_path_buf(),
                Some(dev.join("dev/ticketboard/crates/ticketboard/Cargo.toml")),
                "ticketboard".to_string(),
            ),
            (
                dev.to_path_buf(),
                Some(dev.join("dev/cargo-slot/Cargo.toml")),
                "prw-cargo-slot".to_string(),
            ),
        ]
    );
    assert_eq!(notices.len(), 4, "{notices:?}");
    assert!(
        notices[0].contains("prw-window") && notices[0].contains("did not match"),
        "{notices:?}"
    );
}

#[test]
fn useless_test_scanner_ignores_all_five_false_positive_patterns() {
    use prw_dev::cmds::uselesstests::{scan_repos, scan_source, SmellKind};

    let src = r#"
fn folder() -> Option<std::path::PathBuf> {
    std::env::var_os("PRW_PICTURES").map(std::path::PathBuf::from)
}

fn pane_shot(name: &str) {
    let Some(dir) = folder() else { return; };
    let _ = (dir, name);
}

fn cancel_left_of(a: i32, b: i32) {
    assert!(a < b);
}

fn outer_helper(a: i32, b: i32) {
    cancel_left_of(a, b);
}

struct World;
impl World {
    fn confirm_visible(&self, label: &str) {
        assert!(!label.is_empty());
    }
}

#[test]
fn direct_picture_generator() {
    let Some(dir) = std::env::var_os("PRW_PICTURES") else {
        return;
    };
    let _ = dir;
}

#[test]
fn helper_picture_generator() {
    pane_shot("frame.png");
}

#[test]
#[ignore = "helper subprocess"]
fn ignored_subprocess_helper() {
    std::thread::sleep(std::time::Duration::from_secs(1));
}

#[test]
fn env_gated_subprocess_helper() {
    let Ok(dir) = std::env::var("PRW_TEST_HOLD_LOCK") else {
        return;
    };
    let _ = dir;
}

#[test]
fn kittest_get_by_asserts_presence() {
    harness.get_by_label("Settings").click();
    harness.get_by_role_and_label(Role::Button, "Shortcuts").click();
}

#[test]
fn proptest_assertions_count() {
    proptest!(|(x in 0i32..100)| {
        prop_assert!(x >= 0);
        prop_assert_eq!(x + 0, x);
    });
}

#[test]
fn local_free_and_method_helpers_count() {
    outer_helper(1, 2);
    World.confirm_visible("Ready");
}

#[test]
fn query_by_is_some_is_real_assertion() {
    assert!(harness.query_by_label("Copied").is_some());
}

#[test]
fn predicate_is_ok_check_is_real_assertion() {
    assert!(KeyMap::parse(&val).is_ok());
    assert!(head.check().is_ok());
}

#[test]
fn data_fixture_include_str_and_bytes_not_source_grep() {
    let world = include_str!("worlds/my-prs.json");
    let xml = include_str!("fixtures/issue.xml");
    let png = include_bytes!("data/sample.png");
    assert_eq!(world.len() + xml.len() + png.len(), 3);
}

#[test]
fn distinct_scenario_a() {
    let out = run_case("alpha");
    assert_eq!(out.code, 0);
    assert!(out.err.is_empty());
}

#[test]
fn distinct_scenario_b() {
    let out = run_case("beta");
    assert_eq!(out.code, 0);
    assert!(out.err.is_empty());
}

#[test]
fn mutated_struct_field_not_tautology() {
    let mut runner = Runner { calls: vec![] };
    run_with(&mut runner);
    assert_eq!(runner.calls, vec!["one"]);
}

#[test]
fn genuinely_hollow_is_ok() {
    let res: Result<i32, ()> = Ok(1);
    assert!(res.is_ok());
}

#[test]
fn genuinely_source_grep() {
    let code = include_str!("../src/lib.rs");
    assert!(code.contains("pub fn"));
}

#[test]
fn genuinely_duplicate_one() {
    let out = run_case("same");
    assert_eq!(out.code, 0);
    assert!(out.err.is_empty());
}

#[test]
fn genuinely_duplicate_two() {
    let out = run_case("same");
    assert_eq!(out.code, 0);
    assert!(out.err.is_empty());
}
"#;
    let smells = scan_source("prw-window", "crates/window/tests/sample.rs", src);
    let pairs: Vec<(&str, SmellKind)> = smells
        .iter()
        .map(|s| (s.test_name.as_str(), s.kind))
        .collect();
    for clean in [
        "direct_picture_generator",
        "helper_picture_generator",
        "ignored_subprocess_helper",
        "env_gated_subprocess_helper",
        "kittest_get_by_asserts_presence",
        "proptest_assertions_count",
        "local_free_and_method_helpers_count",
        "query_by_is_some_is_real_assertion",
        "predicate_is_ok_check_is_real_assertion",
        "data_fixture_include_str_and_bytes_not_source_grep",
        "distinct_scenario_a",
        "distinct_scenario_b",
        "mutated_struct_field_not_tautology",
    ] {
        assert!(
            !pairs.iter().any(|(name, _)| *name == clean),
            "false positive on {clean}: {pairs:?}"
        );
    }
    assert!(
        pairs.contains(&("genuinely_hollow_is_ok", SmellKind::HollowIsOkOnly)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("genuinely_source_grep", SmellKind::SourceTextGrep)),
        "{pairs:?}"
    );
    assert!(
        pairs.contains(&("genuinely_duplicate_two", SmellKind::RedundantBlock)),
        "{pairs:?}"
    );

    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("uselesstests-crossfile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("pr-watch");
    let dev = root.join("pr-watch-dev");
    write_file(
        &app,
        "crates/window/Cargo.toml",
        "[package]\nname = \"prw-window\"\nversion = \"0.1.0\"\n",
    );
    write_file(
        &app,
        "crates/window/tests/screen.rs",
        "pub struct Screen;\nimpl Screen {\n    pub fn draws_fewer_rows_than_it_holds(&self) {\n        assert!(1 < 2);\n    }\n}\n",
    );
    write_file(
        &app,
        "crates/window/tests/activity.rs",
        "#[test]\nfn activity_draws_fewer_rows() {\n    Screen.draws_fewer_rows_than_it_holds();\n}\n",
    );
    let scan = scan_repos(&app, &dev);
    assert!(
        scan.smells.is_empty(),
        "cross-file test helper must count as assertion: {:?}",
        scan.smells
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn add_job_and_finder_skip_titles_already_in_parked_or_waiting() {
    let w = ready("refactorfind-parked-waiting-dedup");
    fs::write(
        w.clone.join("DECISIONS.md"),
        "- **[The Refactor lane makes the code better and changes no behaviour (2026-11-08).](decisions/the-refactor-lane-makes-the-code-better-and.md)** — 2026-11-08\n",
    )
    .unwrap();

    let m1 = measure(Kind::UselessTests, "prw-window", 5);
    let (_, _, text1) = find_item(&m1, "2026-12-30 19:00").unwrap();
    let (ok, said) = add_job(&w.q, &text1, "refactor", false);
    assert!(ok, "{said}");
    w.q.park(
        "refactor",
        "remove-or-harden-useless-tests-in-prw-wi",
        "false positives",
    )
    .unwrap();
    assert_eq!(files(&w.q, "refactor"), Vec::<String>::new());

    let (ok, said) = add_job(&w.q, &text1, "refactor", false);
    assert!(!ok && said.contains("already parked"), "{said}");
    assert_eq!(files(&w.q, "refactor"), Vec::<String>::new());

    let m2 = measure(Kind::UselessTests, "prw-core", 3);
    let (_, _, text2) = find_item(&m2, "2026-12-30 19:00").unwrap();
    let (ok, said) = add_job(&w.q, &text2, "refactor", false);
    assert!(ok, "{said}");
    w.q.later(
        "refactor",
        "remove-or-harden-useless-tests-in-prw-co",
        "waiting",
    )
    .unwrap();
    assert_eq!(files(&w.q, "refactor"), Vec::<String>::new());

    let (ok, said) = add_job(&w.q, &text2, "refactor", false);
    assert!(!ok && said.contains("already waiting"), "{said}");
    assert_eq!(files(&w.q, "refactor"), Vec::<String>::new());

    let m3 = measure(Kind::UselessTests, "prw-ui", 2);
    let (_, _, text3) = find_item(&m3, "2026-12-30 19:00").unwrap();
    let waiting_dir = w.q.pairs.root.join("waiting/refactor");
    fs::create_dir_all(&waiting_dir).unwrap();
    fs::write(waiting_dir.join("remove-ui.item"), &text3).unwrap();
    let (ok, said) = add_job(&w.q, &text3, "refactor", false);
    assert!(!ok && said.contains("already waiting"), "{said}");
    assert_eq!(files(&w.q, "refactor"), Vec::<String>::new());
}
