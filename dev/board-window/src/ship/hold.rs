use super::lane::Lane;
use crate::control::stop::StopAll;
use crate::progress::lines::Lines;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LOOK: u64 = 5;
pub const TURN: &str = "waited its turn and now ";

pub struct Step<'a> {
    pub who: &'a str,
    pub what: &'a str,
    pub next: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OnStop {
    EndWait,
    KeepWaiting,
}

pub fn line_of(first: &Path) -> PathBuf {
    PathBuf::from(format!("{}.line", first.display()))
}

pub fn ticket(rank: u8, nanos: u128, pid: &str) -> String {
    format!("{rank}-{nanos:020}-{pid}")
}

struct Line {
    dir: PathBuf,
    mine: PathBuf,
}

impl Line {
    fn join(first: &Path, pid: &str, ahead: bool) -> Line {
        let dir = line_of(first);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let mine = dir.join(ticket(u8::from(!ahead), nanos, pid));
        let line = Line { dir, mine };
        line.write();
        line
    }

    fn write(&self) {
        if let Err(err) = fs::create_dir_all(&self.dir) {
            eprintln!("hold: could not create {}: {err}", self.dir.display());
        }
        if let Err(err) = fs::write(&self.mine, "") {
            eprintln!("hold: could not write {}: {err}", self.mine.display());
        }
    }

    fn my_turn(&self, alive: &dyn Fn(&str) -> bool) -> bool {
        if !self.mine.exists() {
            self.write();
        }
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return true;
        };
        let mut places: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        places.sort();
        for place in places {
            let name = place.to_string_lossy();
            let gone = name.rsplit_once('-').is_some_and(|(_, pid)| !alive(pid));
            if place == self.mine || !gone {
                return place == self.mine;
            }
            if let Err(err) = fs::remove_file(&place) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("hold: could not remove {}: {err}", place.display());
                }
            }
        }
        true
    }

    fn leave(&self) {
        if let Err(err) = fs::remove_file(&self.mine) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("hold: could not remove {}: {err}", self.mine.display());
            }
        }
    }
}

pub struct LockWorld<'a> {
    pub stopped: &'a dyn Fn() -> String,
    pub alive: &'a dyn Fn(&str) -> bool,
    pub sleep: &'a dyn Fn(u64),
    pub say: &'a dyn Fn(&str),
    pub ahead: bool,
}

