use super::doctors::{LANES, MOST};
use super::holds::{iso, At, Holds};
use super::jobclock::DAY;
use super::jobclock::{JobClock, LastTone};
use super::sessions::RunnerSession;
use super::settings::{JOBS, TIMERS};
use super::watchdog::Watchdog;
use super::when::When;
use super::Kept;
use crate::cmds::devhome::DevHome;
use crate::cmds::optimizer::scorecard::{Scorecard, SCORECARD_FILE, TRACKED_LANES};
use crate::cmds::refactorfind::RefactorAudit;
use crate::cmds::securityscan::{SecurityState, SECURITY_FILE};
use crate::cmds::uxaudit::{UxAuditState, UX_AUDIT_FILE};
use crate::queue::text::slug_of;
use crate::said::Said;
use crate::standing::{Stage, Standing};
use crate::watchdog::daily::{
    FINDER, FINDER_DEMAND_GAP, FINDER_TRIED, OPTIMIZER, OPTIMIZER_DEMAND_GAP, OPTIMIZER_TRIED,
    SECURITY, SECURITY_TRIED, UX_AUDIT, UX_AUDIT_DEMAND_GAP, UX_AUDIT_TRIED,
};
use crate::watchdog::trouble::CUT;
use jiff::civil::DateTime;
use jiff::{tz::TimeZone, Timestamp, Zoned};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    pub key: String,
    pub name: String,
    pub state: String,
    pub running: bool,
    pub last: String,
    #[serde(default)]
    pub last_tone: LastTone,
    pub next: String,
    pub tip: String,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub paused: bool,
}

fn doctors_tip(each: &[(String, usize)]) -> String {
    let fallback: Vec<(String, usize)>;
    let list = if each.is_empty() {
        fallback = LANES.iter().map(|l| (l.5.to_string(), 0)).collect();
        &fallback[..]
    } else {
        each
    };
    let best =
        list.iter()
            .filter(|(_, n)| *n > 0)
            .fold(None, |acc: Option<&(String, usize)>, cur| match acc {
                Some(b) if b.1 >= cur.1 => Some(b),
                _ => Some(cur),
            });
    let count = match best {
        Some((lane, n)) => format!("{lane} {n} of {MOST} in 12 h"),
        None => "None in 12 h".into(),
    };
    let lanes = list
        .iter()
        .map(|(lane, n)| format!("{lane}: {n} of {MOST} in 12 h"));
    std::iter::once(count)
        .chain(lanes)
        .collect::<Vec<_>>()
        .join("\n")
}

fn stamp(name: &str) -> Option<Timestamp> {
    let dt = DateTime::strptime("%Y%m%d-%H%M%S", name.get(..15)?).ok()?;
    Some(dt.to_zoned(TimeZone::system()).ok()?.timestamp())
}

fn last_session(kept: &mut Kept, tools: &Path, label: &str, now: &Zoned) -> String {
    let suffix = format!("-{label}.txt");
    let names = kept.listed.names(&DevHome::of(tools).join("sessions"));
    let newest = names.iter().filter(|n| n.ends_with(&suffix)).max();
    newest
        .map(String::as_str)
        .and_then(stamp)
        .map_or_else(|| "not yet".into(), |t| When::said(t, now))
}

fn from_clock(key: &str, name: &str, c: JobClock, session_runs: bool) -> Job {
    let running = c.running || session_runs;
    Job {
        key: key.into(),
        name: name.into(),
        state: if running {
            "Running".into()
        } else {
            "Idle".into()
        },
        running,
        last: c.last,
        last_tone: c.last_tone,
        next: c.next,
        tip: c.tip,
        why: c.why,
        paused: false,
    }
}

fn idle(key: &str, name: &str, next: &str, tip: String) -> Job {
    Job {
        key: key.into(),
        name: name.into(),
        state: "Idle".into(),
        running: false,
        last: "not yet".into(),
        last_tone: LastTone::Plain,
        next: next.into(),
        tip,
        why: None,
        paused: false,
    }
}

pub fn defaults() -> Vec<Job> {
    let claude = JOBS.iter().map(|&(key, name, _)| match key {
        "doctor" => idle(key, name, JobClock::event(key), doctors_tip(&[])),
        "triage" => idle(key, name, JobClock::event(key), String::new()),
        _ => idle(key, name, "at the next look", String::new()),
    });
    claude
        .chain(
            TIMERS
                .iter()
                .map(|&(key, name)| idle(key, name, "at the next look", String::new())),
        )
        .collect()
}

