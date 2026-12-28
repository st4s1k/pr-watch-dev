use crate::reader::sources::Pool;

pub struct Orchestrator {
    pub id: &'static str,
    pub planner: &'static str,
    pub executor: &'static str,
    pub efforts: &'static [&'static str],
}

pub const ORCHESTRATORS: [Orchestrator; 2] = [
    Orchestrator {
        id: "gemini-pro-orchestrator-neon",
        planner: "Gemini 4 Neon",
        executor: "Gemini 4 Hydrogen",
        efforts: &["low", "medium", "high", "xhigh"],
    },
    Orchestrator {
        id: "gemini-pro-orchestrator",
        planner: "Gemini 4 Carbon",
        executor: "Gemini 4 Hydrogen",
        efforts: &["low", "medium", "high"],
    },
];

impl Orchestrator {
    pub fn label_of(&self, effort: &str) -> &'static str {
        let level = if self.efforts.contains(&effort) {
            effort
        } else if effort == "max" {
            self.efforts.last().copied().unwrap_or("high")
        } else {
            "high"
        };
        match level {
            "low" => "Low",
            "medium" => "Medium",
            "xhigh" => "XHigh",
            _ => "High",
        }
    }
}

pub struct Agy;

impl Agy {
    pub fn orchestrator(model: &str) -> Option<&'static Orchestrator> {
        ORCHESTRATORS.iter().find(|o| o.id == model)
    }

    pub fn offered(model: &str) -> bool {
        (!model.contains("orchestrator") || Self::orchestrator(model).is_some())
            && Pool::of_model(model).is_some()
    }
}
