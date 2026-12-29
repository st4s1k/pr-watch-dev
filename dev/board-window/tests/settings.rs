use crate::common::{keychain, Tools};
use prw_dev::cmds::setsetting::SetSetting;
use prw_dev::reader::agy::{self, AgyCatalog};
use prw_dev::reader::settings::{self, Settings, Source};
use prw_dev::reader::sources::{Pool, Step, Way};
use prw_dev::reader::Kept;
use prw_dev::session::settingsline::SettingsLine;
use serde_json::{json, Value};

const CLAUDE_SUB: Step = Step::Agy(Pool::Claude, Way::Subscription);
const GEMINI_SUB: Step = Step::Agy(Pool::Gemini, Way::Subscription);

fn put(t: &Tools, body: &Value) {
    t.file("state/sessions.json", &body.to_string());
}

fn read_in(t: &Tools) -> Settings {
    let home = t.path().join("home");
    settings::read(
        &mut Kept::default(),
        &t.path().join("state"),
        &t.path().join("sessions"),
        &home,
    )
}

#[test]
fn a_source_set_to_antigravity_marks_the_list_stale() {
    let t = Tools::new("set-agy-stale");
    let state = t.path().join("state");
    let now = 1_800_000_000;
    t.file("state/sessions.json", "{}");
    agy::keep_read(t.path(), Ok(AgyCatalog::fallback("")), now);
    let set = |part: &str, value: &str| {
        SetSetting::run(t.path(), &["docsweep", part, value].map(String::from), true).unwrap()
    };
    set("source", "subscription");
    set("model", "sonnet");
    assert!(
        !agy::stale(&state, now + 60),
        "no other change reads agy again"
    );
    set("source", "antigravity");
    assert!(
        agy::stale(&state, now + 60),
        "its pickers now list agy's models: read again"
    );
    assert_eq!(read_in(&t).jobs["docsweep"].source, Ok(Source::Antigravity));
    assert_eq!(
        read_in(&t).agy.names().len(),
        4,
        "the kept list stays until the new read"
    );
    set("model", "gemini-3.8-flash");
    assert_eq!(
        read_in(&t).jobs["docsweep"].model,
        Ok("gemini-3.8-flash".into()),
        "agy's value is stored whole"
    );
}

#[test]
fn set_setting_order_removes_the_key() {
    let t = Tools::new("set-order-set");
    put(
        &t,
        &json!({"tools": {"source": "antigravity", "workflows": true}, "docsweep": {"model": "sonnet", "source": "api"}}),
    );
    let args = |list: &[&str]| {
        list.iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
    };
    SetSetting::run(t.path(), &args(&["tools", "source", "order"]), false).unwrap();
    SetSetting::run(t.path(), &args(&["docsweep", "source", "order"]), false).unwrap();
    let all: Value = serde_json::from_str(
        &std::fs::read_to_string(t.path().join("state/sessions.json")).unwrap(),
    )
    .unwrap();
    assert!(
        all["tools"].get("source").is_none() && all["docsweep"].get("source").is_none(),
        "{all}"
    );
    assert_eq!(
        (
            all["tools"]["workflows"].clone(),
            all["docsweep"]["model"].clone()
        ),
        (json!(true), json!("sonnet"))
    );
    assert_eq!(read_in(&t).lanes["tools"].source, Ok(Source::Order));
    SetSetting::run(t.path(), &args(&["tools", "build.model", "opus"]), false).unwrap();
    SetSetting::run(t.path(), &args(&["docsweep", "effort", "low"]), false).unwrap();
    let all: Value = serde_json::from_str(
        &std::fs::read_to_string(t.path().join("state/sessions.json")).unwrap(),
    )
    .unwrap();
    assert!(
        all["tools"].get("source").is_none() && all["docsweep"].get("source").is_none(),
        "{all}"
    );
    SetSetting::run(t.path(), &args(&["tools", "source", "api"]), false).unwrap();
    assert_eq!(read_in(&t).lanes["tools"].source, Ok(Source::Api));
}

