mod slept;
mod world;

use crate::common::Tools;
use prw_dev::reader::procs::{ps_lines, Proc};
use prw_dev::reader::testsjob::{self, FailedTest, Outcome, Queued, TestsJob};
use prw_dev::reader::Kept;
use prw_dev::testsjob::state::{JobFile, Step};
use prw_dev::Error;
use serde_json::json;

const JOB: &str = "  400     1    10:00 /x/board-window/target/release/prw-dev run tests\n";

fn job_at(t: &Tools, file: &serde_json::Value, latest: &str) -> TestsJob {
    t.file("state/tests-job.json", &file.to_string());
    let table: Result<Vec<Proc>, Error> = Ok(ps_lines(JOB));
    let now = jiff::civil::date(2026, 10, 7)
        .at(10, 50, 0, 0)
        .to_zoned(jiff::tz::TimeZone::system())
        .unwrap()
        .timestamp();
    let around = testsjob::Around {
        now,
        runs: &[],
        latest,
        failing_now: 0,
        rerunning: None,
    };
    testsjob::read_at(
        &mut Kept::default(),
        &t.path().join("state/tests-job.json"),
        &[],
        &table,
        &around,
    )
    .unwrap()
}

#[test]
fn a_run_where_only_page_tests_failed_names_them_and_says_so() {
    let now = jiff::civil::date(2026, 10, 7)
        .at(10, 45, 0, 0)
        .to_zoned(jiff::tz::TimeZone::system())
        .unwrap();
    let page = "prw::testsuite::chrome::ui_kit::the_ui_kit_renders_clean_in_every_theme";
    let running = JobFile::next(&json!(null), Step::Running, "main 16df480", "nightly", &now);
    assert_eq!(running["pages"], json!(null));
    let file = JobFile::next(&running, Step::Pages, "main 16df480", page, &now);
    assert_eq!(
        (&file["state"], &file["failed"], &file["pages"]),
        (&json!("failed"), &json!([page]), &json!(true))
    );
    let got = job_at(&Tools::new("pagesonly"), &file, "");
    assert_eq!(
        (got.result, got.pages, got.failed),
        (
            Some(Outcome::Failed),
            true,
            vec![FailedTest {
                test: page.into(),
                error: String::new(),
                queued: Queued::No,
            }]
        )
    );
    let again = JobFile::next(&file, Step::Running, "main 2222222", "nightly", &now);
    assert_eq!(again["pages"], json!(null), "a new run starts clean");
    let real = JobFile::next(
        &running,
        Step::Failed,
        "main 16df480",
        "prw::testsuite::status::the_x",
        &now,
    );
    assert!(!job_at(&Tools::new("realfail"), &real, "").pages);
}
