use crate::cmds::files::put_unique;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const SCORECARD_FILE: &str = "perf-scorecard.json";
pub const TRACKED_LANES: [&str; 5] = ["app", "bugs", "refactor", "tests", "tools"];
pub const WINDOW_DAYS: usize = 30;
pub const RATCHET_STREAK: u32 = 3;
pub const MAX_AUTO_QUEUE_PER_DAY: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Percentile {
    pub p50: u64,
    pub p95: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockSums {
    pub cargo_lock_min: u64,
    pub ship_lock_min: u64,
    pub legacy_lock_min: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_cpu_tenths: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_cpu_p95_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_p50_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_p95_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_within_20s_tenths: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames_over: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_p95_mb: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayMetrics {
    pub day: String,
    pub pushes: u64,
    pub ship_min: Percentile,
    pub cargo_min: Percentile,
    pub wait_train_min: Percentile,
    pub session_build_min: Percentile,
    pub session_build_k: Percentile,
    pub locks: LockSums,
    pub tokens_per_shipped_k: u64,
    pub retry_park_pct: u64,
    pub overhead_pct: u64,
    pub app_spans_p95_ms: BTreeMap<String, u64>,
    pub slow_tests_s: BTreeMap<String, u64>,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppDay>,
}

fn zero_when_absent(key: &str) -> bool {
    ["step:wait:", "fails:", "refusals:"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
        || key == "overhead:pct"
        || key == "retries:pct"
}

fn measured(key: &str, observed: &BTreeMap<String, u64>, active: bool) -> Option<u64> {
    observed
        .get(key)
        .copied()
        .or_else(|| (active && zero_when_absent(key)).then_some(0))
}

fn parse_day_token(raw: &str) -> Option<String> {
    let token = raw
        .trim_start()
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | ';' | ')' | ':'))
        .next()?;
    (token.len() == 10 && token.parse::<Date>().is_ok()).then(|| token.to_string())
}

fn parse_leading_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim_start();
    let end = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    (end > 0)
        .then(|| trimmed[..end].parse::<u64>().ok())
        .flatten()
}

fn topic_trace_key(topic_text: &str) -> Option<&str> {
    topic_text.lines().find_map(|line| {
        let key = line.trim().strip_prefix("Trace:")?.trim();
        (!key.is_empty()).then_some(key)
    })
}

fn topic_day(topic_text: &str, fallback_day: &str) -> String {
    for line in topic_text.lines() {
        if let Some(pos) = line.find("Opened:") {
            if let Some(day) = parse_day_token(&line[pos + "Opened:".len()..]) {
                return day;
            }
        }
    }
    for line in topic_text.lines() {
        if let Some(pos) = line.find("Trace of ") {
            if let Some(day) = parse_day_token(&line[pos + "Trace of ".len()..]) {
                return day;
            }
        }
    }
    fallback_day.to_string()
}

