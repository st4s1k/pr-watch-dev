use super::scan::DriftHit;
use crate::queue::checks::Checks;
use crate::queue::text::slug_of;
pub use prw_dev_reader::cmds::uxaudit::{UxAuditState, UX_AUDIT_FILE};
use std::collections::BTreeSet;
use std::fmt::Write as _;

pub const MAX_ITEMS_PER_RUN: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenGroup {
    pub name: &'static str,
    pub screens: &'static [&'static str],
    pub screenshots: &'static [&'static str],
}

pub const SCREEN_GROUPS: [ScreenGroup; 5] = [
    ScreenGroup {
        name: "PRs and My PRs",
        screens: &["All PRs", "My PRs", "Review queue"],
        screenshots: &["docs/using/pr-reviews/*.png", "docs/using/my-prs/*.png"],
    },
    ScreenGroup {
        name: "My tickets and Detail",
        screens: &["My tickets", "Ticket detail", "Stages"],
        screenshots: &["docs/using/my-tickets/*.png"],
    },
    ScreenGroup {
        name: "Chat, Logs, and Usage",
        screens: &["Chat pane", "Logs and Errors", "Usage pane"],
        screenshots: &["docs/using/chat/*.png", "docs/using/usage/*.png"],
    },
    ScreenGroup {
        name: "Settings and Menu bar",
        screens: &["Settings", "Menu bar panel", "Setup wizard"],
        screenshots: &["docs/configuration/*.png", "docs/using/menu-bar/*.png"],
    },
    ScreenGroup {
        name: "Devboard and UI kit",
        screens: &["Lanes", "Build activity", "Build settings", "UI kit"],
        screenshots: &["docs/development/devboard.png"],
    },
];

pub struct UxPass {
    pub group: String,
    pub mechanical_hits: usize,
    pub queued: usize,
    pub topics: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UxFinding {
    Item {
        lane: String,
        slug: String,
        text: String,
    },
    Topic {
        slug: String,
        text: String,
    },
}

pub trait UxWorld {
    fn now_seconds(&mut self) -> i64;
    fn today(&mut self) -> String;
    fn paused(&mut self) -> bool;
    fn read_state(&mut self) -> UxAuditState;
    fn save_state(&mut self, state: &UxAuditState);
    fn scan_drift(&mut self) -> Vec<DriftHit>;
    fn existing_ids(&mut self) -> Vec<String>;
    fn open_topics(&mut self) -> Vec<String>;
    fn run_audit(&mut self, prompt: &str) -> Option<String>;
    fn queue_item(&mut self, lane: &str, text: &str) -> (bool, String, String);
    fn open_asking_topic(&mut self, slug: &str, text: &str) -> bool;
    fn places(&mut self) -> (String, String);
    fn say(&mut self, line: &str);
}

const UX_OUTPUT_RULES: &str = "\
Output rules (cap 2-3 high-impact items per run):\n\
- Objective defect or component unification (contrast, spacing drift, clipping, alignment, deduplicating widgets into shared `crates/ui/`): emit ITEM for `app` (PR Watch screens/components) or `tools` (devboard). Tag *(S|M · polish)* or *(S|M · bug)*. Every item MUST specify exact `file:line` and require a root fix in shared `crates/ui/` components rather than per-pane patches.\n\
- Subjective layout or redesign proposal: emit TOPIC (`State: asking`) with concrete options, pros/cons, and a recommended pick.\n\
Format:\n\
ITEM <app|tools> <kebab-slug>\n\
**<title>** *(S|M · polish|bug)* Exact file:line, what is wrong, and root fix in shared crates/ui/ component.\n\
Follows: DECISIONS \"Panes, cards, and prose use one four-role spacing grammar and calm inline text (2026-12-24).\" (include for polish items; omit for bug items)\n\
END ITEM\n\
TOPIC <kebab-slug>\n\
# <title>\n\
State: asking\n\
<options, pros/cons, and recommended pick>\n\
END TOPIC\n\
Never edit code, commit, or push. End with READY ux, or FAILED ux · <why>.";

pub struct UxEngine;

impl UxEngine {
    pub fn group_at(cursor: usize) -> &'static ScreenGroup {
        &SCREEN_GROUPS[cursor % SCREEN_GROUPS.len()]
    }

    pub fn next_cursor(cursor: usize) -> usize {
        (cursor + 1) % SCREEN_GROUPS.len()
    }

    pub fn prompt(tools: &str, repo: &str, group: &ScreenGroup, drift: &[DriftHit]) -> String {
        let mut mech = String::new();
        let _ = writeln!(mech, "Mechanical drift hits: {}", drift.len());
        for hit in drift.iter().take(25) {
            let _ = writeln!(
                mech,
                "- [{}] {}:{} ({}): {}",
                hit.kind.word(),
                hit.file,
                hit.line,
                hit.lane,
                hit.detail
            );
        }
        format!(
            "You are the UX/UI audit job (read-only) in {repo} (tools: {tools}).\n\
             Screen group for this rotation: {} (screens: {}; screenshots: {}).\n\
             Read these references first:\n\
             - `dev/specs/design-system.md`\n\
             - `dev/skills/ux-check/SKILL.md`\n\
             - `decisions/panes-cards-and-prose-use-one-four-role-spacing.md`\n\
             - `decisions/light-themes-use-mark-colours-and-soft-edges.md`\n\
             - Shared `crates/ui/` components and rendered screenshots in Dark and Light themes.\n\
             Check:\n\
             1. Visual hierarchy & breathing room (four-role spacing grammar).\n\
             2. Dark and Light theme contrast & soft edges.\n\
             3. Clipped or overflowing labels and inconsistent control styles across panes.\n\
             4. Discoverability and usability friction (Jakob's Law, Fitts's Law, Nielsen heuristics).\n\
             5. Duplicated pane widgets that must unify into shared `crates/ui/` components (root fixes, never per-pane crutches).\n\
             {mech}\n\
             {UX_OUTPUT_RULES}",
            group.name,
            group.screens.join(", "),
            group.screenshots.join(", ")
        )
    }

