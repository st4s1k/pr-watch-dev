#![allow(dead_code)]

use jiff::tz::TimeZone;
use jiff::Timestamp;
use prw_dev::reader::buildcosts::Built;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

mod checkcase;
mod httprequest;
mod httpserver;
mod keychain;
mod lanes;
mod progress;
mod reads;
mod repo;
mod traced;
#[allow(unused_imports)]
pub use checkcase::*;
#[allow(unused_imports)]
pub use httprequest::*;
#[allow(unused_imports)]
pub use httpserver::*;
#[allow(unused_imports)]
pub use keychain::*;
#[allow(unused_imports)]
pub use lanes::*;
#[allow(unused_imports)]
pub use progress::*;
#[allow(unused_imports)]
pub use reads::*;
#[allow(unused_imports)]
pub use repo::*;
#[allow(unused_imports)]
pub use traced::*;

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

pub fn title(list: &Value) -> String {
    list.as_str().unwrap().to_string()
}

pub fn first(h: &Value) -> String {
    title(&h["title"]).chars().take(30).collect()
}

pub fn error_label(row: &prw_dev::reader::errors::ErrorRow) -> String {
    row.message.strip_prefix(&row.id).map_or_else(
        || row.message.clone(),
        |w| format!("{} {}", w.trim(), row.id),
    )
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

pub fn second_name(file: &Path) -> PathBuf {
    let old = file.with_file_name("second-name");
    fs::hard_link(file, &old).unwrap();
    old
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

pub fn ensure_host_built() {
    static BUILT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    BUILT.get_or_init(|| {
        let tools = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let repo = prw_dev::program::Program::repo_of(tools);
        let release = repo.join("target/release/pr-watch-session");
        let debug = repo.join("target/debug/pr-watch-session");
        if release.is_file() || debug.is_file() {
            return;
        }
        let status = std::process::Command::new(prw_dev::program::Program::cargo())
            .args(["build", "-p", "prw-host", "--manifest-path"])
            .arg(repo.join("Cargo.toml"))
            .status()
            .unwrap();
        assert!(status.success(), "cargo build -p prw-host failed");
    });
}

pub fn short_sock_root(base: &Path, tag: &str) -> PathBuf {
    let leaf = format!("prw-{tag}-{}", std::process::id());
    let short = Path::new("/tmp").join(&leaf);
    let _ = fs::remove_dir_all(&short);
    if fs::create_dir_all(&short).is_ok() {
        return short;
    }
    let fallback = base.join(&leaf);
    let _ = fs::remove_dir_all(&fallback);
    fs::create_dir_all(&fallback).unwrap();
    fallback
}
