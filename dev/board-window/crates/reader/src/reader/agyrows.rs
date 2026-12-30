use super::done::parse_agy_tokens;
use super::series::{AgyRow, AgyWindow, Caller};
use super::sources::{Pool, Step, Way};
use super::{transcripts, Kept};
use crate::cmds::devhome::DevHome;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use num_traits::ToPrimitive;
use prw_types::quotaseries::QuotaSeries;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const BEFORE_SECS: i64 = 12 * 3600;
const LOG_DEDUP_SECS: i64 = 90;

#[derive(Clone, Copy, Debug)]
struct TimeSpan {
    from: i64,
    to: i64,
}

pub(crate) struct AgyFallbacks;

impl AgyFallbacks {
    fn from_prefix(start: i64, tz: &TimeZone) -> String {
        Timestamp::from_second(start - BEFORE_SECS)
            .map(|t| t.to_zoned(tz.clone()).strftime("%Y%m%d-%H%M%S").to_string())
            .unwrap_or_default()
    }

    fn parse_stamp(base: &str, tz: &TimeZone) -> Option<i64> {
        let prefix = base.get(..15)?;
        let bytes = prefix.as_bytes();
        if bytes.get(8) != Some(&b'-') {
            return None;
        }
        let year: i16 = prefix.get(0..4)?.parse().ok()?;
        let month: i8 = prefix.get(4..6)?.parse().ok()?;
        let day: i8 = prefix.get(6..8)?.parse().ok()?;
        let hour: i8 = prefix.get(9..11)?.parse().ok()?;
        let min: i8 = prefix.get(11..13)?.parse().ok()?;
        let sec: i8 = prefix.get(13..15)?.parse().ok()?;
        let date = jiff::civil::Date::new(year, month, day).ok()?;
        let time = jiff::civil::Time::new(hour, min, sec, 0).ok()?;
        date.to_datetime(time)
            .to_zoned(tz.clone())
            .ok()
            .map(|z| z.timestamp().as_second())
    }

    fn parse_log_time(line: &str, tz: &TimeZone) -> Option<i64> {
        let stamp = line.get(..16)?;
        let dt = stamp.replace(' ', "T");
        let civil: jiff::civil::DateTime = format!("{dt}:00").parse().ok()?;
        civil
            .to_zoned(tz.clone())
            .ok()
            .map(|z| z.timestamp().as_second())
    }

    fn how_pool(kept: &mut Kept, path: &Path) -> Option<Pool> {
        let text = kept.read(path)?;
        let first = text.lines().next()?;
        first
            .split(" · ")
            .find_map(|part| Pool::of_reply_model(part.trim()))
    }

    fn source_step(kept: &mut Kept, src: &Value, how_path: Option<&Path>) -> Option<Step> {
        if let Some(step) = src["step"].as_str().and_then(Step::parse) {
            return Some(step);
        }
        if src["source"].as_str() == Some("antigravity") {
            let model = src["model"].as_str().unwrap_or("");
            let pool = Pool::of_reply_model(model)
                .or_else(|| how_path.and_then(|p| Self::how_pool(kept, p)))?;
            return Some(Step::Agy(pool, Way::Subscription));
        }
        if src["source"].as_str() == Some("claude") {
            return Some(if src["step"].as_str() == Some("api") {
                Step::Api
            } else {
                Step::Subscription
            });
        }
        None
    }

    fn file_mtime(path: &Path) -> Option<i64> {
        let modified = fs::metadata(path).ok()?.modified().ok()?;
        Timestamp::try_from(modified).ok().map(Timestamp::as_second)
    }

    fn session_end(sessions: &Path, base: &str, began: i64, window_end: i64) -> i64 {
        let candidates = [
            sessions.join(base),
            sessions.join(format!("{base}.tokens")),
            sessions.join(format!("{base}.source")),
        ];
        candidates
            .iter()
            .filter_map(|p| Self::file_mtime(p))
            .find(|&at| at >= began && at <= began + BEFORE_SECS && at <= window_end)
            .unwrap_or(began)
    }

    fn spread_rows(span: TimeSpan, total_units: f64, pool: Pool, out: &mut Vec<AgyRow>) {
        if span.to <= span.from {
            out.push(AgyRow {
                at: span.from,
                units: total_units,
                pool,
                caller: Caller::Builds,
            });
            return;
        }
        let mut ticks = Vec::new();
        let mut at = span.from;
        loop {
            ticks.push(at);
            if at >= span.to {
                break;
            }
            at = (at + QuotaSeries::GRID_STEP).min(span.to);
        }
        let share = total_units / ticks.len().to_f64().unwrap_or(1.0);
        for tick in ticks {
            out.push(AgyRow {
                at: tick,
                units: share,
                pool,
                caller: Caller::Builds,
            });
        }
    }

