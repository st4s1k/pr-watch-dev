mod world;

use crate::common::Tools;
use prw_dev::reader::errors;
use prw_dev::reader::Kept;

#[test]
fn unreadable_state_files_are_named_not_empty() {
    use prw_dev::errors::watch::{CHECKED, CHECK_NOW};
    use prw_dev::reader::landed::{self, Open, FILE as LANDED};
    use std::collections::BTreeMap;
    use std::fs;

    let t = Tools::new("errors-landed-unread");
    let state = t.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let now = prw_dev::reader::moment::local("2026-10-31T12:00:00").unwrap();

    let mut titles = BTreeMap::new();
    titles.insert(
        "an item".into(),
        Open {
            taken: 0,
            ids: vec![],
            queued: false,
        },
    );
    assert!(landed::landed(&mut Kept::default(), t.path(), &titles).is_ok());
    fs::write(state.join(LANDED), [0xff, 0xfe]).unwrap();
    let why = landed::landed(&mut Kept::default(), t.path(), &titles)
        .err()
        .expect("unreadable landed file must fail")
        .to_string();
    assert_eq!(why, format!("state/{LANDED} cannot be read"));

    for file in [CHECK_NOW, CHECKED] {
        let path = state.join(file);
        fs::write(&path, [0xff, 0xfe]).unwrap();
        let got = errors::read(&mut Kept::default(), t.path(), &[], true, &now).unwrap();
        let want = format!("Errors: state/{file} cannot be read");
        assert!(got.bad.contains(&want), "{file}: {:?}", got.bad);
        fs::remove_file(&path).unwrap();
    }
}
