use super::files::{say, who, with_lock};
use crate::cmds::devhome::DevHome;
use crate::reader::sources::{OrderChange, Orders};
use crate::Error;
use std::path::Path;

pub use crate::reader::sources::SET_ORDER_USAGE as USAGE;

pub struct SetOrder;

impl SetOrder {
    fn read(state: &Path) -> Result<Orders, Error> {
        match Orders::read(state) {
            (_, Some(why)) => Err(Error::Unread(why)),
            (orders, None) => Ok(orders),
        }
    }

    pub fn run(tools: &Path, args: &[String], board: bool) -> Result<String, Error> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let change = OrderChange::parse(&words)?;
        let state = DevHome::of(tools).join("state");
        let said = with_lock(
            &state.join("sources.json.lock"),
            || -> Result<String, Error> {
                let mut orders = Self::read(&state)?;
                let said = orders.apply(&change)?;
                orders.write(&state)?;
                Ok(said)
            },
        )??;
        say(tools, &format!("setting: {said}, {}", who(board)));
        Ok(String::new())
    }
}
