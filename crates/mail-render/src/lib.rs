//! MIME parsing and HTML sanitizing. Pure functions without I/O.

mod headers;

pub use headers::{Address, Headers, parse_headers};
