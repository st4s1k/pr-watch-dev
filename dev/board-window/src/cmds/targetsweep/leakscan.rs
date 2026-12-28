use super::disk::Disk;
use super::HOUR;
use crate::cmds::devhome::DevHome;
use crate::cmds::files::say;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const KEEP_NEWEST: usize = 2;
const ACTIVE_WINDOW: Duration = Duration::from_secs(2 * HOUR);
const MADE_DIR: &str = "leak-scan/rewrite/made";
const PREFIX: &str = "release-";

struct ReleaseRun {
    path: PathBuf,
    mtime: SystemTime,
}

pub(super) struct LeakScan;

impl LeakScan {
    fn is_active(mtime: SystemTime, now: SystemTime) -> bool {
        now.duration_since(mtime)
            .map_or(true, |d| d < ACTIVE_WINDOW)
    }

    fn collect(made: &Path) -> Vec<ReleaseRun> {
        let Ok(entries) = fs::read_dir(made) else {
            return vec![];
        };
        let mut runs = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_str().is_some_and(|s| s.starts_with(PREFIX)) {
                continue;
            }
            let path = entry.path();
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let Some(mtime) = Disk::newest(&path) else {
                continue;
            };
            runs.push(ReleaseRun { path, mtime });
        }
        runs.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| b.path.cmp(&a.path)));
        runs
    }

    pub fn sweep(tools: &Path, now: SystemTime) -> Vec<String> {
        let made = DevHome::of(tools).join(MADE_DIR);
        let runs = Self::collect(&made);
        let mut deleted: usize = 0;
        let mut freed: u64 = 0;
        let mut said = Vec::new();
        for run in runs.into_iter().skip(KEEP_NEWEST) {
            if Self::is_active(run.mtime, now) {
                continue;
            }
            let size = Disk::size(&run.path);
            match fs::remove_dir_all(&run.path) {
                Ok(()) => {
                    deleted += 1;
                    freed += size;
                }
                Err(e) => {
                    let line =
                        format!("target-sweep: could not delete {}: {e}", run.path.display());
                    say(tools, &line);
                    said.push(line);
                }
            }
        }
        if deleted > 0 {
            let noun = if deleted == 1 { "folder" } else { "folders" };
            let line = format!(
                "target-sweep: deleted {deleted} old leak-scan release {noun}, {} GB freed",
                Disk::gb(freed)
            );
            say(tools, &line);
            said.push(line);
        }
        said
    }
}
