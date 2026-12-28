use prw_types::quotaseries::QuotaSeries;

pub struct Falls;

impl Falls {
    pub fn fell(was: f64, week: f64) -> bool {
        QuotaSeries::fell(was, week)
    }
}
