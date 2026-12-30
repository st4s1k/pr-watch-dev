pub mod runner;
pub mod world;

use crate::cmds::githubrelease::{expected_assets, macos_assets};
use crate::reader::releases::NextRelease;
use crate::signals::Signals;
use prw_core::changelog::Changelog;
use prw_types::version::Version;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCAN_STOPPED_EXIT: i32 = 3;

pub const ARGS: &str = "<vX.Y.Z> [--dry-run] [--no-dmg] [--prerelease] [--resume] [--at-head] | --promote <vX.Y.Z> [--dry-run]";
pub const HELP: &str = "cuts and publishes a PR Watch release: validates the repo and version, runs tests, moves ## Unreleased into changelog/<version>.md, fetches GitHub build artifacts or builds locally via prw-bundle, scans built files, signs checksums when configured, tags and pushes atomically, and creates, uploads, and publishes the GitHub release.";

const USAGE: &str = "usage: prw-dev run release-cut vX.Y.Z [--dry-run] [--no-dmg] [--prerelease] [--resume] [--at-head]\n       prw-dev run release-cut --promote vX.Y.Z [--dry-run]";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseCutError {
    #[error("CHANGELOG.md does not start with a \"## Unreleased\" section: add the changes there")]
    MissingUnreleased,
    #[error("the \"## Unreleased\" section of CHANGELOG.md is empty")]
    EmptyUnreleased,
    #[error("{0}: a release is named like v1.2.0")]
    BadVersion(String),
    #[error("{0} exists already")]
    TagExists(String),
    #[error("{version} is not newer than {newest}, the newest release")]
    NotNewer { version: String, newest: String },
    #[error("the build made no {0}, which the updater looks for")]
    MissingFile(String),
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    ScanStopped(String),
    #[error("stopped by signal {0}")]
    Signalled(i32),
    #[error("{0}")]
    Failed(String),
}

