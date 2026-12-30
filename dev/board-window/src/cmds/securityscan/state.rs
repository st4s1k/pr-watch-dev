pub use prw_dev_reader::cmds::securityscan::{SecurityState, SecuritySummary, SECURITY_FILE};

use crate::cmds::files::put_unique;
use crate::Error;
use std::path::Path;

pub fn write_state(path: &Path, state: &SecurityState) -> Result<(), Error> {
    put_unique(path, &state.to_json())
}
