use crate::session::chain::Chain;
use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub const FILE: &str = "sources.json";
pub const SET_ORDER_USAGE: &str = "usage: set-order <plan|build> add <api|antigravity-claude-subscription|antigravity-gemini-subscription|subscription|antigravity-claude-api|antigravity-gemini-api> | <plan|build> remove|up|down <n> | build mirror on|off | gate-fallback on|off | pin <api|antigravity-claude-subscription|antigravity-gemini-subscription|subscription|antigravity-claude-api|antigravity-gemini-api|auto>";
pub const MIRROR_ON: &str = "set-order: Mirror Plan is on, so Build follows the Plan order; run set-order build mirror off first";
const ORDER_VERSION: u64 = 2;
pub const NEON: &str = "gemini-4-neon";
const DEFAULT_EQUAL: [(&str, &str, &str, &str); 10] = [
    ("sonnet", "low", NEON, "low"),
    ("sonnet", "medium", NEON, "low"),
    ("sonnet", "high", NEON, "low"),
    ("sonnet", "xhigh", NEON, "medium"),
    ("sonnet", "max", NEON, "medium"),
    ("opus", "medium", NEON, "medium"),
    ("opus", "high", NEON, "medium"),
    ("opus", "xhigh", NEON, "high"),
    ("opus", "max", NEON, "high"),
    ("fable", "high", NEON, "xhigh"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EqualPair {
    pub from_model: String,
    pub from_effort: String,
    pub to_model: String,
    pub to_effort: String,
}

pub fn default_equal() -> Vec<EqualPair> {
    DEFAULT_EQUAL
        .iter()
        .map(|(fm, fe, tm, te)| EqualPair {
            from_model: (*fm).to_string(),
            from_effort: (*fe).to_string(),
            to_model: (*tm).to_string(),
            to_effort: (*te).to_string(),
        })
        .collect()
}

pub fn through_equal(rows: &[EqualPair], model: &str, effort: &str) -> (String, String) {
    let alias = |m: &str| Chain::claude_alias(m).unwrap_or(m).to_string();
    let want = alias(model);
    rows.iter()
        .find(|row| alias(&row.from_model) == want && row.from_effort == effort)
        .map_or_else(
            || (NEON.to_string(), effort.to_string()),
            |row| (row.to_model.clone(), row.to_effort.clone()),
        )
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Pool {
    Claude,
    Gemini,
}

impl Pool {
    pub fn prefix(self) -> &'static str {
        match self {
            Pool::Claude => "claude-",
            Pool::Gemini => "gemini-",
        }
    }

    pub fn of_model(model: &str) -> Option<Pool> {
        [Pool::Claude, Pool::Gemini]
            .into_iter()
            .find(|pool| model.starts_with(pool.prefix()))
    }

    pub fn of_reply_model(model: &str) -> Option<Pool> {
        if let Some(pool) = Self::of_model(model) {
            return Some(pool);
        }
        let lower = model.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        if lower.contains("claude")
            || lower.contains("gpt")
            || lower.contains("opus")
            || lower.contains("sonnet")
            || lower.contains("haiku")
            || lower.contains("fable")
        {
            Some(Pool::Claude)
        } else if lower.contains("gemini") || lower.contains("orchestrator") {
            Some(Pool::Gemini)
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Way {
    Subscription,
    Api,
}

#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default,
)]
pub enum Step {
    Api,
    Agy(Pool, Way),
    #[default]
    Subscription,
}

impl Step {
    pub const ALL: [Step; 6] = [
        Step::Agy(Pool::Claude, Way::Subscription),
        Step::Agy(Pool::Gemini, Way::Subscription),
        Step::Subscription,
        Step::Api,
        Step::Agy(Pool::Claude, Way::Api),
        Step::Agy(Pool::Gemini, Way::Api),
    ];

    pub const AGY: [Step; 4] = [
        Step::Agy(Pool::Claude, Way::Subscription),
        Step::Agy(Pool::Gemini, Way::Subscription),
        Step::Agy(Pool::Claude, Way::Api),
        Step::Agy(Pool::Gemini, Way::Api),
    ];

    pub fn word(&self) -> &'static str {
        match self {
            Step::Agy(Pool::Claude, Way::Subscription) => "antigravity-claude-subscription",
            Step::Agy(Pool::Gemini, Way::Subscription) => "antigravity-gemini-subscription",
            Step::Subscription => "subscription",
            Step::Api => "api",
            Step::Agy(Pool::Claude, Way::Api) => "antigravity-claude-api",
            Step::Agy(Pool::Gemini, Way::Api) => "antigravity-gemini-api",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Step::Agy(Pool::Claude, Way::Subscription) => "Antigravity Claude subscription",
            Step::Agy(Pool::Gemini, Way::Subscription) => "Antigravity Gemini subscription",
            Step::Subscription => "Claude subscription",
            Step::Api => "Claude API credit",
            Step::Agy(Pool::Claude, Way::Api) => "Antigravity Claude API",
            Step::Agy(Pool::Gemini, Way::Api) => "Antigravity Gemini API",
        }
    }

    pub fn text(&self) -> String {
        self.word().into()
    }

    pub fn by_word(word: &str) -> Option<Step> {
        Self::ALL.into_iter().find(|step| step.word() == word)
    }

    pub fn parse(text: &str) -> Option<Step> {
        let text = text.trim();
        if let Some(step) = Self::ALL.into_iter().find(|step| step.word() == text) {
            return Some(step);
        }
        let model = text.strip_prefix("antigravity ")?.trim();
        (!model.is_empty()).then(|| {
            Step::Agy(
                Pool::of_model(model).unwrap_or(Pool::Gemini),
                Way::Subscription,
            )
        })
    }

    pub fn source(&self) -> &'static str {
        match self {
            Step::Api => "api",
            Step::Agy(..) => "antigravity",
            Step::Subscription => "subscription",
        }
    }

    pub fn cli(&self) -> prw_core::cli::Cli {
        match self {
            Step::Agy(..) => prw_core::cli::Cli::Agy,
            Step::Subscription | Step::Api => prw_core::cli::Cli::Claude,
        }
    }

    pub fn is_agy(&self) -> bool {
        matches!(self, Step::Agy(..))
    }

    pub fn is_agy_signin(&self) -> bool {
        matches!(self, Step::Agy(_, Way::Subscription))
    }

    pub fn paced(&self) -> bool {
        matches!(self, Step::Subscription | Step::Agy(_, Way::Subscription))
    }

    pub fn is_api(&self) -> bool {
        matches!(self, Step::Api | Step::Agy(_, Way::Api))
    }

    pub fn short_name(&self) -> &'static str {
        match self {
            Step::Subscription => "Claude subscription",
            Step::Api => "Claude API credit",
            Step::Agy(Pool::Claude, Way::Subscription) => "Antigravity Claude",
            Step::Agy(Pool::Gemini, Way::Subscription) => "Antigravity Gemini",
            Step::Agy(Pool::Claude, Way::Api) => "Antigravity Claude API",
            Step::Agy(Pool::Gemini, Way::Api) => "Antigravity Gemini API",
        }
    }

    pub fn from_short_name(name: &str) -> Option<Step> {
        Self::ALL.into_iter().find(|step| step.short_name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderStage {
    Plan,
    Build,
}

impl OrderStage {
    pub fn word(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Build => "build",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "plan" => Some(Self::Plan),
            "build" => Some(Self::Build),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderChange {
    Add { stage: OrderStage, step: Step },
    Remove { stage: OrderStage, index: usize },
    Up { stage: OrderStage, index: usize },
    Down { stage: OrderStage, index: usize },
    Mirror { on: bool },
    GateFallback { on: bool },
    Pin { step: Option<Step> },
}

impl OrderChange {
    fn parse_index(n: &str) -> Option<usize> {
        let Ok(n) = n.parse::<usize>() else {
            return None;
        };
        (n >= 1).then(|| n - 1)
    }

    fn parse_on_off(word: &str) -> Option<bool> {
        match word {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        }
    }

    pub fn parse(args: &[&str]) -> Result<Self, Error> {
        let usage = || Error::Usage(SET_ORDER_USAGE.into());
        match args {
            ["pin", "auto"] => Ok(Self::Pin { step: None }),
            ["pin", word] => Step::by_word(word)
                .map(|step| Self::Pin { step: Some(step) })
                .ok_or_else(usage),
            ["gate-fallback", way] => Self::parse_on_off(way)
                .map(|on| Self::GateFallback { on })
                .ok_or_else(usage),
            ["build", "mirror", way] => Self::parse_on_off(way)
                .map(|on| Self::Mirror { on })
                .ok_or_else(usage),
            [stage_word, "add", word] => {
                let stage = OrderStage::parse(stage_word).ok_or_else(usage)?;
                let step = Step::by_word(word).ok_or_else(usage)?;
                Ok(Self::Add { stage, step })
            }
            [stage_word, "remove", n] => {
                let stage = OrderStage::parse(stage_word).ok_or_else(usage)?;
                let index = Self::parse_index(n).ok_or_else(usage)?;
                Ok(Self::Remove { stage, index })
            }
            [stage_word, "up", n] => {
                let stage = OrderStage::parse(stage_word).ok_or_else(usage)?;
                let index = Self::parse_index(n).ok_or_else(usage)?;
                Ok(Self::Up { stage, index })
            }
            [stage_word, "down", n] => {
                let stage = OrderStage::parse(stage_word).ok_or_else(usage)?;
                let index = Self::parse_index(n).ok_or_else(usage)?;
                Ok(Self::Down { stage, index })
            }
            _ => Err(usage()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Orders {
    pub plan: Vec<Step>,
    pub build: Vec<Step>,
    #[serde(default = "yes")]
    pub mirror: bool,
    #[serde(default)]
    pub gate_fallback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Step>,
}

fn yes() -> bool {
    true
}

impl Orders {
    pub fn defaults() -> Orders {
        Orders {
            plan: Step::ALL.to_vec(),
            build: Step::ALL.to_vec(),
            mirror: true,
            gate_fallback: false,
            pinned: None,
        }
    }

    pub fn of(&self, stage: &str) -> &[Step] {
        if stage == "plan" || self.mirror {
            &self.plan
        } else {
            &self.build
        }
    }

    pub fn of_mut(&mut self, stage: &str) -> &mut Vec<Step> {
        if stage == "plan" {
            &mut self.plan
        } else {
            &mut self.build
        }
    }

    pub fn of_stage(&self, stage: OrderStage) -> &[Step] {
        match stage {
            OrderStage::Plan => &self.plan,
            OrderStage::Build => &self.build,
        }
    }

    pub fn of_stage_mut(&mut self, stage: OrderStage) -> &mut Vec<Step> {
        match stage {
            OrderStage::Plan => &mut self.plan,
            OrderStage::Build => &mut self.build,
        }
    }

    pub fn apply(&mut self, change: &OrderChange) -> Result<String, Error> {
        let usage = || Error::Usage(SET_ORDER_USAGE.into());
        match *change {
            OrderChange::Pin { step } => {
                self.pinned = step;
                let said = step.map_or("auto", |s| s.word());
                Ok(format!("pinned source: {said}"))
            }
            OrderChange::GateFallback { on } => {
                self.gate_fallback = on;
                let way = if on { "on" } else { "off" };
                Ok(format!("gate fallback: {way}"))
            }
            OrderChange::Mirror { on } => {
                self.mirror = on;
                let way = if on { "on" } else { "off" };
                Ok(format!("build order: mirror {way}"))
            }
            OrderChange::Add { stage, step } => {
                if stage == OrderStage::Build && self.mirror {
                    return Err(Error::Usage(MIRROR_ON.into()));
                }
                let steps = self.of_stage_mut(stage);
                if steps.contains(&step) {
                    return Err(Error::Usage(format!(
                        "set-order: the {} order already has {}",
                        stage.word(),
                        step.text()
                    )));
                }
                steps.push(step);
                Ok(format!("{} order: added {}", stage.word(), step.text()))
            }
            OrderChange::Remove { stage, index } => {
                if stage == OrderStage::Build && self.mirror {
                    return Err(Error::Usage(MIRROR_ON.into()));
                }
                let steps = self.of_stage_mut(stage);
                if index >= steps.len() {
                    return Err(usage());
                }
                let removed = steps.remove(index);
                Ok(format!(
                    "{} order: removed {}",
                    stage.word(),
                    removed.text()
                ))
            }
            OrderChange::Up { stage, index } => {
                if stage == OrderStage::Build && self.mirror {
                    return Err(Error::Usage(MIRROR_ON.into()));
                }
                let steps = self.of_stage_mut(stage);
                if index >= steps.len() {
                    return Err(usage());
                }
                if index == 0 {
                    return Err(Error::Usage(
                        "set-order: step 1 is already the first".into(),
                    ));
                }
                let to = index - 1;
                steps.swap(index, to);
                Ok(format!(
                    "{} order: moved {} up",
                    stage.word(),
                    steps[to].text()
                ))
            }
            OrderChange::Down { stage, index } => {
                if stage == OrderStage::Build && self.mirror {
                    return Err(Error::Usage(MIRROR_ON.into()));
                }
                let steps = self.of_stage_mut(stage);
                if index >= steps.len() {
                    return Err(usage());
                }
                if index + 1 == steps.len() {
                    return Err(Error::Usage(
                        "set-order: the step is already the last".into(),
                    ));
                }
                let to = index + 1;
                steps.swap(index, to);
                Ok(format!(
                    "{} order: moved {} down",
                    stage.word(),
                    steps[to].text()
                ))
            }
        }
    }

    fn json(&self) -> Value {
        let texts = |steps: &[Step]| steps.iter().map(Step::text).collect::<Vec<_>>();
        let mut out = json!({
            "order_version": ORDER_VERSION,
            "plan": texts(&self.plan),
            "build": texts(&self.build),
            "mirror": self.mirror,
            "gate_fallback": self.gate_fallback,
        });
        if let Some(step) = self.pinned {
            if let Some(map) = out.as_object_mut() {
                map.insert("pinned".into(), Value::String(step.text()));
            }
        }
        out
    }

    pub fn of_text(text: Option<&str>) -> (Orders, Option<String>) {
        let Some(text) = text else {
            return (Self::defaults(), None);
        };
        let bad = |why: String| (Self::defaults(), Some(format!("state/{FILE}: {why}")));
        let all: Value = match serde_json::from_str(text) {
            Ok(all) => all,
            Err(e) => return bad(format!("does not parse: {e}")),
        };
        let order = |key: &str| -> Result<Vec<Step>, Error> {
            let list = all
                .get(key)
                .and_then(Value::as_array)
                .ok_or_else(|| Error::Unread(format!("{key} is not a list")))?;
            list.iter()
                .map(|v| {
                    v.as_str()
                        .and_then(Step::parse)
                        .ok_or_else(|| Error::Unread(format!("{key} step {v} is not a step")))
                })
                .collect()
        };
        let pinned = match all.get("pinned").filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .and_then(Step::parse)
                .map(Some)
                .ok_or_else(|| Error::Unread(format!("pinned {v} is not a step"))),
        };
        match (order("plan"), order("build"), pinned) {
            (Ok(plan), Ok(build), Ok(pinned)) => {
                let mirror = all.get("mirror").and_then(Value::as_bool).unwrap_or(true);
                let gate_fallback = all
                    .get("gate_fallback")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                (
                    Orders {
                        plan,
                        build,
                        mirror,
                        gate_fallback,
                        pinned,
                    },
                    None,
                )
            }
            (Err(why), _, _) | (_, Err(why), _) | (_, _, Err(why)) => bad(why.to_string()),
        }
    }

    pub fn read(state: &Path) -> (Orders, Option<String>) {
        Self::of_text(std::fs::read_to_string(state.join(FILE)).ok().as_deref())
    }

    pub fn write(&self, state: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(&self.json()).unwrap_or_default() + "\n";
        crate::cmds::files::put_unique(&state.join(FILE), &text)
            .map_err(|why| std::io::Error::other(why.to_string()))
    }
}

impl Default for Orders {
    fn default() -> Self {
        Self::defaults()
    }
}
