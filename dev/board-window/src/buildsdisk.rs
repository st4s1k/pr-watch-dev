use crate::diskfull::DiskFull;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const VOLUME: &str = "/Volumes/prw-work";
const VOLUME_ENV: &str = "PR_WATCH_BUILDS_VOLUME";
pub const WORK_ROOT: &str = "pr-watch-work.noindex";
pub const WORKTREE_FOLDERS: [&str; 2] = ["pr-watch-work.noindex/", "prw-builds/"];
pub const NO_LOG: &str = ".fseventsd/no_log";
pub const NO_INDEX: &str = ".metadata_never_index";
pub const NOT_MOUNTED: &str =
    "builds volume prw-work not mounted: cargo builds on the main disk (prw-dev run setup builds)";

pub struct BuildsDisk {
    mount: PathBuf,
}

impl BuildsDisk {
    pub fn here() -> BuildsDisk {
        let mount = std::env::var_os(VOLUME_ENV)
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from(VOLUME), PathBuf::from);
        BuildsDisk { mount }
    }

    #[must_use]
    pub fn with_volume(mut self, path: impl Into<PathBuf>) -> Self {
        self.mount = path.into();
        self
    }

    pub fn work_root(&self) -> PathBuf {
        self.mount.join(WORK_ROOT)
    }

    pub fn parse_reading(
        load: [f32; 3],
        cores: usize,
        limit: f32,
        texts: &crate::loadreading::Texts,
    ) -> crate::loadreading::Reading {
        let is_provider = |name: &str| prw_core::cli::Cli::parse(name).is_some();
        let mut reading =
            crate::loadreading::Reading::parse(load, cores, limit, texts, is_provider);
        reading.procs = (!texts.ps.trim().is_empty()).then(|| {
            prw_ui::procs::Procs::parse_with_folders(&texts.ps, is_provider, &WORKTREE_FOLDERS)
        });
        reading
    }

    pub fn reading() -> crate::loadreading::Reading {
        let builds = Self::here();
        let df_builds = builds.mounted().then(|| {
            prw_core::process::command_output("df", &["-k", &builds.mount().to_string_lossy()])
        });
        let ps = std::cell::RefCell::new(String::new());
        let is_provider = |name: &str| prw_core::cli::Cli::parse(name).is_some();
        let mut reading = crate::loadreading::Reading::read_with(
            |program, args| {
                let out = prw_core::process::command_output(program, args);
                if program == "ps" {
                    *ps.borrow_mut() = out;
                    return String::new();
                }
                out
            },
            df_builds,
            crate::live::load_limit(),
            is_provider,
        );
        let ps = ps.into_inner();
        reading.procs = (!ps.trim().is_empty())
            .then(|| prw_ui::procs::Procs::parse_with_folders(&ps, is_provider, &WORKTREE_FOLDERS));
        reading
    }

    pub fn mount(&self) -> &Path {
        &self.mount
    }

    pub fn mounted(&self) -> bool {
        let device = |path: &Path| std::fs::metadata(path).map(|m| m.dev()).ok();
        let above = self.mount.parent().and_then(device);
        device(&self.mount).is_some_and(|own| above.is_some_and(|up| up != own))
    }

    pub fn free_gb(&self) -> Option<f64> {
        self.mounted().then(|| DiskFull::free_gb(&self.mount))
    }
}
