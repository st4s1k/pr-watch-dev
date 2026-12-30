use crate::common::Tools;
use prw_dev::cmds::autopick::{
    apply_pick, parse_args, parse_response, start_with, undo_pick, PickTarget, AUTO_PICK_FILE,
};
use prw_dev::control::SessionHost;
use prw_dev::reader::agy::AgyCatalog;
use prw_dev::reader::settings::{self, AutoScaleConfig};
use prw_dev::reader::sources::{Pool, Step, Way};
use prw_dev::reader::Kept;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::fs;

const GEMINI_SUB: Step = Step::Agy(Pool::Gemini, Way::Subscription);

fn sample_catalog() -> AgyCatalog {
    AgyCatalog::from_models(
        "gemini-4-neon-low\tGemini 4 Neon (Low)\n\
         gemini-4-neon-medium\tGemini 4 Neon (Medium)\n\
         gemini-4-neon-high\tGemini 4 Neon (High)\n\
         gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n\
         gemini-4-carbon-high\tGemini 4 Carbon (High)\n\
         claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
         claude-sonnet-5-5-medium\tClaude Sonnet 5.5 (Medium)\n",
    )
    .unwrap()
}

fn read_settings(t: &Tools) -> settings::Settings {
    settings::read(
        &mut Kept::default(),
        &t.path().join("state"),
        &t.path().join("sessions"),
        &t.path().join("home"),
    )
}

#[derive(Default)]
struct FakeHost {
    running: RefCell<Vec<String>>,
    started: RefCell<Vec<(String, String)>>,
}

impl SessionHost for FakeHost {
    fn has(&self, name: &str) -> bool {
        self.running.borrow().iter().any(|n| n == name)
    }

    fn start(&self, name: &str, command: &str) {
        self.running.borrow_mut().push(name.to_string());
        self.started
            .borrow_mut()
            .push((name.to_string(), command.to_string()));
    }

    fn kill(&self, name: &str) {
        self.running.borrow_mut().retain(|n| n != name);
    }

    fn list(&self) -> Vec<String> {
        self.running.borrow().clone()
    }
}

#[test]
fn parser_rejects_unknown_models_bad_efforts_review_sonnet_and_wrong_tabs() {
    let cat = sample_catalog();

    let bad_review = json!({
        "tab": "by-size",
        "source": "subscription",
        "reason": "test",
        "cells": {
            "review": { "M": { "model": "sonnet", "effort": "medium" } }
        }
    })
    .to_string();
    assert!(parse_response(&PickTarget::BySize(Step::Subscription), &bad_review, &cat).is_err());

    let bad_model = json!({
        "tab": "by-size",
        "source": GEMINI_SUB.word(),
        "cells": {
            "plan": { "M": { "model": "gemini-99-fake", "effort": "high" } }
        }
    })
    .to_string();
    assert!(parse_response(&PickTarget::BySize(GEMINI_SUB), &bad_model, &cat).is_err());

    let bad_effort = json!({
        "tab": "by-size",
        "source": GEMINI_SUB.word(),
        "cells": {
            "plan": { "L": { "model": "gemini-4-carbon", "effort": "xhigh" } }
        }
    })
    .to_string();
    assert!(parse_response(&PickTarget::BySize(GEMINI_SUB), &bad_effort, &cat).is_err());

    let touches_sources = json!({
        "tab": "by-size",
        "source": "subscription",
        "sources": ["api"],
        "cells": {
            "plan": { "S": { "model": "sonnet", "effort": "medium" } }
        }
    })
    .to_string();
    assert!(parse_response(
        &PickTarget::BySize(Step::Subscription),
        &touches_sources,
        &cat
    )
    .is_err());

    let wrong_tab = json!({
        "tab": "jobs",
        "source": "subscription",
        "cells": {
            "plan": { "S": { "model": "sonnet", "effort": "medium" } }
        }
    })
    .to_string();
    assert!(parse_response(&PickTarget::BySize(Step::Subscription), &wrong_tab, &cat).is_err());

    assert!(parse_args(&["sources".into()]).is_err());

    let bad_autoscale_cap = json!({
        "tab": "autoscale",
        "autoScale": {
            "maxWorkers": 4,
            "maxPerLane": 6,
            "scaleUpLoad": 2.0,
            "scaleDownLoad": 3.5,
            "minDiskGb": 25.0,
            "priorityOrder": ["bugs", "tests", "app", "tools", "refactor"]
        }
    })
    .to_string();
    assert!(parse_response(&PickTarget::AutoScale, &bad_autoscale_cap, &cat).is_err());

    let bad_autoscale_gap = json!({
        "tab": "autoscale",
        "autoScale": {
            "maxWorkers": 8,
            "maxPerLane": 4,
            "scaleUpLoad": 2.5,
            "scaleDownLoad": 2.8,
            "minDiskGb": 25.0,
            "priorityOrder": ["bugs", "tests", "app", "tools", "refactor"]
        }
    })
    .to_string();
    assert!(parse_response(&PickTarget::AutoScale, &bad_autoscale_gap, &cat).is_err());
}

