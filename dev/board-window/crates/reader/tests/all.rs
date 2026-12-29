#![allow(clippy::disallowed_methods)]

#[ctor::ctor(unsafe)]
fn test_home() {
    prw_dev_reader::testhome::TestHome::enter();
}

mod common;

mod agy;
mod buildcosts;
mod chart;
mod checklog;
mod clock;
mod cloudcompare;
mod dayscale;
mod daywho;
mod doneprice;
mod filechange;
mod hangcargo;
mod jobclock;
mod kinds;
mod originlock;
mod partsread;
mod reader;
mod readkept;
mod shipping;
mod toolsflight;
mod waiting;
mod whatsnew;
mod whole;

#[test]
fn every_test_file_is_listed_here() {
    let listed = include_str!("all.rs");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let missing: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".rs").map(String::from))
        .filter(|name| name != "all" && !listed.contains(&format!("mod {name};")))
        .collect();
    assert!(missing.is_empty(), "not in tests/all.rs: {missing:?}");
}
