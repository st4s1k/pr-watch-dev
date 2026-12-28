use num_traits::ToPrimitive;

pub struct Whole;

impl Whole {
    pub fn of(number: f64) -> i64 {
        let end = if number > 0.0 {
            i64::MAX
        } else if number < 0.0 {
            i64::MIN
        } else {
            0
        };
        number.to_i64().unwrap_or(end)
    }

    pub fn unsigned(number: f64) -> u64 {
        Self::of(number).max(0).cast_unsigned()
    }

    pub fn count(number: f64) -> usize {
        usize::try_from(Self::unsigned(number)).unwrap_or(usize::MAX)
    }
}

pub struct WholeNumber;

impl WholeNumber {
    pub fn text(n: f64) -> String {
        if n.fract() == 0.0 && n.abs() < 1e15 {
            format!("{}", Whole::of(n))
        } else {
            n.to_string()
        }
    }
}
