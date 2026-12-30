use prw_dev::cmds::uxaudit::engine::{
    UxAuditState, UxEngine, UxWorld, MAX_ITEMS_PER_RUN, SCREEN_GROUPS, UX_AUDIT_FILE,
};
use prw_dev::cmds::uxaudit::scan::{scan_file, DriftHit, DriftKind};

struct FakeUxWorld {
    now: i64,
    paused: bool,
    state: UxAuditState,
    saved: Option<UxAuditState>,
    drift: Vec<DriftHit>,
    existing: Vec<String>,
    open_topics: Vec<String>,
    ai_reply: Option<String>,
    prompts: Vec<String>,
    queued: Vec<(String, String)>,
    opened_topics: Vec<(String, String)>,
    said: Vec<String>,
}

impl FakeUxWorld {
    fn new() -> Self {
        Self {
            now: 2_500_000,
            paused: false,
            state: UxAuditState::default(),
            saved: None,
            drift: vec![],
            existing: vec![],
            open_topics: vec![],
            ai_reply: None,
            prompts: vec![],
            queued: vec![],
            opened_topics: vec![],
            said: vec![],
        }
    }
}

impl UxWorld for FakeUxWorld {
    fn now_seconds(&mut self) -> i64 {
        self.now
    }
    fn today(&mut self) -> String {
        "2026-12-30".into()
    }
    fn paused(&mut self) -> bool {
        self.paused
    }
    fn read_state(&mut self) -> UxAuditState {
        self.state.clone()
    }
    fn save_state(&mut self, state: &UxAuditState) {
        self.saved = Some(state.clone());
        self.state = state.clone();
    }
    fn scan_drift(&mut self) -> Vec<DriftHit> {
        self.drift.clone()
    }
    fn existing_ids(&mut self) -> Vec<String> {
        self.existing.clone()
    }
    fn open_topics(&mut self) -> Vec<String> {
        self.open_topics.clone()
    }
    fn run_audit(&mut self, prompt: &str) -> Option<String> {
        self.prompts.push(prompt.to_string());
        self.ai_reply.clone()
    }
    fn queue_item(&mut self, lane: &str, text: &str) -> (bool, String, String) {
        self.queued.push((lane.to_string(), text.to_string()));
        (true, format!("ux-{}", self.queued.len()), "queued".into())
    }
    fn open_asking_topic(&mut self, slug: &str, text: &str) -> bool {
        self.opened_topics
            .push((slug.to_string(), text.to_string()));
        true
    }
    fn places(&mut self) -> (String, String) {
        ("/tools".into(), "/repo".into())
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
}

#[test]
fn mechanical_drift_scanner_flags_raw_literals_and_ignores_theme_tokens() {
    let dirty = "\
fn draw(ui: &mut Ui) {
    ui.add_space(12.0);
    let c = Color32::from_rgb(20, 30, 40);
    ui.painter().rect_filled(rect, 3.0, c);
}
";
    let hits = scan_file("crates/window/src/prcard.rs", dirty);
    let kinds: Vec<DriftKind> = hits.iter().map(|h| h.kind).collect();
    assert_eq!(
        kinds,
        vec![
            DriftKind::RawSpacing,
            DriftKind::RawColor,
            DriftKind::DuplicatedWidget
        ]
    );
    assert_eq!(hits[0].lane, "app");

    let dev_hits = scan_file("dev/board-window/crates/ui/src/custom.rs", dirty);
    assert_eq!(dev_hits.len(), 3);
    assert_eq!(dev_hits[0].lane, "tools");

    assert_eq!(scan_file("crates/ui/src/card.rs", dirty), []);
    assert_eq!(scan_file("crates/window/src/theme.rs", dirty), []);

    let clean = "\
fn draw(ui: &mut Ui) {
    let t = theme::tokens(ui.ctx());
    ui.add_space(theme::ROW_GAP);
    ui.label(RichText::new(\"ok\").color(t.muted));
}
";
    assert_eq!(scan_file("crates/window/src/clean.rs", clean), []);
}

#[test]
fn rotation_cursor_advances_wraps_and_persists_state() {
    let mut w = FakeUxWorld::new();
    let mut seen_groups = Vec::new();
    for _ in 0..=SCREEN_GROUPS.len() {
        let pass = UxEngine::pass(&mut w);
        seen_groups.push(pass.group);
    }
    assert_eq!(seen_groups.first(), seen_groups.last());
    assert_eq!(w.state.cursor, 1);

    let dir = std::env::temp_dir().join(format!("ux-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(UX_AUDIT_FILE);
    std::fs::write(&path, w.state.to_json()).unwrap();
    let loaded = UxAuditState::read(&path).unwrap();
    assert_eq!(loaded, w.state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dedupe_cap_and_routing_separate_objective_items_and_asking_topics() {
    let mut w = FakeUxWorld::new();
    w.existing = vec!["dup-item".into()];
    w.open_topics = vec!["dup-topic".into()];
    w.ai_reply = Some(
        "\
ITEM app dup-item
**Dup item** *(S · polish)* At crates/window/src/a.rs:10.
END ITEM
ITEM app unify-badge
**Unify badge padding in shared ui component** *(S · polish)* At crates/window/src/a.rs:20 fix in crates/ui/.
END ITEM
ITEM tools devboard-clip
**Stop clipping row label in devboard** *(S · bug)* At dev/board-window/crates/ui/src/jobs.rs:88.
END ITEM
ITEM app light-contrast
**Raise light theme dot contrast in shared chart** *(S · polish)* At crates/window/src/chart.rs:45.
END ITEM
ITEM app fourth-over-cap
**Over cap fourth item** *(S · polish)* At crates/window/src/other.rs:12.
END ITEM
TOPIC dup-topic
# Dup topic
END TOPIC
TOPIC sidebar-density
# Redesign sidebar rail density
Options: A compact icons, B labeled pills.
END TOPIC
READY ux
"
        .into(),
    );

    let pass = UxEngine::pass(&mut w);
    assert_eq!(pass.queued, MAX_ITEMS_PER_RUN);
    assert_eq!(pass.topics, 1);
    let lanes: Vec<&str> = w.queued.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(lanes, vec!["app", "tools", "app"]);
    assert_eq!(w.opened_topics.len(), 1);
    assert_eq!(w.opened_topics[0].0, "sidebar-density");
    assert!(w.opened_topics[0].1.contains("State: asking"));
    assert!(w.prompts[0].contains("dev/specs/design-system.md"));
    assert!(w.prompts[0].contains("dev/skills/ux-check/SKILL.md"));
}
