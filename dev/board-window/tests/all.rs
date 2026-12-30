#![allow(clippy::disallowed_methods)]

#[ctor::ctor(unsafe)]
fn test_home() {
    prw_dev::testhome::TestHome::enter();
}

#[path = "common/clonekit.rs"]
mod clonekit;
mod common;
#[path = "common/queueworld.rs"]
mod queueworld;
#[path = "common/sessionkit.rs"]
mod sessionkit;
#[path = "common/shipkit.rs"]
mod shipkit;
mod usagecase;
#[path = "common/watchkit.rs"]
mod watchkit;

mod agentspan;
mod agylog;
mod answerfile;
mod appbundle;
mod artifact;
mod autopick;
mod autoscale;
mod batch;
mod boardwindow;
mod branches;
mod brokentests;
mod bugitems;
mod buildloop;
mod buildloopreal;
mod buildsdisk;
mod chain;
mod chatprovider;
mod check;
mod cicheck;
mod cli_deps;
mod cloudcheck;
mod cloudsession;
mod cloudstart;
mod cmds;
mod commit_msg_hook;
mod control;
mod dayfixture;
mod decisionlist;
mod decisions_writing_hook;
mod devchat;
mod devedition;
mod devhealth;
mod devhome;
mod devsetup;
mod devwindow;
mod digs;
mod digwait;
mod dockpath;
mod docsweep;
mod errors;
mod errorsloop;
mod errorwatch;
mod flightcmd;
mod flightfiles;
mod flowlook;
mod fmtcheck;
mod gateask;
mod gcp;
mod gcp_checks;
mod githooks;
mod githooks_install;
mod github_alerts;
mod githubrelease;
mod githubrun;
mod groom;
mod groomcheck;
mod groomrun;
mod guard;
mod hailmary;
mod handship;
mod healthcheck;
mod healthlook;
mod held;
mod help;
mod holds;
mod hookrule;
mod hostmissing;
mod indexcheck;
mod lints;
mod listing;
mod liveclone;
mod livestate;
mod livestream;
mod lockorigin;
mod logsday;
mod measure;
mod mergedrivers;
mod mode;
mod no_gh;
mod node;
mod nonode;
mod noslices;
mod notetime;
mod optimizer;
mod outside;
mod packages;
mod park;
mod partbuilt;
mod post_merge_hook;
mod pre_commit_hook;
mod pre_push_hook;
mod priority;
mod progress;
mod prwpath;
mod push;
mod queue;
mod queueadd;
mod queuedir;
mod quota;
mod quotes;
mod reader_deps;
mod rebase;
mod refactorfind;
mod release;
mod releasebuild;
mod releasecut;
mod releasecut_parity;
mod replycheck;
mod reviewstep;
mod room;
mod runnererrors;
mod runnerstate;
mod screenguard;
mod securityscan;
mod selfwatch;
mod session;
mod sessionreal;
mod sessionwaits;
mod settings;
mod settingsline;
mod settle;
mod shares;
mod ship;
mod shipdocs;
mod shiphandoff;
mod shiplock;
mod shipmark;
mod sidebyside;
mod sizereminder;
mod sonarlook;
mod sourcepick;
mod sources;
mod stagedrust;
mod standing;
mod string_errors;
mod strings;
mod stuckrows;
mod systems;
mod systemtest;
mod targetsweep;
mod testsjob;
mod testsjobreal;
mod testsloop;
mod testsweep;
mod toolsloop;
mod toolsloopreal;
mod toolsmark;
mod topics;
mod trace;
mod train;
mod tray;
mod trylock;
mod twinfolders;
mod undoes;
mod usagechatroom;
mod usagefigures;
mod usagefiles;
mod usagegate;
mod usagereport;
mod usageseries;
mod uxaudit;
mod watchdaily;
mod watchdog;
mod watchlook;
mod watchreal;
mod watchstuck;
mod workertab;
mod world_roles;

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