fn held_job(job: Job, at: &At, who: &str, why: &str) -> Job {
    let lead = if job.running {
        format!("Running · paused by {who}")
    } else {
        format!("Paused by {who}")
    };
    let state = match at {
        Ok(hm) => format!("{lead} · {hm}"),
        Err(_) => lead,
    };
    let said = Said::with_why(state, why);
    let tip = [said.tip, job.tip]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Job {
        paused: true,
        state: said.words,
        next: "on Resume".into(),
        tip,
        ..job
    }
}

fn started(kept: &mut Kept, tools: &Path, file: &str) -> Option<Timestamp> {
    let seconds = kept
        .read(&DevHome::of(tools).join("state").join(file))?
        .trim()
        .parse::<i64>()
        .ok()?;
    JobClock::stamp(seconds)
}

fn timer(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    key: &str,
    name: &str,
) -> Job {
    let (last, running) = if key == "release" {
        (
            started(kept, tools, ".watchdog-cut"),
            panes.iter().any(|(s, _)| s == CUT),
        )
    } else {
        let job = kept.json(&DevHome::of(tools).join("state/tests-job.json"));
        let last = job.as_ref().and_then(|j| j["since"].as_str()).and_then(iso);
        (last, job.is_some_and(|j| j["state"] == "running"))
    };
    let next = JobClock::event(key).to_string();
    let last = last.map_or("not yet".to_string(), |t| {
        JobClock::seen(t.as_second(), now)
    });
    Job {
        state: if running {
            "Running".into()
        } else {
            "Idle".into()
        },
        running,
        last,
        next,
        ..idle(key, name, "", String::new())
    }
}

struct DailyJob<'a> {
    key: &'a str,
    name: &'a str,
    tried: &'a str,
    pane: &'a str,
    gap: i64,
    tip: String,
}

fn queued_ids(kept: &mut Kept, tools: &Path, lane: &str) -> Vec<String> {
    kept.listed
        .names(&DevHome::of(tools).join("queue").join(lane))
        .iter()
        .filter_map(|name| name.strip_suffix(".json").map(str::to_string))
        .collect()
}

fn in_flight_ids(kept: &mut Kept, tools: &Path) -> Vec<String> {
    let state = DevHome::of(tools).join("state");
    let mut out = Vec::new();
    let names = kept.listed.names(&state);
    for name in names.iter() {
        let path = state.join(name);
        if !name.starts_with("standing-")
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let Some(text) = kept.read(&path) else {
            continue;
        };
        let Ok(s) = serde_json::from_str::<Standing>(&text) else {
            continue;
        };
        if s.stage != Stage::Idle && !s.item.is_empty() {
            let slug = slug_of(&s.item);
            out.push(s.item);
            if !slug.is_empty() {
                out.push(slug);
            }
        }
    }
    out
}

fn daily_job(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    session_runs: bool,
    spec: DailyJob<'_>,
) -> Job {
    let last = started(kept, tools, spec.tried);
    let event = JobClock::event(spec.key);
    let next = match last
        .and_then(|t| Timestamp::from_second(t.as_second() + spec.gap).ok())
        .filter(|t| *t > now.timestamp())
    {
        Some(due) => format!("{} · {event}", When::said(due, now)),
        None => format!("at the next look · {event}"),
    };
    let running = session_runs || panes.iter().any(|(s, _)| s == spec.pane);
    Job {
        state: if running {
            "Running".into()
        } else {
            "Idle".into()
        },
        running,
        last: last.map_or("not yet".to_string(), |t| {
            JobClock::seen(t.as_second(), now)
        }),
        ..idle(spec.key, spec.name, &next, spec.tip)
    }
}

fn finder(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    session_runs: bool,
) -> Job {
    let diff = match started(kept, tools, RefactorAudit::DIFF_READ_STAMP) {
        Some(t) => format!(
            "Last daily diff scan: {}.",
            JobClock::seen(t.as_second(), now)
        ),
        None => "Last daily diff scan: none yet.".to_string(),
    };
    let read = match started(kept, tools, RefactorAudit::READ_STAMP) {
        Some(t) => format!(
            "Last deep crate read: {}.",
            JobClock::seen(t.as_second(), now)
        ),
        None => "Last deep crate read: none yet.".to_string(),
    };
    let gap = if queued_ids(kept, tools, "refactor").len() <= 1 {
        FINDER_DEMAND_GAP
    } else {
        DAY
    };
    daily_job(
        kept,
        tools,
        now,
        panes,
        session_runs,
        DailyJob {
            key: "finder",
            name: "Refactor finder",
            tried: FINDER_TRIED,
            pane: FINDER,
            gap,
            tip: format!("{diff}\n{read}"),
        },
    )
}

