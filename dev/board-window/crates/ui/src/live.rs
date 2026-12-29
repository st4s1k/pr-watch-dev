pub use prw_dev_reader::live::{
    guarded, its_own, latest, load_limit, quiet, read, read_built, read_from, wakes, Latest,
    LatestSender, Pace, Reading, MIN_GAP,
};

use crate::cmds::devhome::DevHome;
use crate::filechange::FileChange;
use crate::reader::Kept;
use eframe::egui::Context;
use notify::{Config, PollWatcher, RecursiveMode, Watcher};
use prw_types::seen::{Passed, Seen};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(60);
const SEEN_FOR: Duration = Duration::from_secs(2);
const POLL_EVERY: Duration = Duration::from_millis(50);
const WATCHED: [&str; 4] = ["state", "queue", "sessions", "topics"];
pub const MAX_GAP: Duration = Duration::from_secs(5);

pub fn backoff_gap(spent: Duration, max_gap: Duration) -> Duration {
    MIN_GAP.max(spent.saturating_mul(2)).min(max_gap)
}

pub fn next_gap(spent: Duration) -> Duration {
    backoff_gap(spent, MAX_GAP)
}

fn same(a: &Reading, b: &Reading) -> bool {
    match (a, b) {
        (Ok(x), Ok(y)) => x.same(y),
        (Err(x), Err(y)) => x.to_string() == y.to_string(),
        _ => false,
    }
}

pub struct Live {
    pub rx: Latest<Reading>,
    pub wake: SyncSender<()>,
    pub news: SyncSender<()>,
    pub slow: Option<crate::slow::Slow>,
    pub took: Arc<AtomicU64>,
    pub frames: Arc<Seen>,
}

impl Live {
    pub fn unread(ctx: Context, passed: Passed) -> (Live, Eyes, Receiver<()>) {
        let (wake, woken) = sync_channel::<()>(1);
        let seen_wake = wake.clone();
        let frames = Arc::new(Seen::new(
            SEEN_FOR,
            passed,
            Box::new(move || {
                let _ = seen_wake.try_send(());
            }),
        ));
        let eyes = Eyes {
            wake: wake.clone(),
            frames: Arc::clone(&frames),
            ctx: Some(ctx),
        };
        let (_, rx) = latest::<Reading>();
        let live = Live {
            rx,
            news: wake.clone(),
            wake,
            slow: None,
            took: Arc::new(AtomicU64::new(0)),
            frames,
        };
        (live, eyes, woken)
    }
}

fn watch_all<W: Watcher + Send + 'static>(mut watcher: W, tools: &Path) -> Box<dyn Watcher + Send> {
    let mut paths = watcher.paths_mut();
    for folder in WATCHED {
        let dir = DevHome::of(tools).join(folder);
        if dir.exists() {
            let _ = paths.add(&dir, RecursiveMode::Recursive);
        }
    }
    let _ = paths.commit();
    Box::new(watcher)
}

#[derive(Clone)]
pub struct Eyes {
    wake: SyncSender<()>,
    frames: Arc<Seen>,
    ctx: Option<Context>,
}

impl Eyes {
    pub fn news(&self) {
        if self.frames.is_seen() {
            let _ = self.wake.try_send(());
        } else if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }
}

fn watching(tools: &Path, poll: bool, eyes: Eyes) -> Option<Box<dyn Watcher + Send>> {
    let on_event = move |event: notify::Result<notify::Event>| {
        if FileChange::of(&event).is_some_and(|e| wakes(&e.paths)) {
            eyes.news();
        }
    };
    if poll {
        let cfg = Config::default()
            .with_poll_interval(POLL_EVERY)
            .with_compare_contents(true);
        PollWatcher::new(on_event, cfg)
            .ok()
            .map(|w| watch_all(w, tools))
    } else {
        notify::recommended_watcher(on_event)
            .ok()
            .map(|w| watch_all(w, tools))
    }
}

pub fn start(tools: &Path, ctx: Option<Context>) -> Live {
    crate::quota_beat::QuotaBeat::start(tools);
    run(tools, ctx, false, Pace::LIVE, since_now(), MAX_GAP, read)
}

