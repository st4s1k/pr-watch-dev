pub trait Releases {
    fn tag_at(&self) -> i64;
    fn tagged(&self, version: &str) -> bool;
    fn unreleased(&self) -> bool;
    fn fix_at(&self) -> Option<i64>;
    fn cut_waits(&self) -> Option<String>;
    fn held(&self) -> bool;
    fn queued(&self, _lane: &str) -> usize {
        usize::MAX
    }
    fn optimizer_pending(&self) -> bool {
        true
    }
    fn main_head(&self) -> String {
        String::new()
    }
    fn job_room(&self, _job: &str) -> bool {
        false
    }
    fn groom_tick(&self) -> String;
    fn code(&self) -> String;
    fn again(&self);
    fn mtime(&self, path: &str) -> Option<i64>;
    fn alerts_poll(&self) {}
}