fn topic_baseline_and_budget(topic_text: &str) -> (Option<u64>, Option<u64>) {
    let mut baseline = None;
    let mut allowed = None;
    for line in topic_text.lines() {
        if baseline.is_none() {
            let mut rest = line;
            if let Some(after) = rest.trim_start().strip_prefix("hit ") {
                if let Some(n) = parse_leading_u64(after) {
                    baseline = Some(n);
                    if let Some(pos) = after.find("(budget ") {
                        allowed = parse_leading_u64(&after[pos + "(budget ".len()..]);
                    }
                }
            }
            while baseline.is_none() {
                let Some(pos) = rest.find(" hit ") else {
                    break;
                };
                let after = &rest[pos + " hit ".len()..];
                if let Some(n) = parse_leading_u64(after) {
                    baseline = Some(n);
                    if let Some(bpos) = after.find("(budget ") {
                        allowed = parse_leading_u64(&after[bpos + "(budget ".len()..]);
                    }
                    break;
                }
                rest = after;
            }
        }
        if allowed.is_none() {
            if let Some(pos) = line.find("(budget ") {
                allowed = parse_leading_u64(&line[pos + "(budget ".len()..]);
            }
        }
    }
    (baseline, allowed)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetRule {
    pub limit: u64,
    pub floor: u64,
    pub streak: u32,
}

impl BudgetRule {
    pub fn new(limit: u64, floor: u64) -> Self {
        Self {
            limit,
            floor,
            streak: 0,
        }
    }

    pub fn record_day(&mut self, value: u64, active: bool) -> bool {
        if !active {
            return false;
        }
        if value <= self.limit {
            self.streak += 1;
            if self.streak >= RATCHET_STREAK {
                self.streak = 0;
                let next = (self.limit * 4 / 5).max(self.floor);
                let tightened = next < self.limit;
                self.limit = next;
                return tightened;
            }
        } else {
            self.streak = 0;
        }
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budgets {
    pub rules: BTreeMap<String, BudgetRule>,
}

impl Default for Budgets {
    fn default() -> Self {
        let mut rules = BTreeMap::new();
        for (key, limit, floor) in [
            ("step:session:build", 30, 10),
            ("step:session:plan", 20, 5),
            ("step:session:*", 30, 10),
            ("step:cargo", 15, 3),
            ("step:ship", 20, 5),
            ("step:wait:train", 25, 5),
            ("step:wait:cargo-lock", 20, 5),
            ("step:wait:ship-lock", 20, 5),
            ("step:wait:lock", 20, 5),
            ("tokens:session:build", 3_000, 1_000),
            ("tokens:session:plan", 5_000, 1_500),
            ("tokens:session:*", 8_000, 2_000),
            ("tokens:reply", 2_000, 500),
            ("tokens:agent:*", 3_000, 800),
            ("overhead:pct", 20, 5),
            ("retries:pct", 10, 2),
            ("app:rest-cpu", 20, 5),
            ("app:round-cpu", 4_000, 1_000),
            ("app:round", 20_000, 8_000),
            ("app:frames", 0, 0),
            ("app:memory", 300, 150),
        ] {
            rules.insert(key.to_string(), BudgetRule::new(limit, floor));
        }
        Self { rules }
    }
}

impl Budgets {
    pub fn ensure_defaults(&mut self) {
        for (key, rule) in Self::default().rules {
            self.rules.entry(key).or_insert(rule);
        }
    }

    pub fn limit_for(&self, key: &str) -> Option<u64> {
        if let Some(rule) = self.rules.get(key) {
            return Some(rule.limit);
        }
        let fallback = if key.starts_with("step:session:") {
            "step:session:*"
        } else if key.starts_with("tokens:session:") {
            "tokens:session:*"
        } else if key.starts_with("tokens:agent:") {
            "tokens:agent:*"
        } else if key.starts_with("step:wait:") {
            "step:wait:lock"
        } else {
            return None;
        };
        self.rules.get(fallback).map(|rule| rule.limit)
    }

    pub fn apply_day(&mut self, day: &DayMetrics, observed: &BTreeMap<String, u64>) -> Vec<String> {
        if !day.active {
            return Vec::new();
        }
        let mut tightened = Vec::new();
        for (key, rule) in &mut self.rules {
            if key.ends_with(":*") || key.starts_with("app:") {
                continue;
            }
            if let Some(val) = measured(key, observed, true) {
                if rule.record_day(val, true) {
                    tightened.push(format!("{key} -> {}", rule.limit));
                }
            }
        }
        tightened
    }

    pub fn apply_app_day(&mut self, observed: &BTreeMap<String, u64>) -> Vec<String> {
        let mut tightened = Vec::new();
        for (key, rule) in &mut self.rules {
            if !key.starts_with("app:") {
                continue;
            }
            if let Some(&val) = observed.get(key) {
                if rule.record_day(val, true) {
                    tightened.push(format!("{key} -> {}", rule.limit));
                }
            }
        }
        tightened
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedFix {
    pub key: String,
    pub item_id: String,
    pub queued_day: String,
    pub baseline: u64,
    pub allowed: u64,
    pub shipped_day: Option<String>,
    pub after: Option<u64>,
    pub reopened: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFix {
    pub key: String,
    pub item_id: String,
    pub baseline: u64,
    pub after: u64,
    pub still_over: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SuiteRun<'a> {
    pub is_suite: bool,
    pub sha: Option<&'a str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scorecard {
    #[serde(default)]
    pub days: Vec<DayMetrics>,
    #[serde(default)]
    pub budgets: Budgets,
    #[serde(default)]
    pub tracked: Vec<TrackedFix>,
    #[serde(default)]
    pub last_spans_day: String,
    #[serde(default)]
    pub auto_queued_day: String,
    #[serde(default)]
    pub auto_queued_count: usize,
    #[serde(default)]
    pub judged_day: String,
    #[serde(default)]
    pub judged_spans_day: String,
}

impl Scorecard {
    pub fn read(path: &Path) -> Result<Self, crate::Error> {
        let mut card: Self = crate::cmds::files::strict_json(path, "perf-scorecard.json")?;
        card.budgets.ensure_defaults();
        if card.judged_spans_day.is_empty() && !card.last_spans_day.is_empty() {
            card.judged_spans_day.clone_from(&card.last_spans_day);
        }
        Ok(card)
    }

    pub fn write(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("scorecard: could not create {}: {err}", parent.display());
            }
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Err(err) = put_unique(path, &format!("{json}\n")) {
                eprintln!("scorecard: could not write {}: {err}", path.display());
            }
        }
    }

    pub fn update_at(state_dir: &Path, f: impl FnOnce(&mut Scorecard) -> bool) {
        let path = state_dir.join(SCORECARD_FILE);
        if !path.exists() {
            return;
        }
        let lock = state_dir.join(format!("{SCORECARD_FILE}.lock.d"));
        if let Err(err) = crate::cmds::files::with_lock(&lock, || {
            if !path.exists() {
                return;
            }
            match Self::read(&path) {
                Ok(mut card) => {
                    if f(&mut card) {
                        card.write(&path);
                    }
                }
                Err(err) => {
                    eprintln!("scorecard: could not read {}: {err}", path.display());
                }
            }
        }) {
            eprintln!("scorecard: could not lock {}: {err}", path.display());
        }
    }

    pub fn track_topic(&mut self, topic_text: &str, item_id: &str, fallback_day: &str) -> bool {
        let item_id = item_id.trim().trim_end_matches(".json");
        if item_id.is_empty() {
            return false;
        }
        let Some(key) = topic_trace_key(topic_text) else {
            return false;
        };
        if self
            .tracked
            .iter()
            .any(|fix| fix.after.is_none() && fix.key == key && fix.item_id == item_id)
        {
            return false;
        }
        let queued_day = topic_day(topic_text, fallback_day);
        let (baseline, allowed) = topic_baseline_and_budget(topic_text);
        self.tracked.push(TrackedFix {
            key: key.to_string(),
            item_id: item_id.to_string(),
            queued_day,
            baseline: baseline.unwrap_or(0),
            allowed: allowed.unwrap_or_else(|| self.budgets.limit_for(key).unwrap_or(0)),
            shipped_day: None,
            after: None,
            reopened: false,
        });
        true
    }

    pub fn retarget_items(&mut self, from: &[&str], to: &str) -> bool {
        let target = to.trim().trim_end_matches(".json");
        if target.is_empty() || from.is_empty() {
            return false;
        }
        let old: Vec<&str> = from
            .iter()
            .map(|s| s.trim().trim_end_matches(".json"))
            .filter(|s| !s.is_empty())
            .collect();
        if old.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut kept = Vec::with_capacity(self.tracked.len());
        for mut fix in std::mem::take(&mut self.tracked) {
            if fix.after.is_none() && old.contains(&fix.item_id.trim_end_matches(".json")) {
                if fix.item_id != target {
                    fix.item_id = target.to_string();
                    changed = true;
                }
                if kept.iter().any(|seen: &TrackedFix| {
                    seen.after.is_none() && seen.key == fix.key && seen.item_id == fix.item_id
                }) {
                    changed = true;
                    continue;
                }
            } else if fix.after.is_none()
                && fix.item_id == target
                && kept.iter().any(|seen: &TrackedFix| {
                    seen.after.is_none() && seen.key == fix.key && seen.item_id == fix.item_id
                })
            {
                changed = true;
                continue;
            }
            kept.push(fix);
        }
        self.tracked = kept;
        changed
    }

    pub fn judge_day(&mut self, day: &DayMetrics, observed: &BTreeMap<String, u64>) -> Vec<String> {
        if day.day <= self.judged_day {
            return Vec::new();
        }
        self.judged_day.clone_from(&day.day);
        self.budgets.apply_day(day, observed)
    }

    pub fn judge_app_day(
        &mut self,
        spans_day: &str,
        today: &str,
        app_observed: &BTreeMap<String, u64>,
    ) -> Vec<String> {
        if spans_day == today || spans_day <= self.judged_spans_day.as_str() {
            return Vec::new();
        }
        self.judged_spans_day = spans_day.to_string();
        self.budgets.apply_app_day(app_observed)
    }

    pub fn record_day(&mut self, mut day: DayMetrics) {
        if let Some(pos) = self.days.iter().position(|d| d.day == day.day) {
            if day.app.is_none() {
                day.app.clone_from(&self.days[pos].app);
            }
            if day.app_spans_p95_ms.is_empty() {
                day.app_spans_p95_ms
                    .clone_from(&self.days[pos].app_spans_p95_ms);
            }
            self.days[pos] = day;
        } else {
            self.days.push(day);
        }
        self.prune_days();
    }

    pub fn record_app_day(
        &mut self,
        day: &str,
        app: Option<AppDay>,
        spans_p95: BTreeMap<String, u64>,
    ) {
        if let Some(pos) = self.days.iter().position(|d| d.day == day) {
            if app.is_some() {
                self.days[pos].app = app;
            }
            if !spans_p95.is_empty() {
                self.days[pos].app_spans_p95_ms = spans_p95;
            }
        } else {
            self.days.push(DayMetrics {
                day: day.to_string(),
                app_spans_p95_ms: spans_p95,
                app,
                ..DayMetrics::default()
            });
        }
        self.prune_days();
    }

    fn prune_days(&mut self) {
        self.days.sort_by(|a, b| a.day.cmp(&b.day));
        if let Some(newest) = self.days.last().and_then(|d| d.day.parse::<Date>().ok()) {
            let window = i64::try_from(WINDOW_DAYS).unwrap_or(30);
            self.days.retain(|d| {
                d.day.parse::<Date>().is_ok_and(|date| {
                    newest
                        .since(date)
                        .is_ok_and(|span| i64::from(span.get_days()) < window)
                })
            });
        }
        if self.days.len() > WINDOW_DAYS {
            let drop_count = self.days.len() - WINDOW_DAYS;
            self.days.drain(..drop_count);
        }
    }

    pub fn drop_closed(&mut self, existing_ids: &[String], shipped_ids: &BTreeMap<String, String>) {
        self.tracked.retain(|fix| {
            fix.after.is_some()
                || existing_ids.contains(&fix.item_id)
                || shipped_ids.contains_key(&fix.item_id)
        });
    }

    fn finish_fix(budgets: &Budgets, fix: &mut TrackedFix, after: u64) -> VerifiedFix {
        let limit = budgets.limit_for(&fix.key).unwrap_or(fix.allowed);
        fix.after = Some(after);
        fix.reopened = after > limit;
        VerifiedFix {
            key: fix.key.clone(),
            item_id: fix.item_id.clone(),
            baseline: fix.baseline,
            after,
            still_over: fix.reopened,
        }
    }

    pub fn verify_shipped(
        &mut self,
        today: &str,
        metrics: &DayMetrics,
        observed: &BTreeMap<String, u64>,
        shipped_ids: &BTreeMap<String, String>,
    ) -> Vec<VerifiedFix> {
        self.verify_shipped_with_suite(
            today,
            metrics,
            observed,
            shipped_ids,
            SuiteRun::default(),
            |_, _| None,
        )
    }

    pub fn verify_shipped_with_suite<F>(
        &mut self,
        today: &str,
        metrics: &DayMetrics,
        observed: &BTreeMap<String, u64>,
        shipped_ids: &BTreeMap<String, String>,
        suite: SuiteRun<'_>,
        mut commit_holds: F,
    ) -> Vec<VerifiedFix>
    where
        F: FnMut(&str, &str) -> Option<bool>,
    {
        let day = metrics.day.as_str();
        let full_suite = suite.is_suite && observed.keys().any(|k| k.starts_with("slow:"));
        let mut verified = Vec::new();
        for fix in &mut self.tracked {
            if fix.after.is_some() || fix.key.starts_with("app:") {
                continue;
            }
            if fix.shipped_day.is_none() {
                fix.shipped_day = shipped_ids.get(&fix.item_id).cloned();
            }
            if fix.key.starts_with("slow:") {
                let Some(shipped_day) = fix.shipped_day.as_deref() else {
                    continue;
                };
                let ready = match suite.sha.and_then(|sha| commit_holds(&fix.item_id, sha)) {
                    Some(holds) => holds,
                    None => day > shipped_day && day <= today,
                };
                if !ready {
                    continue;
                }
                let after = observed
                    .get(&fix.key)
                    .copied()
                    .or_else(|| full_suite.then_some(0));
                if let Some(after) = after {
                    verified.push(Self::finish_fix(&self.budgets, fix, after));
                }
                continue;
            }
            let ready = fix.shipped_day.as_deref().is_some_and(|s| day > s)
                && (day < today || metrics.active);
            if !ready {
                continue;
            }
            if let Some(after) = measured(&fix.key, observed, metrics.active) {
                verified.push(Self::finish_fix(&self.budgets, fix, after));
            }
        }
        verified
    }

    pub fn verify_same_day_fix(
        &mut self,
        item_id: &str,
        metrics: &DayMetrics,
        observed: &BTreeMap<String, u64>,
    ) -> Option<VerifiedFix> {
        if !metrics.active {
            return None;
        }
        let fix = self.tracked.iter_mut().find(|fix| {
            fix.item_id == item_id
                && fix.after.is_none()
                && !fix.key.starts_with("app:")
                && !fix.key.starts_with("slow:")
        })?;
        let after = measured(&fix.key, observed, true)?;
        Some(Self::finish_fix(&self.budgets, fix, after))
    }

    pub fn verify_app_shipped<F>(
        &mut self,
        today: &str,
        spans_day: &str,
        version: Option<&str>,
        app_observed: &BTreeMap<String, u64>,
        shipped_ids: &BTreeMap<String, String>,
        mut version_holds: F,
    ) -> Vec<VerifiedFix>
    where
        F: FnMut(&str, &str) -> Option<bool>,
    {
        let mut verified = Vec::new();
        for fix in &mut self.tracked {
            if fix.after.is_some() || !fix.key.starts_with("app:") {
                continue;
            }
            if fix.shipped_day.is_none() {
                fix.shipped_day = shipped_ids.get(&fix.item_id).cloned();
            }
            let Some(shipped_day) = fix.shipped_day.as_deref() else {
                continue;
            };
            let counts = match version.and_then(|v| version_holds(&fix.item_id, v)) {
                Some(holds) => holds,
                None => spans_day > shipped_day && spans_day <= today,
            };
            if counts {
                if let Some(&after) = app_observed.get(&fix.key) {
                    verified.push(Self::finish_fix(&self.budgets, fix, after));
                }
            }
        }
        verified
    }

    pub fn has_pending(&self, waiting_ids: &[String], in_flight_ids: &[String]) -> bool {
        self.tracked.iter().any(|fix| {
            fix.after.is_none()
                && (waiting_ids.contains(&fix.item_id) || in_flight_ids.contains(&fix.item_id))
        })
    }

    pub fn is_tracked_open(&self, key: &str) -> bool {
        self.tracked
            .iter()
            .any(|fix| fix.key == key && fix.after.is_none())
    }

    pub fn can_auto_queue(&self, day: &str) -> bool {
        self.auto_queued_day != day || self.auto_queued_count < MAX_AUTO_QUEUE_PER_DAY
    }

    pub fn note_auto_queued(&mut self, day: &str) {
        if self.auto_queued_day == day {
            self.auto_queued_count += 1;
        } else {
            self.auto_queued_day = day.to_string();
            self.auto_queued_count = 1;
        }
    }

    pub fn summary_tip(&self) -> String {
        let Some(last) = self.days.last() else {
            return "Scorecard: no days recorded yet.".to_string();
        };
        let open = self.tracked.iter().filter(|t| t.after.is_none()).count();
        format!(
            "Scorecard ({}d): {} · {} pushes · build p95 {}m/{}k · {} open fixes.",
            self.days.len(),
            last.day,
            last.pushes,
            last.session_build_min.p95,
            last.session_build_k.p95,
            open
        )
    }
}