impl LockWorld<'_> {
    pub fn note_of(who: &str, what: &str) -> String {
        format!("{who}: {what}")
    }

    fn theirs(note: &str, pid: &str) -> String {
        match note.split_once(": ") {
            Some((who, what)) if !who.is_empty() => format!("{who}'s {what}"),
            _ => format!("the lock's holder (pid {pid})"),
        }
    }

    fn waiter(who: &str) -> String {
        if Lane::is_runner(who) {
            String::new()
        } else {
            format!("{who} ")
        }
    }

    fn put(lock: &Path, name: &str, text: &str) {
        if let Err(err) = fs::write(lock.join(name), format!("{text}\n")) {
            eprintln!("hold: could not write {name}: {err}");
        }
    }

    fn read(lock: &Path, name: &str) -> String {
        fs::read_to_string(lock.join(name))
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn since(lock: &Path) -> String {
        let at = fs::metadata(lock)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| jiff::Timestamp::try_from(t).ok());
        at.map(Lines::hm).unwrap_or_default()
    }

    fn reclaim_dead(&self, locks: &[PathBuf]) -> bool {
        let gone: Vec<&PathBuf> = locks
            .iter()
            .filter(|lock| {
                let holder = Self::read(lock, "pid");
                !holder.is_empty() && !(self.alive)(&holder)
            })
            .collect();
        for lock in &gone {
            if let Err(err) = fs::remove_dir_all(lock) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("hold: could not remove {}: {err}", lock.display());
                }
            }
        }
        !gone.is_empty()
    }

    fn has_live_waiter(&self, first: &Path) -> bool {
        let Ok(entries) = fs::read_dir(line_of(first)) else {
            return false;
        };
        for place in entries.flatten().map(|entry| entry.path()) {
            let name = place.to_string_lossy();
            let gone = name
                .rsplit_once('-')
                .is_some_and(|(_, pid)| !(self.alive)(pid));
            if gone {
                if let Err(err) = fs::remove_file(&place) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("hold: could not remove {}: {err}", place.display());
                    }
                }
            } else {
                return true;
            }
        }
        false
    }

    pub fn try_hold_any(&self, locks: &[PathBuf], pid: &str, step: &Step) -> Option<PathBuf> {
        let first = locks.first()?;
        if StopAll::stops_now(&(self.stopped)()) {
            return None;
        }
        self.reclaim_dead(locks);
        if self.has_live_waiter(first) || locks.iter().any(|lock| lock.exists()) {
            return None;
        }
        if fs::create_dir(first).is_err() {
            return None;
        }
        Self::put(first, "for", &Self::note_of(step.who, step.what));
        Self::put(first, "pid", pid);
        if StopAll::stops_now(&(self.stopped)())
            || locks[1..].iter().any(|lock| lock.exists())
            || self.has_live_waiter(first)
        {
            if let Err(err) = fs::remove_dir_all(first) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("hold: could not remove {}: {err}", first.display());
                }
            }
            return None;
        }
        Some(first.clone())
    }

    pub fn hold(&self, lock: &Path, pid: &str, step: &Step) {
        self.hold_any(&[lock.to_path_buf()], pid, step);
    }

    pub fn hold_any(&self, locks: &[PathBuf], pid: &str, step: &Step) -> PathBuf {
        self.hold_any_until(locks, pid, step, &|| false)
            .unwrap_or_else(|| locks[0].clone())
    }

    pub fn hold_any_until(
        &self,
        locks: &[PathBuf],
        pid: &str,
        step: &Step,
        cancel: &dyn Fn() -> bool,
    ) -> Option<PathBuf> {
        let mut told = String::new();
        let line = Line::join(&locks[0], pid, self.ahead);
        loop {
            if cancel() {
                line.leave();
                if !told.is_empty() {
                    crate::standing::update_current(crate::standing::Standing::clear_wait);
                }
                return None;
            }
            if StopAll::stops_now(&(self.stopped)()) {
                line.leave();
            } else if line.my_turn(self.alive) {
                for lock in locks {
                    if fs::create_dir(lock).is_ok() {
                        Self::put(lock, "for", &Self::note_of(step.who, step.what));
                        Self::put(lock, "pid", pid);
                        if !StopAll::stops_now(&(self.stopped)()) && !cancel() {
                            if !told.is_empty() {
                                crate::standing::update_current(
                                    crate::standing::Standing::clear_wait,
                                );
                                (self.say)(&format!(
                                    "  {}{TURN}{}",
                                    Self::waiter(step.who),
                                    step.next
                                ));
                            }
                            line.leave();
                            return Some(lock.clone());
                        }
                        if let Err(err) = fs::remove_dir_all(lock) {
                            if err.kind() != std::io::ErrorKind::NotFound {
                                eprintln!("hold: could not remove {}: {err}", lock.display());
                            }
                        }
                        if cancel() {
                            line.leave();
                            if !told.is_empty() {
                                crate::standing::update_current(
                                    crate::standing::Standing::clear_wait,
                                );
                            }
                            return None;
                        }
                    }
                }
            }
            if self.reclaim_dead(locks) {
                continue;
            }
            let holder = Self::read(&locks[0], "pid");
            if !holder.is_empty() && holder != told {
                let at = Self::since(&locks[0]);
                let at = if at.is_empty() {
                    String::new()
                } else {
                    format!(" (since {at})")
                };
                (self.say)(&format!(
                    "  {}waits for {}{at}, then {}",
                    Self::waiter(step.who),
                    Self::theirs(&Self::read(&locks[0], "for"), &holder),
                    step.next
                ));
                let why = if locks[0].to_string_lossy().contains("prw-test") {
                    crate::standing::WaitWhy::CargoSlot
                } else {
                    crate::standing::WaitWhy::Lock
                };
                crate::standing::update_current(|s, now| s.set_wait(why, None, now));
                told = holder;
            }
            (self.sleep)(LOOK);
        }
    }
}

pub struct Slot(pub(crate) PathBuf);

impl Slot {
    pub fn here(first: &Path, step: &Step) -> Slot {
        if let Some(parent) = first.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("hold: could not create {}: {err}", parent.display());
            }
        }
        let w = LockWorld {
            stopped: &String::new,
            alive: &|pid| {
                pid.parse::<i32>()
                    .is_ok_and(|p| p > 0 && crate::cmds::files::alive(p))
            },
            sleep: &|seconds| std::thread::sleep(std::time::Duration::from_secs(seconds)),
            say: &|line| println!("{line}"),
            ahead: true,
        };
        Slot(w.hold_any(
            &crate::ship::cargo::Cargo::slots_beside(first),
            &std::process::id().to_string(),
            step,
        ))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("hold: could not remove {}: {err}", self.0.display());
            }
        }
    }
}
