//! MIME parsing and HTML sanitizing. Pure functions without I/O.

mod content;
mod headers;

pub use content::{Attachment, Content, attachment_data, parse_content};
pub use headers::{Address, Headers, parse_headers};
