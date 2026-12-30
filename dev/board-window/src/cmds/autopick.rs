use super::devhome::DevHome;
use super::files::{object, pretty, put_unique, say, strict_object, with_lock};
use super::optimizer::scorecard::SCORECARD_FILE;
use super::refactorfind::read_answer_for;
use super::setsetting::{SetSetting, RUNNERS};
use crate::buildsdisk::BuildsDisk;
use crate::control::SessionHost;
use crate::diskfull::DiskFull;
use crate::error::Error;
use crate::program::{Program, PROGRAM};
use crate::reader::agy::{self, AgyCatalog};
use crate::reader::settings::{
    by_size, by_size_defaults, cell_model, job, lane, model_ok, review_model, sizes_json,
    AutoScaleConfig, BY_SIZE, JOB_EFFORTS, JOB_SETTINGS, LANES, SIZE_EFFORTS,
};
use crate::reader::sources::{Pool, Step};
use crate::session::agy::Agy;
use crate::session::chain::Chain;
use crate::session::cmd::SessionCmd;
use crate::session::flags::Flags;
use crate::session::Opts;
use crate::watchdog::autoscale::AutoScale;
use jiff::Timestamp;
pub use prw_dev_reader::cmds::autopick::{
    session_name_for, AutoPickEntry, AutoPickState, AUTO_PICK_FILE, AUTO_PICK_PREFIX,
    AUTO_PICK_TABS,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;

pub const ARGS: &str = "[undo] <by-size|jobs|runners|autoscale> [--source <source word>] [--run]";
pub const HELP: &str = "runs a visible AI session to pick models, efforts, or Auto-scale rules for one Build settings tab (never Sources), saving a snapshot for one-click undo. undo restores the previous snapshot for that tab.";
const USAGE: &str =
    "usage: prw-dev run auto-pick [undo] <by-size|jobs|runners|autoscale> [--source <source word>]";
const RUNNER_EFFORTS: [&str; 7] = [
    "by-size", "default", "low", "medium", "high", "xhigh", "max",
];
const FORBIDDEN_TOP_KEYS: [&str; 3] = ["sources", "order", "orders"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickTarget {
    BySize(Step),
    Jobs(Step),
    Runners,
    AutoScale,
}

impl PickTarget {
    pub fn tab(&self) -> &'static str {
        match self {
            PickTarget::BySize(_) => "by-size",
            PickTarget::Jobs(_) => "jobs",
            PickTarget::Runners => "runners",
            PickTarget::AutoScale => "autoscale",
        }
    }

    pub fn source(&self) -> Option<Step> {
        match self {
            PickTarget::BySize(step) | PickTarget::Jobs(step) => Some(*step),
            PickTarget::Runners | PickTarget::AutoScale => None,
        }
    }

    pub fn source_word(&self) -> Option<&'static str> {
        self.source().as_ref().map(Step::word)
    }

    pub fn label(&self) -> String {
        match self {
            PickTarget::BySize(step) => format!("By size ({})", step.label()),
            PickTarget::Jobs(step) => format!("Jobs ({})", step.label()),
            PickTarget::Runners => "Runners".to_string(),
            PickTarget::AutoScale => "Auto-scale workers".to_string(),
        }
    }

    pub fn session_name(&self) -> String {
        session_name_for(self.tab())
    }

    pub fn state_key(&self) -> String {
        AutoPickState::key(self.tab(), self.source_word())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PickEdit {
    BySize {
        word: String,
        stage: String,
        size: String,
        model: String,
        effort: String,
    },
    Job {
        key: String,
        word: String,
        model: String,
        effort: String,
    },
    Runner {
        runner: String,
        stage: String,
        model: String,
        effort: String,
    },
    AutoScale(AutoScaleConfig),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedPick {
    pub edits: Vec<PickEdit>,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedArgs {
    pub undo: bool,
    pub execute: bool,
    pub target: PickTarget,
}

pub fn parse_args(args: &[String]) -> Result<ParsedArgs, Error> {
    let mut i = 0;
    let undo = args.first().is_some_and(|s| s == "undo");
    if undo {
        i += 1;
    }
    let Some(tab) = args.get(i).map(String::as_str) else {
        return Err(Error::Usage(USAGE.to_string()));
    };
    if !AUTO_PICK_TABS.contains(&tab) {
        return Err(Error::Refused(format!(
            "auto-pick: unsupported tab \"{tab}\" (expected by-size, jobs, runners, or autoscale; Sources is manual only)"
        )));
    }
    i += 1;
    let mut source_word: Option<&str> = None;
    let mut execute = false;
    while i < args.len() {
        match args[i].as_str() {
            "--source" => {
                let Some(word) = args.get(i + 1).map(String::as_str) else {
                    return Err(Error::Usage(USAGE.to_string()));
                };
                source_word = Some(word);
                i += 2;
            }
            "--run" => {
                execute = true;
                i += 1;
            }
            other => {
                return Err(Error::Usage(format!(
                    "auto-pick: unexpected argument \"{other}\"\n{USAGE}"
                )));
            }
        }
    }
    if undo && execute {
        return Err(Error::Usage(USAGE.to_string()));
    }
    let target = match tab {
        "by-size" => PickTarget::BySize(parse_source_step(source_word)?),
        "jobs" => PickTarget::Jobs(parse_source_step(source_word)?),
        "runners" => PickTarget::Runners,
        "autoscale" => PickTarget::AutoScale,
        _ => return Err(Error::Usage(USAGE.to_string())),
    };
    Ok(ParsedArgs {
        undo,
        execute,
        target,
    })
}

fn parse_source_step(word: Option<&str>) -> Result<Step, Error> {
    let Some(word) = word else {
        return Ok(Step::Subscription);
    };
    Step::ALL
        .into_iter()
        .find(|step| step.word() == word)
        .ok_or_else(|| Error::Refused(format!("auto-pick: unknown source \"{word}\"")))
}

fn state_path(tools: &Path) -> std::path::PathBuf {
    DevHome::of(tools).join("state").join(AUTO_PICK_FILE)
}

fn state_lock(tools: &Path) -> std::path::PathBuf {
    DevHome::of(tools)
        .join("state")
        .join(format!("{AUTO_PICK_FILE}.lock"))
}

fn edit_state<T>(tools: &Path, f: impl FnOnce(&mut AutoPickState) -> T) -> Result<T, Error> {
    let path = state_path(tools);
    let lock = state_lock(tools);
    with_lock(&lock, || {
        let mut state = AutoPickState::read(&path);
        let out = f(&mut state);
        put_unique(&path, &state.to_json())?;
        Ok(out)
    })?
}

fn agy_effort_allowed(cat: &AgyCatalog, model: &str, effort: &str) -> bool {
    match cat.efforts_of(model) {
        Some(list) => list.iter().any(|e| e == effort),
        None => ["low", "medium", "high", "xhigh"].contains(&effort),
    }
}

fn extract_json_object(raw: &str) -> Result<Map<String, Value>, Error> {
    let trimmed = raw.trim();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return Ok(map);
    }
    let mut best: Option<Map<String, Value>> = None;
    for chunk in trimmed.split("```") {
        let candidate = chunk
            .trim()
            .strip_prefix("json")
            .map_or(chunk.trim(), str::trim);
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(candidate) {
            best = Some(map);
        }
    }
    if let Some(map) = best {
        return Ok(map);
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if start < end {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&trimmed[start..=end]) {
                return Ok(map);
            }
        }
    }
    Err(Error::Refused(
        "auto-pick: response did not contain a valid JSON object".to_string(),
    ))
}

fn check_no_forbidden_keys(map: &Map<String, Value>, allowed: &[&str]) -> Result<(), Error> {
    for key in map.keys() {
        if FORBIDDEN_TOP_KEYS.contains(&key.as_str()) {
            return Err(Error::Refused(format!(
                "auto-pick: refused edit to \"{key}\" (Sources is manual only)"
            )));
        }
        if !allowed.contains(&key.as_str()) {
            return Err(Error::Refused(format!(
                "auto-pick: unexpected field \"{key}\" for target tab"
            )));
        }
    }
    Ok(())
}

fn check_tab_header(map: &Map<String, Value>, target: &PickTarget) -> Result<(), Error> {
    if let Some(tab) = map.get("tab").and_then(Value::as_str) {
        if tab != target.tab() {
            return Err(Error::Refused(format!(
                "auto-pick: response targets \"{tab}\", expected \"{}\"",
                target.tab()
            )));
        }
    }
    if let (Some(want), Some(got)) = (
        target.source_word(),
        map.get("source").and_then(Value::as_str),
    ) {
        if got != want {
            return Err(Error::Refused(format!(
                "auto-pick: response targets source \"{got}\", expected \"{want}\""
            )));
        }
    }
    Ok(())
}

fn validate_model_and_effort_for_source(
    step: Step,
    stage_or_job: &str,
    model: &str,
    effort: &str,
    cat: &AgyCatalog,
    is_by_size: bool,
) -> Result<(), Error> {
    if is_by_size {
        if stage_or_job == "review" && !review_model(model) {
            return Err(Error::Refused(format!(
                "auto-pick: review model \"{model}\" is not allowed"
            )));
        }
        if !cell_model(stage_or_job, model) {
            return Err(Error::Refused(format!(
                "auto-pick: invalid model \"{model}\" for {stage_or_job}"
            )));
        }
        if !SIZE_EFFORTS.contains(&effort) {
            return Err(Error::Refused(format!(
                "auto-pick: invalid effort \"{effort}\" for {stage_or_job}"
            )));
        }
    } else {
        if !model_ok(model) || model == BY_SIZE {
            return Err(Error::Refused(format!(
                "auto-pick: invalid job model \"{model}\" for {stage_or_job}"
            )));
        }
        if !JOB_EFFORTS.contains(&effort) {
            return Err(Error::Refused(format!(
                "auto-pick: invalid job effort \"{effort}\" for {stage_or_job}"
            )));
        }
    }
    match step {
        Step::Agy(..) => {
            if !Chain::offers(&step, model, cat) {
                return Err(Error::Refused(format!(
                    "auto-pick: {} does not offer model \"{model}\"",
                    step.label()
                )));
            }
            if !agy_effort_allowed(cat, model, effort) {
                return Err(Error::Refused(format!(
                    "auto-pick: model \"{model}\" does not support effort \"{effort}\""
                )));
            }
        }
        _ => {
            if Agy::is_gemini(model) {
                return Err(Error::Refused(format!(
                    "auto-pick: {} does not accept Gemini model \"{model}\"",
                    step.label()
                )));
            }
        }
    }
    Ok(())
}

pub fn parse_response(
    target: &PickTarget,
    raw: &str,
    cat: &AgyCatalog,
) -> Result<ValidatedPick, Error> {
    let map = extract_json_object(raw)?;
    check_tab_header(&map, target)?;
    let reason = map
        .get("reason")
        .or_else(|| map.get("summary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("matched current catalog")
        .to_string();
    match target {
        PickTarget::BySize(step) => {
            check_no_forbidden_keys(&map, &["tab", "source", "reason", "summary", "cells"])?;
            let cells = map
                .get("cells")
                .and_then(Value::as_object)
                .ok_or_else(|| Error::Refused("auto-pick: missing cells object".to_string()))?;
            let mut edits = Vec::new();
            for (stage, sizes_val) in cells {
                if !["plan", "build", "review"].contains(&stage.as_str()) {
                    return Err(Error::Refused(format!(
                        "auto-pick: unknown by-size stage \"{stage}\""
                    )));
                }
                let sizes = sizes_val.as_object().ok_or_else(|| {
                    Error::Refused(format!("auto-pick: stage \"{stage}\" must be an object"))
                })?;
                let allowed_sizes: Vec<&str> =
                    by_size_defaults(stage).iter().map(|row| row.size).collect();
                for (size, cell) in sizes {
                    if !allowed_sizes.contains(&size.as_str()) {
                        return Err(Error::Refused(format!(
                            "auto-pick: size \"{size}\" is invalid for {stage}"
                        )));
                    }
                    let model = cell.get("model").and_then(Value::as_str).ok_or_else(|| {
                        Error::Refused(format!("auto-pick: missing model for {stage} {size}"))
                    })?;
                    let effort = cell.get("effort").and_then(Value::as_str).ok_or_else(|| {
                        Error::Refused(format!("auto-pick: missing effort for {stage} {size}"))
                    })?;
                    validate_model_and_effort_for_source(*step, stage, model, effort, cat, true)?;
                    edits.push(PickEdit::BySize {
                        word: step.word().to_string(),
                        stage: stage.clone(),
                        size: size.clone(),
                        model: model.to_string(),
                        effort: effort.to_string(),
                    });
                }
            }
            if edits.is_empty() {
                return Err(Error::Refused("auto-pick: no cells to update".to_string()));
            }
            let summary = format!(
                "Updated {} cells for {} — {reason}",
                edits.len(),
                step.label()
            );
            Ok(ValidatedPick { edits, summary })
        }
        PickTarget::Jobs(step) => {
            check_no_forbidden_keys(&map, &["tab", "source", "reason", "summary", "jobs"])?;
            let jobs = map
                .get("jobs")
                .and_then(Value::as_object)
                .ok_or_else(|| Error::Refused("auto-pick: missing jobs object".to_string()))?;
            let mut edits = Vec::new();
            for (key, cell) in jobs {
                if !JOB_SETTINGS.iter().any(|(k, ..)| k == key) {
                    return Err(Error::Refused(format!(
                        "auto-pick: unknown job key \"{key}\""
                    )));
                }
                let model = cell
                    .get("model")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::Refused(format!("auto-pick: missing model for {key}")))?;
                let effort = cell.get("effort").and_then(Value::as_str).ok_or_else(|| {
                    Error::Refused(format!("auto-pick: missing effort for {key}"))
                })?;
                validate_model_and_effort_for_source(*step, key, model, effort, cat, false)?;
                edits.push(PickEdit::Job {
                    key: key.clone(),
                    word: step.word().to_string(),
                    model: model.to_string(),
                    effort: effort.to_string(),
                });
            }
            if edits.is_empty() {
                return Err(Error::Refused("auto-pick: no jobs to update".to_string()));
            }
            let summary = format!(
                "Updated {} cells for {} — {reason}",
                edits.len(),
                step.label()
            );
            Ok(ValidatedPick { edits, summary })
        }
        PickTarget::Runners => {
            check_no_forbidden_keys(&map, &["tab", "reason", "summary", "runners"])?;
            let runners = map
                .get("runners")
                .and_then(Value::as_object)
                .ok_or_else(|| Error::Refused("auto-pick: missing runners object".to_string()))?;
            let mut edits = Vec::new();
            for (runner, stages_val) in runners {
                if !RUNNERS.contains(&runner.as_str()) {
                    return Err(Error::Refused(format!(
                        "auto-pick: unknown runner \"{runner}\""
                    )));
                }
                let stages = stages_val.as_object().ok_or_else(|| {
                    Error::Refused(format!("auto-pick: runner \"{runner}\" must be an object"))
                })?;
                for (stage, cell) in stages {
                    if !["plan", "build"].contains(&stage.as_str()) {
                        return Err(Error::Refused(format!(
                            "auto-pick: invalid runner stage \"{stage}\" for {runner}"
                        )));
                    }
                    let model = cell.get("model").and_then(Value::as_str).ok_or_else(|| {
                        Error::Refused(format!("auto-pick: missing model for {runner} {stage}"))
                    })?;
                    let effort = cell.get("effort").and_then(Value::as_str).ok_or_else(|| {
                        Error::Refused(format!("auto-pick: missing effort for {runner} {stage}"))
                    })?;
                    if model != BY_SIZE && !model_ok(model) {
                        return Err(Error::Refused(format!(
                            "auto-pick: invalid model \"{model}\" for {runner} {stage}"
                        )));
                    }
                    if model != BY_SIZE && Agy::is_gemini(model) && !cat.lists(model) {
                        return Err(Error::Refused(format!(
                            "auto-pick: unknown Gemini model \"{model}\" for {runner} {stage}"
                        )));
                    }
                    if !RUNNER_EFFORTS.contains(&effort) {
                        return Err(Error::Refused(format!(
                            "auto-pick: invalid effort \"{effort}\" for {runner} {stage}"
                        )));
                    }
                    edits.push(PickEdit::Runner {
                        runner: runner.clone(),
                        stage: stage.clone(),
                        model: model.to_string(),
                        effort: effort.to_string(),
                    });
                }
            }
            if edits.is_empty() {
                return Err(Error::Refused(
                    "auto-pick: no runner stages to update".to_string(),
                ));
            }
            let summary = format!("Updated {} runner stages — {reason}", edits.len());
            Ok(ValidatedPick { edits, summary })
        }
        PickTarget::AutoScale => {
            check_no_forbidden_keys(&map, &["tab", "reason", "summary", "autoScale"])?;
            let raw_cfg = map
                .get("autoScale")
                .and_then(Value::as_object)
                .ok_or_else(|| Error::Refused("auto-pick: missing autoScale object".to_string()))?;
            let wrapper =
                Map::from_iter([("autoScale".to_string(), Value::Object(raw_cfg.clone()))]);
            let cfg = AutoScaleConfig::parse_from(&wrapper)
                .map_err(|why| Error::Refused(format!("auto-pick: {why}")))?;
            if cfg.max_per_lane > cfg.max_workers {
                return Err(Error::Refused(format!(
                    "auto-pick: maxPerLane ({}) exceeds maxWorkers ({})",
                    cfg.max_per_lane, cfg.max_workers
                )));
            }
            if cfg.scale_down_load < cfg.scale_up_load + 0.5 {
                return Err(Error::Refused(format!(
                    "auto-pick: scaleDownLoad ({}) must be at least scaleUpLoad ({}) + 0.5",
                    cfg.scale_down_load, cfg.scale_up_load
                )));
            }
            let summary = format!(
                "Updated auto-scale rules (max {}, per-lane {}, load {:.1}/{:.1}x, disk {:.0} GB) — {reason}",
                cfg.max_workers,
                cfg.max_per_lane,
                cfg.scale_up_load,
                cfg.scale_down_load,
                cfg.min_disk_gb
            );
            Ok(ValidatedPick {
                edits: vec![PickEdit::AutoScale(cfg)],
                summary,
            })
        }
    }
}

fn capture_snapshot(tools: &Path, target: &PickTarget) -> Value {
    let all = object(&DevHome::of(tools).join("state/sessions.json"));
    match target {
        PickTarget::BySize(step) => {
            let full = sizes_json(&by_size(&all));
            full.get(step.word()).cloned().unwrap_or_else(|| json!({}))
        }
        PickTarget::Jobs(step) => {
            let mut out = Map::new();
            for (key, ..) in JOB_SETTINGS {
                let (m, e) = job(&all, key).cell(step.word());
                let saved = all
                    .get(key)
                    .and_then(|v| v.get("sources"))
                    .and_then(|v| v.get(step.word()))
                    .cloned();
                out.insert(
                    key.to_string(),
                    json!({
                        "saved": saved,
                        "resolved": {"model": m, "effort": e},
                    }),
                );
            }
            Value::Object(out)
        }
        PickTarget::Runners => {
            let mut out = Map::new();
            for (idx, runner) in RUNNERS.iter().enumerate() {
                let (key, id) = LANES[idx];
                let got = all
                    .get(id)
                    .or_else(|| all.get(key))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let parsed = lane(&got, id);
                out.insert(
                    (*runner).to_string(),
                    json!({
                        "plan": {
                            "model": parsed.plan.model.as_deref().unwrap_or(BY_SIZE),
                            "effort": parsed.plan.effort.as_deref().unwrap_or(BY_SIZE),
                        },
                        "build": {
                            "model": parsed.build.model.as_deref().unwrap_or(BY_SIZE),
                            "effort": parsed.build.effort.as_deref().unwrap_or(BY_SIZE),
                        },
                    }),
                );
            }
            Value::Object(out)
        }
        PickTarget::AutoScale => AutoScaleConfig::parse_from(&all)
            .unwrap_or_default()
            .to_json(),
    }
}

pub fn apply_pick(
    tools: &Path,
    target: &PickTarget,
    pick: &ValidatedPick,
    board: bool,
) -> Result<String, Error> {
    let before = capture_snapshot(tools, target);
    for edit in &pick.edits {
        match edit {
            PickEdit::BySize {
                word,
                stage,
                size,
                model,
                effort,
            } => {
                SetSetting::run(
                    tools,
                    &[
                        "by-size".into(),
                        word.clone(),
                        stage.clone(),
                        size.clone(),
                        "model".into(),
                        model.clone(),
                    ],
                    board,
                )?;
                SetSetting::run(
                    tools,
                    &[
                        "by-size".into(),
                        word.clone(),
                        stage.clone(),
                        size.clone(),
                        "effort".into(),
                        effort.clone(),
                    ],
                    board,
                )?;
            }
            PickEdit::Job {
                key,
                word,
                model,
                effort,
            } => {
                SetSetting::run(
                    tools,
                    &[key.clone(), word.clone(), "model".into(), model.clone()],
                    board,
                )?;
                SetSetting::run(
                    tools,
                    &[key.clone(), word.clone(), "effort".into(), effort.clone()],
                    board,
                )?;
            }
            PickEdit::Runner {
                runner,
                stage,
                model,
                effort,
            } => {
                SetSetting::run(
                    tools,
                    &[runner.clone(), format!("{stage}.model"), model.clone()],
                    board,
                )?;
                SetSetting::run(
                    tools,
                    &[runner.clone(), format!("{stage}.effort"), effort.clone()],
                    board,
                )?;
            }
            PickEdit::AutoScale(cfg) => {
                SetSetting::apply_auto_scale(tools, cfg, board)?;
            }
        }
    }
    let now = Timestamp::now().as_second();
    edit_state(tools, |state| {
        let entry = state.entry_mut(target.tab(), target.source_word());
        entry.running = false;
        entry.summary.clone_from(&pick.summary);
        entry.has_undo = true;
        entry.snapshot = Some(before);
        entry.updated_at = Some(now);
    })?;
    say(tools, &format!("auto-pick: {}", pick.summary));
    Ok(pick.summary.clone())
}

pub fn undo_pick(tools: &Path, target: &PickTarget, board: bool) -> Result<String, Error> {
    let state = AutoPickState::read(&state_path(tools));
    let snapshot = state
        .entry(target.tab(), target.source_word())
        .filter(|e| e.has_undo)
        .and_then(|e| e.snapshot.clone())
        .ok_or_else(|| {
            Error::Refused(format!("auto-pick: nothing to undo for {}", target.label()))
        })?;
    match target {
        PickTarget::BySize(step) => {
            let file = DevHome::of(tools).join("state/sessions.json");
            let lock = DevHome::of(tools).join("state/sessions.json.lock");
            with_lock(&lock, || {
                let mut all = strict_object(&file, "state/sessions.json")?;
                let mut tables = sizes_json(&by_size(&all));
                tables[step.word()] = snapshot.clone();
                all.insert("bySize".into(), tables);
                put_unique(&file, &(pretty(&Value::Object(all)) + "\n"))
            })??;
        }
        PickTarget::Jobs(step) => {
            let file = DevHome::of(tools).join("state/sessions.json");
            let lock = DevHome::of(tools).join("state/sessions.json.lock");
            let saved_map = snapshot.as_object().cloned().unwrap_or_default();
            with_lock(&lock, || {
                let mut all = strict_object(&file, "state/sessions.json")?;
                for (key, rec) in &saved_map {
                    let saved_cell = rec.get("saved").filter(|v| !v.is_null()).cloned();
                    match saved_cell {
                        Some(cell) => {
                            let mut job_obj = all
                                .get(key)
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            let mut sources = job_obj
                                .get("sources")
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            sources.insert(step.word().into(), cell);
                            job_obj.insert("sources".into(), Value::Object(sources));
                            all.insert(key.clone(), Value::Object(job_obj));
                        }
                        None => {
                            if let Some(job_obj) = all.get_mut(key).and_then(Value::as_object_mut) {
                                if let Some(sources) =
                                    job_obj.get_mut("sources").and_then(Value::as_object_mut)
                                {
                                    sources.remove(step.word());
                                    if sources.is_empty() {
                                        job_obj.remove("sources");
                                    }
                                }
                                if job_obj.is_empty() {
                                    all.remove(key);
                                }
                            }
                        }
                    }
                }
                put_unique(&file, &(pretty(&Value::Object(all)) + "\n"))
            })??;
        }
        PickTarget::Runners => {
            let saved_map = snapshot.as_object().cloned().unwrap_or_default();
            for (runner, stages_val) in &saved_map {
                let Some(stages) = stages_val.as_object() else {
                    continue;
                };
                for stage in ["plan", "build"] {
                    let Some(cell) = stages.get(stage) else {
                        continue;
                    };
                    if let Some(m) = cell.get("model").and_then(Value::as_str) {
                        SetSetting::run(
                            tools,
                            &[runner.clone(), format!("{stage}.model"), m.into()],
                            board,
                        )?;
                    }
                    if let Some(e) = cell.get("effort").and_then(Value::as_str) {
                        SetSetting::run(
                            tools,
                            &[runner.clone(), format!("{stage}.effort"), e.into()],
                            board,
                        )?;
                    }
                }
            }
        }
        PickTarget::AutoScale => {
            let wrapper = Map::from_iter([("autoScale".to_string(), snapshot)]);
            let cfg = AutoScaleConfig::parse_from(&wrapper)?;
            SetSetting::apply_auto_scale(tools, &cfg, board)?;
        }
    }
    let summary = format!("Restored previous settings for {}", target.label());
    let now = Timestamp::now().as_second();
    edit_state(tools, |state| {
        let entry = state.entry_mut(target.tab(), target.source_word());
        entry.running = false;
        entry.summary.clone_from(&summary);
        entry.has_undo = false;
        entry.snapshot = None;
        entry.updated_at = Some(now);
    })?;
    say(tools, &format!("auto-pick: {summary}"));
    Ok(summary)
}

fn build_prompt(tools: &Path, target: &PickTarget) -> String {
    let state_dir = DevHome::of(tools).join("state");
    let cat = agy::cached(
        fs::read_to_string(state_dir.join(agy::FILE))
            .ok()
            .as_deref(),
    );
    let sessions_raw = fs::read_to_string(state_dir.join("sessions.json")).unwrap_or_default();
    let scorecard_raw = fs::read_to_string(state_dir.join(SCORECARD_FILE)).unwrap_or_default();
    let mut catalog_lines = Vec::new();
    for m in cat.of_pool(Pool::Claude).chain(cat.of_pool(Pool::Gemini)) {
        catalog_lines.push(format!(
            "- {} ({}) efforts: {:?}",
            m.value, m.name, m.efforts
        ));
    }
    let catalog_block = if catalog_lines.is_empty() {
        "Claude aliases: opus, fable, sonnet, haiku (efforts: low, medium, high, xhigh, max)"
            .to_string()
    } else {
        catalog_lines.join("\n")
    };
    let schema = match target {
        PickTarget::BySize(step) => format!(
            "Target tab: by-size, source: {} ({}).\n\
Return JSON only in a ```json``` block:\n\
{{\"tab\":\"by-size\",\"source\":\"{}\",\"reason\":\"short reason\",\"cells\":{{\"plan\":{{\"S\":{{\"model\":\"...\",\"effort\":\"...\"}},\"M\":...,\"L\":...,\"XL\":...}},\"build\":{{...}},\"review\":{{\"M\":...,\"L\":...,\"XL\":...}}}}}}\n\
Rules: never use sonnet or haiku for review; only use models offered by this source and efforts supported by each model; never edit Sources.",
            step.word(),
            step.label(),
            step.word()
        ),
        PickTarget::Jobs(step) => format!(
            "Target tab: jobs, source: {} ({}).\n\
Return JSON only in a ```json``` block:\n\
{{\"tab\":\"jobs\",\"source\":\"{}\",\"reason\":\"short reason\",\"jobs\":{{\"groom\":{{\"model\":\"...\",\"effort\":\"...\"}},...}}}}\n\
Allowed job keys: groom, dig, docsweep, docsfull, doctor, triage, finder, optimizer, security, ux, retry, queue-add.\n\
Rules: only use models offered by this source and efforts supported by each model; never edit Sources.",
            step.word(),
            step.label(),
            step.word()
        ),
        PickTarget::Runners => "Target tab: runners.\n\
Return JSON only in a ```json``` block:\n\
{\"tab\":\"runners\",\"reason\":\"short reason\",\"runners\":{\"runner\":{\"plan\":{\"model\":\"by-size\",\"effort\":\"by-size\"},\"build\":{\"model\":\"by-size\",\"effort\":\"by-size\"}},\"bugs\":...,\"testfix\":...,\"tools\":...,\"refactor\":...}}\n\
Rules: runner keys are runner, bugs, testfix, tools, refactor; stages are plan, build; never edit Sources."
            .to_string(),
        PickTarget::AutoScale => {
            let (load, cores) = AutoScale::read_load();
            let main_free = DiskFull::main_free_gb();
            let builds_free = BuildsDisk::here().free_gb();
            format!(
                "Target tab: autoscale.\n\
Machine stats: cores={cores}, load_1m={load:.2}, main_free_gb={main_free:.1}, builds_free_gb={builds_free:?}.\n\
Return JSON only in a ```json``` block:\n\
{{\"tab\":\"autoscale\",\"reason\":\"short reason\",\"autoScale\":{{\"maxWorkers\":8,\"maxPerLane\":4,\"scaleUpLoad\":2.5,\"scaleDownLoad\":3.5,\"minDiskGb\":25.0,\"priorityOrder\":[\"bugs\",\"tests\",\"app\",\"tools\",\"refactor\"]}}}}\n\
Rules: maxWorkers 1..=16, maxPerLane 1..=8 (<= maxWorkers), scaleUpLoad 0.5..=8.0, scaleDownLoad 1.0..=12.0 (>= scaleUpLoad + 0.5), minDiskGb 5.0..=200.0, priorityOrder must list all 5 lanes once."
            )
        }
    };
    format!(
        "You are an Auto-pick settings session (runner-started, read-only).\n\
{schema}\n\n\
Live model catalog:\n{catalog_block}\n\n\
Current state/sessions.json:\n{sessions_raw}\n\n\
Recent state/perf-scorecard.json:\n{scorecard_raw}\n\n\
Do not edit any files or run commands. Output the JSON block, then end with exactly one last line: READY auto-pick"
    )
}

pub fn execute_run(tools: &Path, target: &PickTarget, board: bool) -> Result<String, Error> {
    let prompt = build_prompt(tools, target);
    let label = format!("auto-pick-{}", target.tab());
    let repo = Program::repo_of(tools);
    let flags = Flags {
        pauses: Some(String::new()),
        ..Flags::default()
    };
    let end = SessionCmd::start_as(tools, &repo, &prompt, &label, Opts::default(), flags);
    let Some(answer) = read_answer_for(&end, "READY auto-pick") else {
        let why = if end.result.is_empty() {
            "session ended without READY auto-pick".to_string()
        } else {
            end.result
        };
        let msg = format!("Auto-pick did not apply: {why}");
        if let Err(err) = edit_state(tools, |state| {
            let entry = state.entry_mut(target.tab(), target.source_word());
            entry.running = false;
            entry.summary.clone_from(&msg);
            entry.updated_at = Some(Timestamp::now().as_second());
        }) {
            say(tools, &format!("auto-pick: could not save state: {err}"));
        }
        return Err(Error::Refused(msg));
    };
    let state_dir = DevHome::of(tools).join("state");
    let cat = agy::cached(
        fs::read_to_string(state_dir.join(agy::FILE))
            .ok()
            .as_deref(),
    );
    match parse_response(target, &answer, &cat)
        .and_then(|pick| apply_pick(tools, target, &pick, board))
    {
        Ok(summary) => Ok(summary),
        Err(why) => {
            let msg = format!("Auto-pick refused: {why}");
            if let Err(err) = edit_state(tools, |state| {
                let entry = state.entry_mut(target.tab(), target.source_word());
                entry.running = false;
                entry.summary.clone_from(&msg);
                entry.updated_at = Some(Timestamp::now().as_second());
            }) {
                say(tools, &format!("auto-pick: could not save state: {err}"));
            }
            Err(why)
        }
    }
}

pub fn start_with(
    tools: &Path,
    args: &[String],
    board: bool,
    host: &dyn SessionHost,
) -> Result<String, Error> {
    let parsed = parse_args(args)?;
    if parsed.undo {
        return undo_pick(tools, &parsed.target, board);
    }
    if parsed.execute {
        return execute_run(tools, &parsed.target, board);
    }
    let session = parsed.target.session_name();
    let current = AutoPickState::read(&state_path(tools));
    if host.has(&session) || current.is_tab_running(parsed.target.tab()) {
        return Err(Error::Refused(format!(
            "auto-pick: {} is already running ({session})",
            parsed.target.label()
        )));
    }
    edit_state(tools, |state| {
        let entry = state.entry_mut(parsed.target.tab(), parsed.target.source_word());
        entry.running = true;
        entry.updated_at = Some(Timestamp::now().as_second());
    })?;
    let mut cmd_parts = vec![
        format!("{}/{PROGRAM}", tools.display()),
        "run".to_string(),
        "auto-pick".to_string(),
        parsed.target.tab().to_string(),
    ];
    if let Some(word) = parsed.target.source_word() {
        cmd_parts.push("--source".to_string());
        cmd_parts.push(word.to_string());
    }
    cmd_parts.push("--run".to_string());
    host.start(&session, &cmd_parts.join(" "));
    say(
        tools,
        &format!("auto-pick: started {session} for {}", parsed.target.label()),
    );
    Ok(format!("started {session}"))
}

pub fn run(tools: &Path, args: &[String], board: bool) -> Result<String, Error> {
    let host = crate::control::mux(tools)?;
    start_with(tools, args, board, &host)
}