    pub fn parse_findings(answer: &str) -> Vec<UxFinding> {
        enum Open {
            Item(String, String, String),
            Topic(String, String),
        }
        let mut out = Vec::new();
        let mut open: Option<Open> = None;
        for line in answer.lines() {
            let trimmed = line.trim();
            if let Some(head) = trimmed.strip_prefix("ITEM ") {
                let mut words = head.split_whitespace();
                let lane = words.next().unwrap_or_default().to_string();
                let slug = words.next().unwrap_or_default().to_string();
                open = Some(Open::Item(lane, slug, String::new()));
            } else if trimmed == "END ITEM" {
                if let Some(Open::Item(lane, slug, text)) = open.take() {
                    out.push(UxFinding::Item { lane, slug, text });
                }
            } else if let Some(head) = trimmed.strip_prefix("TOPIC ") {
                let slug = head
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                open = Some(Open::Topic(slug, String::new()));
            } else if trimmed == "END TOPIC" {
                if let Some(Open::Topic(slug, text)) = open.take() {
                    out.push(UxFinding::Topic { slug, text });
                }
            } else if let Some(cur) = open.as_mut() {
                match cur {
                    Open::Item(_, _, text) | Open::Topic(_, text) => {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
        }
        out
    }

    fn item_refusal(lane: &str, text: &str) -> Option<String> {
        if !matches!(lane, "app" | "tools") {
            return Some(format!("lane {lane}"));
        }
        let Some((_, kind)) = Checks::tag_of(text) else {
            return Some("no size/kind tag".to_string());
        };
        if !matches!(kind.as_str(), "polish" | "bug") {
            return Some(format!("kind {kind} in UX item"));
        }
        if !Checks::has_file_line(text) {
            return Some("no file:line location".to_string());
        }
        if kind == "bug" && Checks::follows_of(text).is_some() {
            return Some("bug item takes no DECISIONS line".to_string());
        }
        None
    }

    pub fn pass(w: &mut dyn UxWorld) -> UxPass {
        if w.paused() {
            w.say("ux: paused, skipping pass");
            return UxPass {
                group: String::new(),
                mechanical_hits: 0,
                queued: 0,
                topics: 0,
            };
        }
        let now = w.now_seconds();
        let today = w.today();
        let mut state = w.read_state();
        let group = Self::group_at(state.cursor);
        let drift = w.scan_drift();
        let (tools, repo) = w.places();
        let prompt = Self::prompt(&tools, &repo, group, &drift);

        let mut seen_ids: BTreeSet<String> = w.existing_ids().into_iter().collect();
        let mut seen_topics: BTreeSet<String> = w.open_topics().into_iter().collect();
        let mut queued = 0usize;
        let mut topics = 0usize;

        if let Some(answer) = w.run_audit(&prompt) {
            for finding in Self::parse_findings(&answer) {
                match finding {
                    UxFinding::Item { lane, slug, text } => {
                        if queued >= MAX_ITEMS_PER_RUN {
                            continue;
                        }
                        let norm = slug_of(&slug);
                        if seen_ids.contains(&slug) || seen_ids.contains(&norm) {
                            w.say(&format!("ux: {slug} skipped (already tracked)"));
                            continue;
                        }
                        if let Some(why) = Self::item_refusal(&lane, &text) {
                            w.say(&format!("ux: {slug} not queued: {why}"));
                            continue;
                        }
                        let (ok, id, said) = w.queue_item(&lane, &text);
                        w.say(&format!("ux: {slug} {said}"));
                        if ok {
                            seen_ids.insert(slug);
                            seen_ids.insert(norm);
                            if !id.is_empty() {
                                seen_ids.insert(id);
                            }
                            queued += 1;
                        }
                    }
                    UxFinding::Topic { slug, text } => {
                        let norm = slug_of(&slug);
                        if norm.is_empty() || seen_topics.contains(&norm) {
                            w.say(&format!("ux: topic {slug} skipped (already open)"));
                            continue;
                        }
                        let body = normalize_asking_topic(&text, &today);
                        if w.open_asking_topic(&norm, &body) {
                            seen_topics.insert(norm);
                            topics += 1;
                            w.say(&format!("ux: opened asking topic {slug}"));
                        }
                    }
                }
            }
        } else {
            w.say("ux: AI audit session skipped or cut off; mechanical scan recorded");
        }

        state.cursor = Self::next_cursor(state.cursor);
        state.last_run_at = now;
        state.last_group = group.name.to_string();
        state.audited_screens = group.screens.iter().map(|s| (*s).to_string()).collect();
        state.mechanical_hits = drift.len();
        state.queued = queued;
        state.topics = topics;
        w.save_state(&state);

        UxPass {
            group: group.name.to_string(),
            mechanical_hits: drift.len(),
            queued,
            topics,
        }
    }
}

fn normalize_asking_topic(raw: &str, today: &str) -> String {
    let mut text = raw.trim().to_string();
    if !text.contains("State:") {
        let mut lines = text.lines();
        let head = lines.next().unwrap_or("# UX/UI proposal");
        let rest: String = lines.collect::<Vec<_>>().join("\n");
        text = format!("{head}\n\nState: asking. Opened: {today}.\n\n{rest}");
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}
