mod dark;
mod handover;
mod look;
mod pressure;
mod sleep;
mod sonarnet;

use crate::common;
use common::Tools;
use prw_dev::reader::procs::ps_lines;
use prw_dev::reader::watchdog;
use prw_dev::reader::Kept;

#[test]
fn the_watchdog_runs_when_its_command_is_in_the_table() {
    let t = Tools::new("watchdog-runs");
    let state = t.path().join("state");
    let on = Ok(ps_lines("  10     1    01:00:05 /x/board-window/target/release/prw-dev run watch\n  11    10       00:30 sleep 5\n"));
    let off = Ok(ps_lines("  11    10       00:30 sleep 5\n"));
    let log = ["2026-10-30 06:40 watchdog: the bug runner stuck at Check".to_string()];
    let w = watchdog::read(&mut Kept::default(), &state, &log, &on, 0);
    assert_eq!(w.running, Ok(true));
    assert_eq!(w.last, "06:40 the bug runner stuck at Check");
    for held in ["tmux new-session -d -s pr-watch-watchdog /usr/sbin/taskpolicy -c utility caffeinate -i /x/board-window/target/release/prw-dev run watch", "claude -p look at prw-dev run watch", "/x/board-window/target/release/prw-dev run watchful"] {
        let only = Ok(ps_lines(&format!("  12     1    01:00:05 {held}\n")));
        assert_eq!(watchdog::read(&mut Kept::default(), &state, &[], &only, 0).running, Ok(false), "{held}");
    }
    assert_eq!((w.doctors, w.full.len()), (0, 0));
    assert_eq!(
        watchdog::read(&mut Kept::default(), &state, &[], &off, 0).running,
        Ok(false)
    );
}
