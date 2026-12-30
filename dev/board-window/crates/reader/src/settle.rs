use crate::cmds::devhome::DevHome;
use crate::devchat::DevChat;
use std::fs;
use std::path::Path;

pub const FLAG: &str = "state/.settle-clear";
pub const HANDOVER: &str = "state/settle-handover.md";
pub const STALE_SECS: u64 = 300;

pub fn dock_owned(flag: &Path) -> bool {
    fs::read_to_string(flag).is_ok_and(|owner| DevChat::is_name(owner.trim()))
}

pub fn flag_modified(tools: &Path) -> Option<std::time::SystemTime> {
    let flag = DevHome::of(tools).join(FLAG);
    let made = fs::metadata(&flag).and_then(|meta| meta.modified()).ok()?;
    dock_owned(&flag).then_some(made)
}

pub fn clear_flag(tools: &Path) {
    let flag = DevHome::of(tools).join(FLAG);
    if let Err(err) = fs::remove_file(&flag) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!("settle: could not remove {}: {err}", flag.display());
        }
    }
}

pub fn is_fresh(
    made: std::time::SystemTime,
    busy_at: std::time::SystemTime,
    now: std::time::SystemTime,
) -> bool {
    let young = now
        .duration_since(made)
        .map_or(true, |age| age.as_secs() <= STALE_SECS);
    made >= busy_at && young
}

pub fn fresh_flag(
    tools: &Path,
    busy_at: std::time::SystemTime,
    now: std::time::SystemTime,
) -> bool {
    let flag = DevHome::of(tools).join(FLAG);
    let Some(made) = flag_modified(tools) else {
        return false;
    };
    is_fresh(made, busy_at, now) && fs::remove_file(&flag).is_ok()
}
