use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const GB: u64 = 1024 * 1024 * 1024;
const LOOK: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(500);

pub struct RamPeak {
    over: Arc<AtomicBool>,
    peak: Arc<AtomicU64>,
    sampler: JoinHandle<()>,
}

impl RamPeak {
    pub fn used_bytes_from(vm_stat: &str, sysctl: &str) -> Option<u64> {
        fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
                .map(str::trim)
        }
        let page = vm_stat
            .split("page size of ")
            .nth(1)?
            .split(' ')
            .next()?
            .parse::<u64>()
            .ok()?;
        let pages = |key: &str| {
            value(vm_stat, key)?
                .trim_end_matches('.')
                .parse::<u64>()
                .ok()
        };
        let used = pages("Anonymous pages")?.saturating_sub(pages("Pages purgeable")?)
            + pages("Pages wired down")?
            + pages("Pages occupied by compressor")?;
        let _total: u64 = value(sysctl, "hw.memsize")?.parse().ok()?;
        Some(used * page)
    }

    pub fn used_bytes() -> Option<u64> {
        Self::used_bytes_from(
            &prw_core::process::command_output("vm_stat", &[]),
            &prw_core::process::command_output("sysctl", &["hw.memsize"]),
        )
    }

    pub fn start() -> RamPeak {
        let (over, peak) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU64::new(0)),
        );
        let (stop, seen) = (Arc::clone(&over), Arc::clone(&peak));
        let sampler = std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(used) = Self::used_bytes() {
                    seen.fetch_max(used, Ordering::Relaxed);
                }
                let mut waited = Duration::ZERO;
                while waited < LOOK && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(TICK);
                    waited += TICK;
                }
            }
        });
        RamPeak {
            over,
            peak,
            sampler,
        }
    }

    pub fn finish(self) -> u64 {
        self.over.store(true, Ordering::Relaxed);
        if self.sampler.join().is_err() {
            eprintln!("rampeak: sampler thread panicked");
        }
        if let Some(used) = Self::used_bytes() {
            self.peak.fetch_max(used, Ordering::Relaxed);
        }
        self.peak.load(Ordering::Relaxed)
    }

    pub fn gb(bytes: u64) -> Option<f64> {
        let tenths = u32::try_from((bytes * 10 + GB / 2) / GB).ok()?;
        (bytes > 0).then(|| f64::from(tenths) / 10.0)
    }

    pub fn words(bytes: u64) -> String {
        Self::gb(bytes).map_or(String::new(), |gb| format!(" · RAM peak {gb:.1} GB"))
    }
}
