#![allow(clippy::disallowed_methods)]

#[ctor::ctor(unsafe)]
fn test_home() {
    prw_dev_ui::testhome::TestHome::enter();
}

mod common;

mod activityfit;
mod autoscale;
mod badges;
mod board;
mod boardwindow;
mod builds;
mod chartfill;
mod chartlimits;
mod chartpress;
mod checklogview;
mod cloudvm;
mod costly;
mod costtable;
mod cutout;
mod daynav;
mod dayview;
mod digscard;
mod discard;
mod discuss;
mod done;
mod donebutton;
mod errors;
mod fivehour;
mod flight;
mod foldindent;
mod fonts;
mod gatebox;
mod goeson;
mod groomclock;
mod hailmary;
mod headerbuttons;
mod holds;
mod jobs;
mod jobset;
mod kept;
mod keys;
mod lanecounts;
mod lanehead;
mod lanes;
mod lanesfit;
mod lanetitle;
mod links;
mod live;
mod loadpanel;
mod look;
mod mdtable;
mod modebutton;
mod notes;
mod onecolumn;
mod opentitle;
mod panesfit;
mod paneswidth;
mod parked;
mod partsheet;
mod partslist;
mod partsrow;
mod pressheld;
mod prioritygate;
mod prioritypill;
mod queue;
mod queuecard;
mod quota;
mod released;
mod rowmenu;
mod rowslot;
mod run;
mod sectioncounts;
mod seen;
mod sessiongreyed;
mod sessionrow;
mod sessions;
mod sessionview;
mod settings;
mod settingscard;
mod sizecenter;
mod slow;
mod snapshot;
mod sources;
mod sourcescard;
mod stageviews;
mod states;
mod status;
mod steplinks;
mod tableresize;
mod tableslot;
mod testsjob;
mod testsnote;
mod text;
mod tight;
mod tips;
mod tooltipclick;
mod top;
mod topicscard;
mod tray;
mod usage;
mod usagecalendar;
mod usagelabels;
mod velocity;
mod watchdog;
mod weekchart;
mod whatsnew;
mod wheel;
mod widths;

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
