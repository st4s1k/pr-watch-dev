pub mod bugshold;
pub mod freeze;
pub mod lane;
pub mod macwait;
pub mod process;
pub mod prw;
pub mod release;

pub mod pictures {
    pub const PICTURES_FAILED: &str = "docs-pictures.failed";
}

pub mod world {
    pub const KIND: &str = ".release-kind";
}

pub fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

pub fn valid_sha(sha: &str) -> bool {
    (7..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}