impl ReleaseCutError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => 2,
            Self::ScanStopped(_) => SCAN_STOPPED_EXIT,
            Self::Signalled(sig) => 128 + sig,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CutMode {
    #[default]
    Normal,
    Promote,
    Resume,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssetMode {
    #[default]
    WithDmg,
    NoDmg,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReleaseChannel {
    #[default]
    Full,
    Prerelease,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CutArgs {
    pub version: String,
    pub mode: CutMode,
    pub assets: AssetMode,
    pub channel: ReleaseChannel,
    pub dry_run: bool,
    pub at_head: bool,
}

impl CutArgs {
    pub fn no_dmg(&self) -> bool {
        self.assets == AssetMode::NoDmg
    }

    pub fn prerelease(&self) -> bool {
        self.channel == ReleaseChannel::Prerelease
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CutArgOutcome {
    Run(CutArgs),
    Help,
}

impl CutArgs {
    pub fn parse(args: &[String]) -> Result<CutArgOutcome, ReleaseCutError> {
        let mut parsed = Self::default();
        let mut promote = false;
        let mut resume = false;
        let mut version: Option<String> = None;
        for arg in args {
            match arg.as_str() {
                "--dry-run" => parsed.dry_run = true,
                "--no-dmg" => parsed.assets = AssetMode::NoDmg,
                "--prerelease" => parsed.channel = ReleaseChannel::Prerelease,
                "--promote" => promote = true,
                "--resume" => resume = true,
                "--at-head" => parsed.at_head = true,
                "-h" | "--help" => return Ok(CutArgOutcome::Help),
                other if other.starts_with('-') => {
                    return Err(ReleaseCutError::Usage(format!(
                        "unknown option {other} (see prw-dev run release-cut --help)"
                    )));
                }
                other => {
                    if version.is_some() {
                        return Err(ReleaseCutError::Usage(USAGE.to_string()));
                    }
                    version = Some(other.to_string());
                }
            }
        }
        let Some(version) = version else {
            return Err(ReleaseCutError::Usage(USAGE.to_string()));
        };
        if parsed.prerelease() && promote {
            return Err(ReleaseCutError::Usage(
                "--prerelease and --promote: one or the other".to_string(),
            ));
        }
        if promote && resume {
            return Err(ReleaseCutError::Usage(
                "--promote and --resume: one or the other".to_string(),
            ));
        }
        parsed.mode = if promote {
            CutMode::Promote
        } else if resume {
            CutMode::Resume
        } else {
            CutMode::Normal
        };
        parsed.version = version;
        Ok(CutArgOutcome::Run(parsed))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangelogCut {
    pub changelog: String,
    pub release_file: String,
    pub notes: String,
}

impl ChangelogCut {
    pub fn is_valid_version(version: &str) -> bool {
        Version::is_release(version)
            && version
                .bytes()
                .skip(1)
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
    }

    pub fn validate_version_format(version: &str) -> Result<(), ReleaseCutError> {
        if Self::is_valid_version(version) {
            return Ok(());
        }
        let shown = if version.is_empty() {
            "no version"
        } else {
            version
        };
        Err(ReleaseCutError::BadVersion(shown.to_string()))
    }

    pub fn cut(changelog: &str, version: &str, day: &str) -> Result<Self, ReleaseCutError> {
        let first = changelog.lines().find(|line| line.starts_with("## "));
        if first.is_none_or(|line| line.trim_end() != "## Unreleased") {
            return Err(ReleaseCutError::MissingUnreleased);
        }
        let section = Changelog(changelog).unreleased();
        let body = section.split_once('\n').map_or("", |(_, rest)| rest);
        let note_lines: Vec<&str> = body.lines().skip_while(|line| line.is_empty()).collect();
        if note_lines.iter().all(|line| line.trim().is_empty()) {
            return Err(ReleaseCutError::EmptyUnreleased);
        }
        let notes = format!("{}\n", note_lines.join("\n"));
        let release_file = format!("## {version} · {day}\n{body}");
        let titles = NextRelease::unreleased_titles(changelog);
        let entry = if titles.is_empty() {
            format!("- [{version}](changelog/{version}.md) · {day}")
        } else {
            format!(
                "- [{version}](changelog/{version}.md) · {day} · {}",
                titles.join("; ")
            )
        };
        let month = day.rsplit_once('-').map_or(day, |(prefix, _)| prefix);
        let updated = Self::rewrite_index(changelog, month, &entry);
        Ok(Self {
            changelog: updated,
            release_file,
            notes,
        })
    }

    pub fn check_version(
        version: &str,
        remote_tags: &[impl AsRef<str>],
        merged_tags: &[impl AsRef<str>],
    ) -> Result<(), ReleaseCutError> {
        Self::validate_version_format(version)?;
        let exists = remote_tags
            .iter()
            .map(AsRef::as_ref)
            .chain(merged_tags.iter().map(AsRef::as_ref))
            .any(|tag| tag == version);
        if exists {
            return Err(ReleaseCutError::TagExists(version.to_string()));
        }
        let all = remote_tags
            .iter()
            .map(|tag| tag.as_ref().to_string())
            .chain(merged_tags.iter().map(|tag| tag.as_ref().to_string()));
        if let Some(newest) = Version::newest_first(all).into_iter().next() {
            if !Version::newer(version, &newest) {
                return Err(ReleaseCutError::NotNewer {
                    version: version.to_string(),
                    newest,
                });
            }
        }
        Ok(())
    }

    pub fn notes_from_release(text: &str) -> String {
        let mut lines = text.lines().peekable();
        if lines.peek().is_some_and(|line| line.starts_with("## ")) {
            lines.next();
        }
        let body: Vec<&str> = lines.skip_while(|line| line.is_empty()).collect();
        if body.is_empty() {
            String::new()
        } else {
            format!("{}\n", body.join("\n"))
        }
    }

    pub fn upload_files(dir: &Path, version: &str) -> Result<Vec<PathBuf>, ReleaseCutError> {
        Self::upload_assets(dir, version, &expected_assets(version))
    }

    pub fn upload_macos_files(dir: &Path, version: &str) -> Result<Vec<PathBuf>, ReleaseCutError> {
        Self::upload_assets(dir, version, &macos_assets(version))
    }

    fn upload_assets(
        dir: &Path,
        version: &str,
        required: &[String],
    ) -> Result<Vec<PathBuf>, ReleaseCutError> {
        let mut files = Vec::new();
        for name in required {
            let path = dir.join(name);
            if !Self::non_empty_file(&path) {
                return Err(ReleaseCutError::MissingFile(name.clone()));
            }
            files.push(path);
        }
        for name in [
            format!("pr-watch-{version}.dSYM.zip"),
            format!("ticket-workflow-{version}.dSYM.zip"),
        ] {
            let path = dir.join(name);
            if Self::non_empty_file(&path) {
                files.push(path);
            }
        }
        Ok(files)
    }

    pub fn non_empty_file(path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    }

    fn rewrite_index(changelog: &str, month: &str, entry: &str) -> String {
        let month_heading = format!("## {month}");
        let mut out = Vec::new();
        let mut cut = false;
        let mut skipping = false;
        let mut placed = false;
        let mut after = false;
        for line in changelog.lines() {
            if !cut && line.trim_end() == "## Unreleased" {
                cut = true;
                skipping = true;
                continue;
            }
            if skipping && line.starts_with("## ") {
                skipping = false;
            }
            if skipping {
                continue;
            }
            if cut && !placed && line == month_heading {
                out.push(line);
                out.push("");
                out.push(entry);
                placed = true;
                after = true;
                continue;
            }
            if after && line.trim_matches([' ', '\t']).is_empty() {
                after = false;
                continue;
            }
            if cut && !placed && line.starts_with("## ") {
                out.push(&month_heading);
                out.push("");
                out.push(entry);
                out.push("");
                placed = true;
            }
            after = false;
            out.push(line);
        }
        if cut && !placed {
            out.push(&month_heading);
            out.push("");
            out.push(entry);
        }
        if out.is_empty() {
            String::new()
        } else {
            format!("{}\n", out.join("\n"))
        }
    }
}

pub fn main(args: &[String]) -> i32 {
    Signals::trap();
    let mut real = world::RealCutWorld::from_env();
    let mut cut_runner = runner::CutRunner::new(&mut real);
    cut_runner.run(args)
}
