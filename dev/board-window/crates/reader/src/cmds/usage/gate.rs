pub const WAITS: &str = "Build waits for room: ";

pub struct GateRun;

impl GateRun {
    pub fn whole(x: f64) -> String {
        format!("{:.0}", x + 0.0).replace("-0", "0")
    }
}
