pub use prw_dev_reader::error::*;

pub fn http_err(e: impl std::fmt::Display) -> Error {
    Error::Http(e.to_string())
}
