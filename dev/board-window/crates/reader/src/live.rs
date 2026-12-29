use crate::error::Error;
use crate::reader::{Kept, Moment, MomentEnv};
use crate::snapshot::Snapshot;
use serde_json::json;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

pub const MIN_GAP: Duration = Duration::from_millis(250);
pub const EVERY: Duration = Duration::from_secs(30);
pub const SEEN_FOR: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub struct Pace {
    pub net: Duration,
    pub seen_for: Duration,
}

impl Pace {
    pub const LIVE: Pace = Pace {
        net: EVERY,
        seen_for: SEEN_FOR,
    };
    pub const ALWAYS_SEEN: Pace = Pace {
        net: EVERY,
        seen_for: Duration::MAX,
    };
}

pub type Reading = Result<Arc<Snapshot>, Error>;

struct Inner<T> {
    value: Option<T>,
    closed: bool,
}

struct Slot<T> {
    inner: Mutex<Inner<T>>,
    ready: Condvar,
}

pub struct Latest<T> {
    slot: Arc<Slot<T>>,
}

pub struct LatestSender<T> {
    slot: Weak<Slot<T>>,
}

pub fn latest<T>() -> (LatestSender<T>, Latest<T>) {
    let slot = Arc::new(Slot {
        inner: Mutex::new(Inner {
            value: None,
            closed: false,
        }),
        ready: Condvar::new(),
    });
    let tx = LatestSender {
        slot: Arc::downgrade(&slot),
    };
    (tx, Latest { slot })
}

impl<T> LatestSender<T> {
    pub fn put(&self, value: T) -> Result<(), T> {
        let Some(slot) = self.slot.upgrade() else {
            return Err(value);
        };
        let replaced = {
            let mut inner = slot
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let old = inner.value.replace(value);
            slot.ready.notify_one();
            old
        };
        drop(replaced);
        Ok(())
    }

    pub fn is_open(&self) -> bool {
        self.slot.strong_count() > 0
    }

    pub fn clone_open(&self) -> impl Fn() -> bool + Send + 'static
    where
        T: Send + 'static,
    {
        let weak = Weak::clone(&self.slot);
        move || weak.strong_count() > 0
    }
}

impl<T> Drop for LatestSender<T> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.upgrade() {
            let mut inner = slot
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.closed = true;
            slot.ready.notify_all();
        }
    }
}

impl<T> Latest<T> {
    pub fn try_take(&self) -> Option<T> {
        self.slot
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .value
            .take()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut inner = self
            .slot
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(value) = inner.value.take() {
                return Ok(value);
            }
            if inner.closed {
                return Err(RecvTimeoutError::Disconnected);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            let (guard, wait) = self
                .slot
                .ready
                .wait_timeout(inner, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner = guard;
            if wait.timed_out() && inner.value.is_none() {
                return Err(if inner.closed {
                    RecvTimeoutError::Disconnected
                } else {
                    RecvTimeoutError::Timeout
                });
            }
        }
    }
}

pub fn its_own(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let own = name.starts_with(".progress")
        || name.starts_with(".board-")
        || path.extension().is_some_and(|e| e == "tmp" || e == "lints");
    own || matches!(
        name,
        "prw-dev.front"
            | "prw-dev.lock"
            | "prw-dev-tray.lock"
            | "prw-dev.ask"
            | "live.log"
            | "trace.log"
    ) || path.extension().is_some_and(|e| e == "live")
        || name.starts_with("suite-")
}

pub fn quiet(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    path.extension().is_some_and(|e| e == "lock")
        || name.starts_with(".mac-")
        || matches!(
            name,
            ".watchdog-up"
                | ".watchdog-pids"
                | ".watchdog-held"
                | ".gate-ask"
                | "health.json"
                | "health-logins.json"
                | "standing-health.json"
        )
        || path.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|s| s.ends_with(".lock.d"))
        })
}

pub fn wakes(paths: &[PathBuf]) -> bool {
    !paths.iter().all(|p| its_own(p) || quiet(p))
}

pub fn read(tools: &Path, kept: &mut Kept) -> Reading {
    read_from(tools, kept, &MomentEnv::from_process())
}

pub fn read_built(
    tools: &Path,
    kept: &mut Kept,
    built: Option<&str>,
    binary: Option<&Path>,
) -> Reading {
    read_from_built(tools, kept, &MomentEnv::from_process(), built, binary)
}

pub fn read_from(tools: &Path, kept: &mut Kept, env: &MomentEnv) -> Reading {
    read_from_built(tools, kept, env, None, None)
}

fn read_from_built(
    tools: &Path,
    kept: &mut Kept,
    env: &MomentEnv,
    built: Option<&str>,
    binary: Option<&Path>,
) -> Reading {
    guarded(|| {
        let mut read = json!({});
        let moment = Moment::now_from(tools, Some(&mut *kept), env);
        moment.overlay(kept, &mut read);
        let topics = crate::topics::open(tools);
        let digs = crate::loops::digs::read_in_order(tools);
        let settle_flag = crate::settle::flag_modified(tools);
        let mut snap = Snapshot::from_read(&read, topics, digs, settle_flag);
        snap.load_limit = load_limit();
        snap.dev_mode = crate::away::Away::here().dev_mode();
        if built.is_some() {
            let procs = moment.table.as_deref().unwrap_or(&[]);
            snap.board_update = Arc::new(crate::whatsnew::status(tools, built, procs, binary));
        }
        crate::chart::Chart::fill_snapshot(&mut snap, &jiff::tz::TimeZone::system());
        Arc::new(snap)
    })
}

pub fn load_limit() -> Option<f32> {
    let path = std::env::var_os("PR_WATCH_CONFIG")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".pr-watch/config.json"))
        })?;
    let text = std::fs::read_to_string(path).ok()?;
    let config: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = config
        .pointer("/testfix/load")
        .or_else(|| config.get("testfix.load"))
        .and_then(serde_json::Value::as_f64)?;
    let limit = num_traits::ToPrimitive::to_f32(&raw)?;
    (limit > 0.0).then_some(limit)
}

pub fn guarded(read: impl FnOnce() -> Arc<Snapshot>) -> Reading {
    catch_unwind(AssertUnwindSafe(read)).map_err(|e| {
        let why = e
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_string()))
            .unwrap_or_default();
        Error::Failed(format!("the read broke: {why}"))
    })
}
