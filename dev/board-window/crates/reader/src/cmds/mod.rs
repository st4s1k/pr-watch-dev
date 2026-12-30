pub mod autopick;
pub mod devhome;
pub mod files;
pub mod lanemark;
pub mod livestream;
pub mod optimizer;
pub mod securityscan;
pub mod setsetting;
pub mod usage;
pub mod uxaudit;

use std::path::PathBuf;

pub mod docsweep {
    pub mod sweep {
        pub const DOCS_SWEEP: &str = "pr-watch-docs-sweep";
    }
}

pub mod groomcheck {
    pub const SWEEP: &str = "pr-watch-groom-sweep";
}

pub mod targetsweep {
    pub const NET_FAILED: &str = "target-net.failed";
}

pub mod refactorfind {
    pub struct RefactorAudit;

    impl RefactorAudit {
        pub const READ_STAMP: &str = ".finder-read";
        pub const DIFF_READ_STAMP: &str = ".finder-diff-read";
    }
}

pub mod digadd {
    pub struct DigAdd;

    impl DigAdd {
        pub const MARK: &str = "Dig: queued";
    }
}

pub fn tools_folder() -> Option<PathBuf> {
    std::env::var_os("PR_WATCH_TOOLS")
        .or_else(|| std::env::var_os("PRW_DEV_TOOLS"))
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|e| crate::program::Program::tools_of(&e))
        })
        .or_else(|| devhome::DevHome::mac().saved_tools())
}
