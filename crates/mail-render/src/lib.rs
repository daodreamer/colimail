//! MIME parsing and building, and HTML sanitizing. Pure functions without I/O.

mod build;
mod content;
mod css;
mod headers;
mod html;

pub use build::{
    DRAFT_HEADER, NewMessage, Part, Purpose, UNFINISHED_HEADER, build_message, mailable, plain_text,
};
pub use content::{Attachment, Content, attachment_data, parse_content};
pub use headers::{Address, Headers, parse_headers};
pub use html::{
    Page, Pictures, is_viewable, link_address, picture_type, remote_address, safe_link,
    sanitize_html,
};
