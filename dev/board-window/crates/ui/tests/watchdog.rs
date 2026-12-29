use crate::common::Tools;
use prw_dev_ui::reader::procs::ps_by;
use prw_dev_ui::reader::watchdog;
use prw_dev_ui::reader::Kept;

#[test]
fn a_ps_that_exits_1_is_red_not_off() {
    let table = ps_by("/usr/bin/false");
    let why = table.as_ref().unwrap_err().to_string();
    assert!(why.starts_with("ps: exit 1"), "{why}");
    let t = Tools::new("watchdog-ps");
    let w = watchdog::read(
        &mut Kept::default(),
        &t.path().join("state"),
        &[],
        &table,
        0,
    );
    assert_eq!(w.running.as_ref().unwrap_err(), &why);
    let (_, tone, words) = prw_dev_ui::watchdog_words(&w);
    assert_eq!(tone, prw_ui::theme::Tone::Red);
    assert!(
        words.starts_with("ps: exit 1") && !words.contains("Off"),
        "{words}"
    );
    assert!(ps_by("/no/such/ps")
        .unwrap_err()
        .to_string()
        .starts_with("ps: "));
}