    pub(crate) fn api_sids(
        kept: &mut Kept,
        tools: &Path,
        start: i64,
        tz: &TimeZone,
    ) -> HashSet<String> {
        let from = Self::from_prefix(start, tz);
        let sessions = DevHome::of(tools).join("sessions");
        let names = kept.listed.names(&sessions);
        let has_name: HashSet<&str> = names.iter().map(String::as_str).collect();
        let mut out = HashSet::new();
        for name in names.iter() {
            if !name.ends_with(".txt.source") || name.starts_with('.') || *name < from {
                continue;
            }
            let Some(base) = name.strip_suffix(".source") else {
                continue;
            };
            let sid_name = format!("{base}.sid");
            if !has_name.contains(sid_name.as_str()) {
                continue;
            }
            let Some(src) = kept.json(&sessions.join(name)) else {
                continue;
            };
            let is_api = src["step"]
                .as_str()
                .and_then(Step::parse)
                .is_some_and(|step| matches!(step, Step::Agy(_, Way::Api)));
            if !is_api {
                continue;
            }
            for line in kept
                .read(&sessions.join(&sid_name))
                .unwrap_or_default()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
            {
                out.insert(line.to_string());
            }
        }
        out
    }

    pub(crate) fn session_rows(
        kept: &mut Kept,
        tools: &Path,
        window: AgyWindow,
        tz: &TimeZone,
        covered_sids: &HashSet<String>,
        covered_ends: &mut Vec<i64>,
    ) -> Vec<AgyRow> {
        let from = Self::from_prefix(window.start, tz);
        let sessions = DevHome::of(tools).join("sessions");
        let names = kept.listed.names(&sessions);
        let has_name: HashSet<&str> = names.iter().map(String::as_str).collect();
        let mut rows = Vec::new();
        for name in names.iter() {
            if !name.ends_with(".txt.tokens") || name.starts_with('.') || *name < from {
                continue;
            }
            let Some(base) = name.strip_suffix(".tokens") else {
                continue;
            };
            let sid_name = format!("{base}.sid");
            if has_name.contains(sid_name.as_str()) {
                let already = kept
                    .read(&sessions.join(&sid_name))
                    .unwrap_or_default()
                    .lines()
                    .map(str::trim)
                    .any(|sid| !sid.is_empty() && covered_sids.contains(sid));
                if already {
                    continue;
                }
            }
            let how_name = format!("{base}.how");
            let how_path = has_name
                .contains(how_name.as_str())
                .then(|| sessions.join(&how_name));
            let source_name = format!("{base}.source");
            let step = if has_name.contains(source_name.as_str()) {
                kept.json(&sessions.join(&source_name))
                    .and_then(|src| Self::source_step(kept, &src, how_path.as_deref()))
            } else {
                how_path
                    .as_deref()
                    .and_then(|p| Self::how_pool(kept, p))
                    .map(|pool| Step::Agy(pool, Way::Subscription))
            };
            if step != Some(Step::Agy(window.pool, Way::Subscription)) {
                continue;
            }
            let tokens = kept
                .read(&sessions.join(name))
                .and_then(|t| t.trim().parse::<f64>().ok())
                .filter(|t| t.is_finite() && *t > 0.0);
            let Some(tokens) = tokens else {
                continue;
            };
            let Some(began) = Self::parse_stamp(base, tz) else {
                continue;
            };
            let ended = Self::session_end(&sessions, base, began, window.end);
            if ended < window.start || began > window.end {
                continue;
            }
            let span = TimeSpan {
                from: began.max(window.start),
                to: ended.min(window.end),
            };
            covered_ends.push(ended);
            Self::spread_rows(
                span,
                tokens * transcripts::AGY_WEIGHT,
                window.pool,
                &mut rows,
            );
        }
        rows
    }

    pub(crate) fn queue_log_rows(
        kept: &mut Kept,
        tools: &Path,
        window: AgyWindow,
        tz: &TimeZone,
        covered_ends: &[i64],
    ) -> Vec<AgyRow> {
        let log_path = DevHome::of(tools).join("state/queue.log");
        let Some(text) = kept.read(&log_path) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for line in text.lines() {
            if !line.contains(" session: ")
                || !line.contains("Antigravity ")
                || !line.contains(" tokens")
            {
                continue;
            }
            let Some(at) = Self::parse_log_time(line, tz) else {
                continue;
            };
            if at < window.start || at > window.end {
                continue;
            }
            let Some((_, after)) = line.split_once(" session: ") else {
                continue;
            };
            let parts: Vec<&str> = after.split(" · ").map(str::trim).collect();
            let Some(tokens_m) = parts.iter().skip(1).find_map(|p| parse_agy_tokens(p)) else {
                continue;
            };
            if !tokens_m.is_finite() || tokens_m <= 0.0 {
                continue;
            }
            let is_api = parts
                .iter()
                .skip(1)
                .any(|p| p.contains("API") || p.contains("-api"));
            if is_api {
                continue;
            }
            let pool = parts
                .iter()
                .skip(1)
                .filter(|p| !p.starts_with("Antigravity ") && !p.starts_with("RAM peak"))
                .find_map(|p| Pool::of_reply_model(p));
            if pool != Some(window.pool) {
                continue;
            }
            if covered_ends
                .iter()
                .any(|&end| (at - end).abs() <= LOG_DEDUP_SECS)
            {
                continue;
            }
            rows.push(AgyRow {
                at,
                units: tokens_m * 1_000_000.0 * transcripts::AGY_WEIGHT,
                pool: window.pool,
                caller: Caller::Builds,
            });
        }
        rows
    }
}
