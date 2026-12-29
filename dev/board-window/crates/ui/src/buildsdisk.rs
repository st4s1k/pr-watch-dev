pub use prw_dev_reader::buildsdisk::{
    BuildsDisk, NOT_MOUNTED, NO_INDEX, NO_LOG, WORKTREE_FOLDERS, WORK_ROOT,
};

pub fn parse_reading(
    load: [f32; 3],
    cores: usize,
    limit: f32,
    texts: &crate::loadreading::Texts,
) -> crate::loadreading::Reading {
    let is_provider = |name: &str| prw_core::cli::Cli::parse(name).is_some();
    let mut reading = crate::loadreading::Reading::parse(load, cores, limit, texts, is_provider);
    reading.procs = (!texts.ps.trim().is_empty()).then(|| {
        prw_ui::procs::Procs::parse_with_folders(&texts.ps, is_provider, &WORKTREE_FOLDERS)
    });
    reading
}

pub fn reading() -> crate::loadreading::Reading {
    let builds = BuildsDisk::here();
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
