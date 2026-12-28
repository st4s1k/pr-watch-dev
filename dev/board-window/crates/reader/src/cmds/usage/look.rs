#[derive(Default, Debug)]
pub struct Pace {
    pub calendar: f64,
    pub words: String,
    pub back: Option<i64>,
    pub opens: Option<i64>,
    pub free: bool,
}

impl Pace {
    pub fn r1(x: f64) -> f64 {
        format!("{x:.1}").parse().unwrap_or(x)
    }

    pub fn side(used: f64, cal: f64) -> String {
        let gap = Pace::r1(Pace::r1(used) - Pace::r1(cal));
        if gap.abs() < 0.1 {
            "on pace".to_string()
        } else {
            format!(
                "{:.1} % {}",
                gap.abs(),
                if gap > 0.0 { "ahead" } else { "to spare" }
            )
        }
    }
}
