//! MIME parsing and HTML sanitizing. Pure functions without I/O.

mod content;
mod css;
mod headers;
mod html;

pub use content::{Attachment, Content, attachment_data, parse_content};
pub use headers::{Address, Headers, parse_headers};
pub use html::{
    Page, Pictures, is_viewable, link_address, picture_type, remote_address, safe_link,
    sanitize_html,
};