#[test]
fn apply_and_undo_restore_exact_target_without_touching_others_or_sources() {
    let t = Tools::new("autopick-undo");
    let sources_body =
        json!({"plan": ["subscription", "api"], "build": ["subscription"]}).to_string();
    t.file("state/sources.json", &sources_body);
    t.file(
        "state/sessions.json",
        &json!({
            "bySize": {
                "subscription": {
                    "plan": { "S": { "model": "sonnet", "effort": "low" } }
                },
                "api": {
                    "plan": { "S": { "model": "opus", "effort": "high" } }
                }
            },
            "groom": {
                "sources": {
                    "subscription": { "model": "opus", "effort": "high" }
                }
            }
        })
        .to_string(),
    );

    let cat = sample_catalog();
    let target = PickTarget::BySize(Step::Subscription);
    let raw = format!(
        "```json\n{}\n```\nREADY auto-pick",
        json!({
            "tab": "by-size",
            "source": "subscription",
            "reason": "raised S plan",
            "cells": {
                "plan": { "S": { "model": "opus", "effort": "high" } }
            }
        })
    );
    let pick = parse_response(&target, &raw, &cat).unwrap();
    let summary = apply_pick(t.path(), &target, &pick, true).unwrap();
    assert!(summary.contains("Updated 1 cells for Claude subscription"));

    let after = read_settings(&t);
    assert_eq!(
        after.by_size.cell("subscription", "plan", "S"),
        ("opus".into(), "high".into())
    );
    assert_eq!(
        after.by_size.cell("api", "plan", "S"),
        ("opus".into(), "high".into())
    );
    assert_eq!(
        after.jobs["groom"].cell("subscription"),
        ("opus".into(), "high".into())
    );
    assert_eq!(
        fs::read_to_string(t.path().join("state/sources.json")).unwrap(),
        sources_body
    );

    let restored = undo_pick(t.path(), &target, true).unwrap();
    assert!(restored.contains("Restored previous settings"));
    let back = read_settings(&t);
    assert_eq!(
        back.by_size.cell("subscription", "plan", "S"),
        ("sonnet".into(), "low".into())
    );
    assert_eq!(
        back.by_size.cell("api", "plan", "S"),
        ("opus".into(), "high".into())
    );
    assert_eq!(
        fs::read_to_string(t.path().join("state/sources.json")).unwrap(),
        sources_body
    );

    assert!(undo_pick(t.path(), &target, true).is_err());
}

#[test]
fn apply_and_undo_autoscale_restores_prior_config() {
    let t = Tools::new("autopick-autoscale-undo");
    let cat = sample_catalog();
    let raw = json!({
        "tab": "autoscale",
        "reason": "tuned for 12 cores",
        "autoScale": {
            "maxWorkers": 10,
            "maxPerLane": 5,
            "scaleUpLoad": 2.0,
            "scaleDownLoad": 4.0,
            "minDiskGb": 30.0,
            "priorityOrder": ["tests", "bugs", "app", "tools", "refactor"]
        }
    })
    .to_string();
    let pick = parse_response(&PickTarget::AutoScale, &raw, &cat).unwrap();
    apply_pick(t.path(), &PickTarget::AutoScale, &pick, true).unwrap();

    let after = read_settings(&t).auto_scale;
    assert_eq!(after.max_workers, 10);
    assert_eq!(after.max_per_lane, 5);
    assert_eq!(after.priority_order[0], "tests");

    undo_pick(t.path(), &PickTarget::AutoScale, true).unwrap();
    assert_eq!(read_settings(&t).auto_scale, AutoScaleConfig::default());
}

#[test]
fn start_with_launches_visible_session_and_refuses_overlap() {
    let t = Tools::new("autopick-host");
    let host = FakeHost::default();
    let args = vec![
        "by-size".into(),
        "--source".into(),
        GEMINI_SUB.word().into(),
    ];
    let said = start_with(t.path(), &args, true, &host).unwrap();
    assert_eq!(said, "started pr-watch-auto-pick-by-size");
    assert_eq!(host.started.borrow().len(), 1);
    assert_eq!(host.started.borrow()[0].0, "pr-watch-auto-pick-by-size");
    assert!(host.started.borrow()[0]
        .1
        .contains("run auto-pick by-size --source antigravity-gemini-subscription --run"));

    let state: Value = serde_json::from_str(
        &fs::read_to_string(t.path().join("state").join(AUTO_PICK_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        state["entries"]["by-size:antigravity-gemini-subscription"]["running"],
        true
    );

    assert!(start_with(t.path(), &args, true, &host).is_err());
}
