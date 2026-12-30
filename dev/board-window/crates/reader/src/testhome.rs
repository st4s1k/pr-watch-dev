use crate::cmds::devhome::DevHome;
use crate::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const HOME_STALE_AFTER: Duration = Duration::from_hours(24);

pub struct TestHome;

impl TestHome {
    pub const MARKER: &'static str = "PRW_DEV_UNDER_TEST";

    pub fn clean_stale_homes(out_dir: &Path) {
        let Ok(entries) = fs::read_dir(out_dir) else {
            return;
        };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("prw-dev-") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if meta.is_dir() && now.duration_since(modified).unwrap_or_default() > HOME_STALE_AFTER
            {
                if let Err(err) = fs::remove_dir_all(&path) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("testhome: could not remove {}: {err}", path.display());
                    }
                }
            }
        }
    }

    fn tool_dir(var: &str, home: &Path, sub: &str) -> PathBuf {
        if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return PathBuf::from(dir);
        }
        let from_home = home.join(sub);
        if from_home.exists() {
            return from_home;
        }
        DevHome::real_user_home()
            .map(|real| real.join(sub))
            .filter(|path| path.exists())
            .unwrap_or(from_home)
    }

    fn host_exe(base_home: &Path) -> Option<PathBuf> {
        let name = prw_core::session::start::host_exe_name();
        let mut dirs = Vec::new();
        if let Some(dev) = std::env::var_os("PR_WATCH_DEV_HOME").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(dev).join("bin"));
        }
        if !base_home.as_os_str().is_empty() {
            dirs.push(base_home.join(".pr-watch-dev/bin"));
        }
        if let Some(real) = DevHome::real_user_home() {
            dirs.push(real.join(".pr-watch-dev/bin"));
        }
        dirs.into_iter()
            .map(|dir| dir.join(&name))
            .find(|path| path.is_file())
    }

    fn link_host_exe(base_home: &Path, dev: &Path) -> Result<(), Error> {
        let Some(src) = Self::host_exe(base_home) else {
            return Ok(());
        };
        let dest = dev
            .join("bin")
            .join(prw_core::session::start::host_exe_name());
        if dest.is_file() {
            return Ok(());
        }
        if dest.symlink_metadata().is_ok() {
            if let Err(err) = fs::remove_file(&dest) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("testhome: could not remove {}: {err}", dest.display());
                }
            }
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let target = fs::canonicalize(&src).unwrap_or(src);
        #[cfg(unix)]
        match std::os::unix::fs::symlink(&target, &dest) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(err) => Err(err.into()),
        }
        #[cfg(not(unix))]
        {
            fs::copy(&target, &dest)?;
            Ok(())
        }
    }

    fn suite_home(out_dir: &Path) -> Result<(PathBuf, PathBuf), Error> {
        let tag = std::env::var("NEXTEST_RUN_ID")
            .ok()
            .filter(|id| !id.is_empty())
            .map_or_else(
                || std::process::id().to_string(),
                |id| id.chars().take(12).collect(),
            );
        Self::clean_stale_homes(out_dir);
        let home = out_dir.join(format!("prw-dev-{tag}"));
        let dev = home.join(".pr-watch-dev");
        fs::create_dir_all(&dev)?;
        fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = Test\n\temail = test@example.com\n",
        )?;
        Ok((home, dev))
    }

    pub fn pairs(out_dir: &Path) -> Result<Vec<(&'static str, String)>, Error> {
        let base_home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let cargo_home = Self::tool_dir("CARGO_HOME", &base_home, ".cargo");
        let rustup_home = Self::tool_dir("RUSTUP_HOME", &base_home, ".rustup");
        let (home, dev) = Self::suite_home(out_dir)?;
        Self::link_host_exe(&base_home, &dev)?;
        Ok(vec![
            ("CARGO_HOME", cargo_home.display().to_string()),
            ("RUSTUP_HOME", rustup_home.display().to_string()),
            ("HOME", home.display().to_string()),
            (
                "GIT_CONFIG_GLOBAL",
                home.join(".gitconfig").display().to_string(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
            ("GIT_CONFIG_COUNT", "0".to_string()),
            ("GIT_CONFIG_PARAMETERS", String::new()),
            ("PR_WATCH_DEV_HOME", dev.display().to_string()),
            (crate::standing::ENV_FILE, String::new()),
            (Self::MARKER, "1".to_string()),
        ])
    }

    pub fn enter() {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        if set(Self::MARKER) {
            return;
        }
        let pairs = Self::pairs(&std::env::temp_dir())
            .unwrap_or_else(|why| panic!("no temp home for the tests: {why}"));
        for (name, value) in pairs {
            std::env::set_var(name, value);
        }
    }
}
