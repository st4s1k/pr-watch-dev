use crate::cmds::devhome::DevHome;
use crate::topics::{self, state_word};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const DIG: &str = "pr-watch-dig";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dig {
    pub topic: String,
    pub brief: String,
    pub queued: String,
    pub tries: u32,
    pub state: String,
}

impl Dig {
    pub const QUEUED: &str = "queued";
    pub const RUNNING: &str = "running";
    pub const PARKED: &str = "parked";

    pub fn file(queue: &Path, topic: &str) -> PathBuf {
        queue.join(format!("digs/{topic}.json"))
    }

    pub fn write(&self, queue: &Path) -> io::Result<()> {
        if !topics::valid_slug(&self.topic) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid topic slug: {}", self.topic),
            ));
        }
        let file = Self::file(queue, &self.topic);
        fs::create_dir_all(queue.join("digs"))?;
        let text = serde_json::to_string_pretty(self)?;
        fs::write(file, text + "\n")
    }
}

pub fn rank(d: &Dig, open: bool) -> (bool, String, String) {
    (!open, d.queued.clone(), d.topic.clone())
}

pub fn in_order(digs: &[Dig], states: &dyn Fn(&str) -> String) -> Vec<Dig> {
    let mut all = digs.to_vec();
    all.sort_by_key(|d| {
        let open = state_word(&states(&d.topic)) == "open";
        (d.state == Dig::PARKED, rank(d, open))
    });
    all
}

pub fn read_in_order(tools: &Path) -> Vec<Dig> {
    let home = DevHome::of(tools);
    let queue = home.join(crate::queue::BRANCH);
    let mut files: Vec<PathBuf> = fs::read_dir(queue.join("digs"))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| p.extension().is_some_and(|e| e == "json"));
    files.sort();
    let digs: Vec<Dig> = files
        .iter()
        .filter_map(|p| serde_json::from_str(&fs::read_to_string(p).ok()?).ok())
        .collect();
    let states: Vec<(String, String)> = digs
        .iter()
        .map(|d| {
            let file = home.join(format!("topics/{}.md", d.topic));
            let state = file
                .is_file()
                .then(|| topics::read(tools, &d.topic).map(|t| t.state))
                .flatten()
                .unwrap_or_default();
            (d.topic.clone(), state)
        })
        .collect();
    let state_of = |topic: &str| {
        states
            .iter()
            .find(|(t, _)| t == topic)
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    };
    in_order(&digs, &state_of)
}