fn optimizer(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    session_runs: bool,
) -> Job {
    let card = kept
        .read(&DevHome::of(tools).join("state").join(SCORECARD_FILE))
        .and_then(|text| serde_json::from_str::<Scorecard>(&text).ok());
    let tip = card.as_ref().map_or_else(
        || "Scorecard: no days recorded yet.".to_string(),
        Scorecard::summary_tip,
    );
    let waiting: Vec<String> = TRACKED_LANES
        .iter()
        .flat_map(|lane| queued_ids(kept, tools, lane))
        .collect();
    let in_flight = in_flight_ids(kept, tools);
    let pending = card
        .as_ref()
        .is_some_and(|c| c.has_pending(&waiting, &in_flight));
    let gap = if pending { DAY } else { OPTIMIZER_DEMAND_GAP };
    daily_job(
        kept,
        tools,
        now,
        panes,
        session_runs,
        DailyJob {
            key: "optimizer",
            name: "Optimizer",
            tried: OPTIMIZER_TRIED,
            pane: OPTIMIZER,
            gap,
            tip,
        },
    )
}

fn security(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    session_runs: bool,
) -> Job {
    let state = kept
        .read(&DevHome::of(tools).join("state").join(SECURITY_FILE))
        .map(|text| SecurityState::of(&text))
        .unwrap_or_default();
    let tried = started(kept, tools, SECURITY_TRIED).map(Timestamp::as_second);
    let last_at = match (state.last_run_at(), tried) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let last = last_at.map_or("not yet".to_string(), |t| JobClock::seen(t, now));
    let last_tone = if state.summary.has_findings() {
        LastTone::Bad
    } else if last_at.is_some() {
        LastTone::Good
    } else {
        LastTone::Plain
    };
    let running = session_runs || panes.iter().any(|(s, _)| s == SECURITY);
    Job {
        state: if running {
            "Running".into()
        } else {
            "Idle".into()
        },
        running,
        last,
        last_tone,
        ..idle(
            "security",
            "Security scanner",
            JobClock::event("security"),
            state.summary_tip(now),
        )
    }
}

fn ux(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    session_runs: bool,
) -> Job {
    let state = kept
        .read(&DevHome::of(tools).join("state").join(UX_AUDIT_FILE))
        .map(|text| UxAuditState::of(&text))
        .unwrap_or_default();
    let gap = if queued_ids(kept, tools, "app").len() <= 1 {
        UX_AUDIT_DEMAND_GAP
    } else {
        DAY
    };
    daily_job(
        kept,
        tools,
        now,
        panes,
        session_runs,
        DailyJob {
            key: "ux",
            name: "UX/UI audit",
            tried: UX_AUDIT_TRIED,
            pane: UX_AUDIT,
            gap,
            tip: state.summary_tip(now),
        },
    )
}

pub fn read(
    kept: &mut Kept,
    tools: &Path,
    now: &Zoned,
    panes: &[(String, String)],
    dog: &Watchdog,
    sessions: &[RunnerSession],
    held: &Holds,
) -> Vec<Job> {
    let claude = JOBS.iter().map(|&(key, name, _)| {
        let session_runs = sessions.iter().any(|s| s.label == key);
        match key {
            "groom" => from_clock(
                key,
                name,
                JobClock::groom(kept, tools, now, panes),
                session_runs,
            ),
            "docsweep" => from_clock(
                key,
                name,
                JobClock::docs_sweep(kept, tools, now, panes, false),
                session_runs,
            ),
            "docsfull" => from_clock(
                key,
                name,
                JobClock::docs_sweep(kept, tools, now, panes, true),
                session_runs,
            ),
            "finder" => finder(kept, tools, now, panes, session_runs),
            "optimizer" => optimizer(kept, tools, now, panes, session_runs),
            "security" => security(kept, tools, now, panes, session_runs),
            "ux" => ux(kept, tools, now, panes, session_runs),
            _ => Job {
                state: if session_runs {
                    "Running".into()
                } else {
                    "Idle".into()
                },
                running: session_runs,
                last: last_session(kept, tools, key, now),
                ..idle(
                    key,
                    name,
                    JobClock::event(key),
                    if key == "doctor" {
                        doctors_tip(&dog.each)
                    } else {
                        String::new()
                    },
                )
            },
        }
    });
    let claude: Vec<Job> = claude.collect();
    let timers: Vec<Job> = TIMERS
        .iter()
        .map(|&(key, name)| timer(kept, tools, now, panes, key, name))
        .collect();
    claude
        .into_iter()
        .chain(timers)
        .map(|job| match held.job_paused(&job.key) {
            Some(at) => {
                let why = held.job_why(&job.key).to_string();
                let who = held.who(&job.key);
                held_job(job, at, who, &why)
            }
            None => job,
        })
        .collect()
}
