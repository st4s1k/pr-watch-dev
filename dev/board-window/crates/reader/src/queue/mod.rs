pub mod pictures;

pub const BRANCH: &str = "queue";

pub mod text {
    pub fn slug_of(title: &str) -> String {
        let lower = title.to_lowercase();
        let mut out = String::new();
        for c in lower.chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                out.push(c);
            } else if !out.ends_with('-') {
                out.push('-');
            }
        }
        let out: String = out.trim_start_matches('-').chars().take(40).collect();
        out.trim_end_matches('-').to_string()
    }
}

pub mod priority {
    pub const MAINTAINER: &str = "maintainer";
    pub const DEV_CHAT: &str = "dev-chat";
    pub const GROOM: &str = "groom";

    pub struct Setter;

    impl Setter {
        pub fn holds(by: Option<&str>) -> bool {
            matches!(by, Some(MAINTAINER | DEV_CHAT))
        }
    }
}