#[test]
fn settings_source_of_an_order_row_is_its_first_ready_step() {
    let t = Tools::new("set-order-first");
    keychain(t.path(), true);
    let asked = |lane: &str| vec![lane.to_string(), "--source".to_string()];
    let first = || SettingsLine::at(t.path(), &asked("tools"));
    assert_eq!(first(), "subscription");
    t.file("state/antigravity.on", "x");
    assert_eq!(first(), "antigravity");
    t.file("state/api-key.on", "x");
    assert_eq!(first(), "antigravity");
    std::fs::remove_file(t.path().join("state/antigravity.on")).unwrap();
    assert_eq!(
        first(),
        "subscription",
        "the default order puts the subscription before the credit"
    );
    t.file(
        "state/sources.json",
        r#"{"plan":["api","subscription"],"build":["api","subscription"],"order_version":2}"#,
    );
    assert_eq!(first(), "api");
    t.file(
        "state/api-credit.json",
        &json!({"used_up_at": jiff::Timestamp::now().to_string()}).to_string(),
    );
    assert_eq!(first(), "subscription");
}

#[test]
fn an_old_quota_read_holds_no_step_back() {
    let t = Tools::new("set-order-low");
    keychain(t.path(), true);
    t.file("state/antigravity.on", "x");
    let asked = ["tools", "--stage", "build", "--source"].map(String::from);
    let out = "Gemini Models\tWeekly Limit Remaining\t0%\t2026-11-30T16:41:42Z\n";
    t.file(
        "state/.progress-quota.json",
        &json!({"at": jiff::Timestamp::now().as_second(), "ok": true, "out": out}).to_string(),
    );
    assert_eq!(SettingsLine::at(t.path(), &asked), "antigravity");
}

#[test]
fn set_setting_refuses_claude_only_on_antigravity_and_unlisted_agy_effort() {
    let t = Tools::new("set-refuse-agy");
    put(
        &t,
        &json!({
            "tools": {"source": "antigravity"},
            "bugs": {"source": "api"}
        }),
    );
    let args = |list: &[&str]| {
        list.iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert!(SetSetting::run(t.path(), &args(&["tools", "workflows", "true"]), false).is_err());
    assert!(SetSetting::run(t.path(), &args(&["tools", "runs_on", "cloud"]), false).is_err());
    assert!(SetSetting::run(t.path(), &args(&["bugs", "runs_on", "cloud"]), false).is_err());
    assert!(SetSetting::run(
        t.path(),
        &args(&["by-size", GEMINI_SUB.word(), "build", "XL", "effort", "max"]),
        false
    )
    .is_err());
    assert!(SetSetting::run(
        t.path(),
        &args(&["groom", CLAUDE_SUB.word(), "effort", "max"]),
        false
    )
    .is_err());
}

#[test]
fn set_setting_over_unparseable_sessions_json_refuses_and_writes_nothing() {
    let t = Tools::new("set-broken-json");
    t.file("state/sessions.json", "{");
    let err = SetSetting::run(
        t.path(),
        &["docsweep", "model", "sonnet"].map(String::from),
        true,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("sessions.json"),
        "unexpected error: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(t.path().join("state/sessions.json")).unwrap(),
        "{"
    );
    let log = std::fs::read_to_string(t.path().join("state/runner.log")).unwrap_or_default();
    assert!(!log.contains("setting: "), "unexpected log: {log}");
}

#[test]
fn set_setting_over_non_object_sessions_json_refuses_and_writes_nothing() {
    let t = Tools::new("set-non-object-json");
    t.file("state/sessions.json", "[1]");
    let err = SetSetting::run(
        t.path(),
        &["docsweep", "model", "sonnet"].map(String::from),
        true,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("sessions.json"),
        "unexpected error: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(t.path().join("state/sessions.json")).unwrap(),
        "[1]"
    );
    let log = std::fs::read_to_string(t.path().join("state/runner.log")).unwrap_or_default();
    assert!(!log.contains("setting: "), "unexpected log: {log}");
}

#[test]
fn set_setting_with_missing_sessions_json_writes_the_file() {
    let t = Tools::new("set-missing-json");
    SetSetting::run(
        t.path(),
        &["docsweep", "model", "sonnet"].map(String::from),
        true,
    )
    .unwrap();
    let written = std::fs::read_to_string(t.path().join("state/sessions.json")).unwrap();
    let parsed: Value = serde_json::from_str(&written).unwrap();
    assert!(parsed.is_object(), "expected object: {written}");
}