pub fn start_built(tools: &Path, ctx: Option<Context>, built: Option<&str>) -> Live {
    crate::quota_beat::QuotaBeat::start(tools);
    let built = built.map(str::to_string);
    let binary = std::env::current_exe().ok();
    run(
        tools,
        ctx,
        false,
        Pace::LIVE,
        since_now(),
        MAX_GAP,
        move |tools, kept| read_built(tools, kept, built.as_deref(), binary.as_deref()),
    )
}

pub fn start_with(
    tools: &Path,
    ctx: Option<Context>,
    read: impl Fn(&Path, &mut Kept) -> Reading + Send + 'static,
) -> Live {
    run(
        tools,
        ctx,
        true,
        Pace::ALWAYS_SEEN,
        since_now(),
        MAX_GAP,
        read,
    )
}

pub fn start_paced(
    tools: &Path,
    ctx: Option<Context>,
    pace: Pace,
    passed: Passed,
    read: impl Fn(&Path, &mut Kept) -> Reading + Send + 'static,
) -> Live {
    run(tools, ctx, true, pace, passed, MAX_GAP, read)
}

pub fn start_capped(
    tools: &Path,
    ctx: Option<Context>,
    pace: Pace,
    passed: Passed,
    max_gap: Duration,
    read: impl Fn(&Path, &mut Kept) -> Reading + Send + 'static,
) -> Live {
    run(tools, ctx, true, pace, passed, max_gap, read)
}

fn since_now() -> Passed {
    let base = Instant::now();
    Box::new(move || base.elapsed())
}

fn run(
    tools: &Path,
    ctx: Option<Context>,
    poll: bool,
    pace: Pace,
    passed: Passed,
    max_gap: Duration,
    read: impl Fn(&Path, &mut Kept) -> Reading + Send + 'static,
) -> Live {
    let (wake, woken) = sync_channel::<()>(1);
    let keep = wake.clone();
    let (send, rx) = latest::<Reading>();
    let seen_wake = wake.clone();
    let frames = Arc::new(Seen::new(
        pace.seen_for,
        passed,
        Box::new(move || {
            let _ = seen_wake.try_send(());
        }),
    ));
    let eyes = Eyes {
        wake: wake.clone(),
        frames: Arc::clone(&frames),
        ctx: ctx.clone(),
    };
    let (news, heard) = sync_channel::<()>(1);
    let (told, open) = (eyes.clone(), send.clone_open());
    std::thread::spawn(move || {
        while heard.recv().is_ok() && open() {
            told.news();
        }
    });
    let mut _watcher = watching(tools, poll, eyes.clone());
    let tools = tools.to_path_buf();
    let took = Arc::new(AtomicU64::new(0));
    let timed = Arc::clone(&took);
    std::thread::spawn(move || {
        let mut last: Option<Instant> = None;
        let mut gap = MIN_GAP;
        let mut shown: Option<Reading> = None;
        let mut kept = Kept::default();
        let mut home = DevHome::of(&tools);
        loop {
            if last.is_some() {
                match woken.recv_timeout(pace.net) {
                    Ok(()) => {
                        while woken.recv_timeout(QUIET).is_ok() {}
                        if let Some(at) = last {
                            std::thread::sleep(gap.saturating_sub(at.elapsed()));
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            if DevHome::of(&tools) != home {
                home = DevHome::of(&tools);
                _watcher = watching(&tools, poll, eyes.clone());
            }
            let began = Instant::now();
            let reading = read(&tools, &mut kept);
            last = Some(Instant::now());
            let spent = began.elapsed();
            gap = backoff_gap(spent, max_gap);
            let ms = u64::try_from(spent.as_micros().div_ceil(1000)).unwrap_or(u64::MAX);
            timed.store(ms, Ordering::Relaxed);
            if shown.as_ref().is_some_and(|last| same(last, &reading)) {
                continue;
            }
            shown = Some(match &reading {
                Ok(read) => Ok(Arc::clone(read)),
                Err(why) => Err(why.again()),
            });
            if send.put(reading).is_err() {
                return;
            }
            if let Some(ctx) = &ctx {
                ctx.request_repaint();
            }
        }
    });
    Live {
        rx,
        news,
        wake: keep,
        slow: None,
        took,
        frames,
    }
}
