pub struct ReleaseCut;

impl ReleaseCut {
    pub fn next_version(last: &str, changelog: &str, kind: &str) -> String {
        let mut sections = changelog.lines().skip_while(|l| !l.starts_with("## "));
        if !sections
            .next()
            .is_some_and(|top| top.starts_with("## Unreleased"))
        {
            return String::new();
        }
        let added = if kind.is_empty() {
            sections
                .take_while(|l| !l.starts_with("## "))
                .any(|l| l.contains("**Added**"))
        } else {
            kind == "minor"
        };
        let mut numbers = last
            .strip_prefix('v')
            .unwrap_or(last)
            .split('.')
            .map(|n| n.parse::<u64>().unwrap_or(0));
        let (major, minor, patch) = (
            numbers.next().unwrap_or(0),
            numbers.next().unwrap_or(0),
            numbers.next().unwrap_or(0),
        );
        if added {
            format!("v{major}.{}.0", minor + 1)
        } else {
            format!("v{major}.{minor}.{}", patch + 1)
        }
    }
}
