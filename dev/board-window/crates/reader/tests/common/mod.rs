#![allow(dead_code)]

use jiff::tz::TimeZone;
use jiff::Timestamp;
use prw_dev_reader::reader::buildcosts::Built;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

mod lanes;
mod reads;
mod repo;
#[allow(unused_imports)]
pub use lanes::*;
#[allow(unused_imports)]
pub use reads::*;
#[allow(unused_imports)]
pub use repo::*;

pub fn at(stamp: &str) -> Timestamp {
    let time: jiff::civil::DateTime = stamp.replace(' ', "T").parse().unwrap();
    time.to_zoned(TimeZone::system()).unwrap().timestamp()
}

pub fn built(units: f64, size: &str, kind: &str, minutes: Option<f64>) -> Built {
    Built {
        units,
        size: size.into(),
        kind: kind.into(),
        minutes,
        ..Built::default()
    }
}

static FRESH: AtomicUsize = AtomicUsize::new(0);

pub fn fresh(root: &Path, kind: &str, name: &str) -> PathBuf {
    let dir = root.join(format!(
        "{kind}-{name}-{}-{}",
        std::process::id(),
        FRESH.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

pub struct World(PathBuf);

impl World {
    pub fn new(name: &str) -> World {
        let dir = fresh(&std::env::temp_dir(), "board-window", name);
        for sub in ["state", "queue", "sessions"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let program = dir.join("board-window/target/release/prw-dev");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(
            &program,
            "#!/bin/bash\ndir=$PR_WATCH_TOOLS\n\
             if [ -e \"$dir/fail\" ]; then echo 'read broke' >&2; exit 1; fi\n\
             n=$(( $(cat \"$dir/count\" 2>/dev/null || echo 0) + 1 ))\n\
             echo $n > \"$dir/count\"\necho \"{\\\"n\\\": $n}\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        World(dir)
    }

    pub fn touch(&self, name: &str) {
        fs::write(
            self.0.join("state").join(name),
            Instant::now().elapsed().as_nanos().to_string(),
        )
        .unwrap();
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Tools(PathBuf);

impl Tools {
    pub fn new(name: &str) -> Tools {
        let dir = fresh(Path::new(env!("CARGO_TARGET_TMPDIR")), "tools", name);
        fs::create_dir_all(dir.join("dev")).unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .arg(&dir)
            .status()
            .unwrap();
        assert!(init.success());
        Tools(dir.join("dev"))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn file(&self, rel: &str, text: &str) {
        let at = self.0.join(rel);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }

    pub fn priority(&self, sub: &str, id: &str, level: &str) {
        let at = self.0.join(format!("queue/{sub}/{id}.json"));
        let mut item: Value = serde_json::from_str(&fs::read_to_string(&at).unwrap()).unwrap();
        item["priority"] = level.into();
        fs::write(at, item.to_string()).unwrap();
    }

    pub fn item(&self, sub: &str, id: &str, extra: Value) {
        let lane = sub.rsplit('/').next().unwrap();
        let mut item = serde_json::json!({"id": id, "title": format!("Title of {id}."), "size": "S", "kind": "feature",
            "lane": lane, "queued": "2026-10-20 10:00"});
        let Value::Object(map) = extra else {
            panic!("extra is not an object");
        };
        for (key, value) in map {
            item[key] = value;
        }
        self.file(&format!("queue/{sub}/{id}.json"), &item.to_string());
        self.file(
            &format!("queue/items/{id}.md"),
            &format!("Why: {id} text.\n"),
        );
    }
}

impl Drop for Tools {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}
