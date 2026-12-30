use super::lines::Line;
use super::logs::Logs;
use super::week::Reading;
use super::{World, DAY, WEEK};
use crate::cmds::devhome::DevHome;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use serde_json::Value;
use std::io::Read;
use std::path::Path;

pub struct ChatRoom;

impl ChatRoom {
    pub fn room(used: f64, now: i64, reset: i64, tz: &TimeZone) -> (Line, i64, f64) {
        prw_dev_reader::cmds::usage::chatroom::ChatRoom::room(used, now, reset, tz)
    }

    pub fn until_words(w: &World, until: i64, now: i64) -> String {
        let date = |at: i64| w.said(at, "%Y-%m-%d");
        if date(until) == date(now) {
            w.said(until, "today %H:%M")
        } else if date(until) == date(now + DAY) {
            w.said(until, "tomorrow %H:%M")
        } else {
            w.said(until, "%A %H:%M")
        }
    }

    pub fn words(w: &World, now: i64) -> Option<String> {
        let rows = Logs::new(w).since(now - WEEK);
        let (used, reset) = Reading::week_now(w, now, &rows)?;
        let (l, until, room) = Self::room(used, now, reset, &w.tz);
        let when = Self::until_words(w, until, now);
        let cal = w.json(&w.usage("usage-calibration.json"));
        Some(Self::room_words(
            &w.said(now, "%H:%M"),
            used,
            &l,
            room,
            &when,
            &w.said(reset, "%A %H:%M"),
            cal.as_ref().and_then(Self::price),
        ))
    }

    pub fn price(cal: &Value) -> Option<f64> {
        prw_dev_reader::cmds::usage::chatroom::ChatRoom::price(cal)
    }

    pub fn room_words(
        time: &str,
        used: f64,
        line: &Line,
        room: f64,
        when: &str,
        reset: &str,
        price: Option<f64>,
    ) -> String {
        prw_dev_reader::cmds::usage::chatroom::ChatRoom::room_words(
            time, used, line, room, when, reset, price,
        )
    }

    fn output(note: &str, agy: bool) -> String {
        crate::devchat::DevChat::context_output(agy, "UserPromptSubmit", note).to_string()
    }

    fn said(tools: &Path) -> Option<String> {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).ok()?;
        let hook: Value = serde_json::from_str(&text).ok()?;
        if !crate::devchat::DevChat::is(&hook) {
            return None;
        }
        let usage = Self::words(&World::real(tools), Timestamp::now().as_millisecond());
        let mode = Self::mode(tools);
        let notes: Vec<String> = [mode, usage].into_iter().flatten().collect();
        (!notes.is_empty())
            .then(|| Self::output(&notes.join("\n\n"), crate::devchat::DevChat::is_agy(&hook)))
    }

    fn mode(tools: &Path) -> Option<String> {
        let home = DevHome::of(tools);
        let told_file = home.join("state/chat-mode-told");
        let told = std::fs::read_to_string(&told_file).ok();
        let away = crate::away::Away::here();
        let now = away.mode();
        let note = crate::topics::mode_note(
            now.as_deref(),
            told.as_deref().map(str::trim).filter(|t| !t.is_empty()),
            &home.join("topics"),
        );
        match away.dev_mode() {
            crate::away::DevMode::Away => {
                if let Err(err) = std::fs::write(&told_file, "away") {
                    eprintln!("chatroom: could not write {}: {err}", told_file.display());
                }
            }
            crate::away::DevMode::Auto | crate::away::DevMode::Normal => {
                if let Err(err) = std::fs::remove_file(&told_file) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("chatroom: could not remove {}: {err}", told_file.display());
                    }
                }
            }
        }
        note
    }

    pub fn main(tools: &Path) -> i32 {
        if let Some(said) = Self::said(tools) {
            println!("{said}");
        }
        0
    }
}
