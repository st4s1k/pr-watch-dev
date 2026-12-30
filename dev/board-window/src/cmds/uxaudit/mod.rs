pub mod engine;
pub mod scan;

use super::files::put_unique;
use super::optimizer::{existing_ids_in, shipped_ids_in};
use super::queueadd;
use crate::cmds::devhome::DevHome;
use crate::control::holds::Holds;
use crate::control::SessionHost;
use crate::program::Program;
use crate::reader::holds::pause_id;
use crate::session::cmd::SessionCmd;
use crate::session::flags::Flags;
use crate::session::{End, Opts};
use crate::ship::release::ShipRelease as _;
use crate::ship::world::Real as Ship;
use crate::topics;
use crate::watchdog::daily::{UX_AUDIT, UX_AUDIT_TRIED};
use crate::Error;
use engine::{UxAuditState, UxEngine, UxWorld, UX_AUDIT_FILE};
use jiff::{Timestamp, Zoned};
use scan::DriftHit;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Real(Ship);

impl Real {
    pub fn at(tools: &Path) -> Real {
        Real(Ship::at(tools, ""))
    }

    fn state_path(&self) -> PathBuf {
        DevHome::of(&self.0.q.tools)
            .join("state")
            .join(UX_AUDIT_FILE)
    }

    fn dev_repo(&self) -> PathBuf {
        Program::dev_repo_of(&self.0.q.tools)
    }
}

fn read_ux_answer(end: &End) -> Option<String> {
    if end.cut_off() || end.stopped || end.answer.is_empty() || !end.result.starts_with("READY ux")
    {
        return None;
    }
    fs::read_to_string(&end.answer).ok()
}

impl UxWorld for Real {
    fn now_seconds(&mut self) -> i64 {
        Timestamp::now().as_second()
    }

    fn today(&mut self) -> String {
        Zoned::now().strftime("%Y-%m-%d").to_string()
    }

    fn paused(&mut self) -> bool {
        Holds::bars(&DevHome::of(&self.0.q.tools).join("state"), pause_id("ux")).is_some()
    }

    fn read_state(&mut self) -> UxAuditState {
        UxAuditState::read(&self.state_path()).unwrap_or_default()
    }

    fn save_state(&mut self, state: &UxAuditState) {
        if let Err(err) = put_unique(&self.state_path(), &state.to_json()) {
            self.say(&format!("ux: could not save state: {err}"));
        }
    }

    fn scan_drift(&mut self) -> Vec<DriftHit> {
        scan::scan_roots(&self.0.q.branch.repo, &self.dev_repo())
    }

    fn existing_ids(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        for lane in ["app", "tools", "bugs"] {
            all.extend(existing_ids_in(&self.0.q.pairs, lane));
            all.extend(shipped_ids_in(&self.0.q, lane).into_keys());
        }
        all
    }

    fn open_topics(&mut self) -> Vec<String> {
        topics::open(&self.0.q.tools)
            .into_iter()
            .map(|t| t.stem)
            .collect()
    }

    fn run_audit(&mut self, prompt: &str) -> Option<String> {
        let flags = Flags {
            pauses: Some(String::new()),
            ..Flags::default()
        };
        read_ux_answer(&SessionCmd::start_as(
            &self.0.q.tools,
            &self.0.q.branch.repo,
            prompt,
            "ux",
            Opts::default(),
            flags,
        ))
    }

    fn queue_item(&mut self, lane: &str, text: &str) -> (bool, String, String) {
        let added = queueadd::add_job_with_id(&self.0.q, text, lane, false);
        (added.ok, added.id, added.said)
    }

    fn open_asking_topic(&mut self, slug: &str, text: &str) -> bool {
        let dir = DevHome::of(&self.0.q.tools).join("topics");
        if fs::create_dir_all(&dir).is_err() {
            return false;
        }
        let file = dir.join(format!("{slug}.md"));
        if file.exists() {
            return false;
        }
        put_unique(&file, text).is_ok()
    }

    fn places(&mut self) -> (String, String) {
        (
            self.0.q.tools.display().to_string(),
            self.0.q.branch.repo.display().to_string(),
        )
    }

    fn say(&mut self, line: &str) {
        self.0.say(line);
    }
}

fn stamp_tried(tools: &Path) {
    let stamp = DevHome::of(tools).join("state").join(UX_AUDIT_TRIED);
    if let Err(err) = put_unique(&stamp, &format!("{}\n", Timestamp::now().as_second())) {
        eprintln!("uxaudit: could not write {}: {err}", stamp.display());
    }
}

pub fn start(tools: &Path, host: &dyn SessionHost) -> Result<String, Error> {
    if host.has(UX_AUDIT) {
        return Ok("a UX/UI audit pass already runs".into());
    }
    host.start(
        UX_AUDIT,
        &format!("LANE=tools {} ux-audit", Program::utility_line(tools)),
    );
    if !host.has(UX_AUDIT) {
        return Err(Error::Failed(
            "session host did not start the UX/UI audit".into(),
        ));
    }
    Ok(format!(
        "UX/UI audit started: {}",
        crate::control::attach_hint(UX_AUDIT)
    ))
}

pub fn main(tools: &Path, args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        [] => {
            UxEngine::pass(&mut Real::at(tools));
            stamp_tried(tools);
            0
        }
        ["start"] => match crate::control::mux(tools).and_then(|host| start(tools, &host)) {
            Ok(said) => {
                println!("{said}");
                0
            }
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        _ => {
            eprintln!("ux-audit: unknown arguments {}", words.join(" "));
            2
        }
    }
}
