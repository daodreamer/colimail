//! MIME parsing and building, and HTML sanitizing. Pure functions without I/O.

mod build;
mod content;
mod copied;
mod css;
mod fonts;
mod headers;
mod html;
mod links;
mod mailto;
mod outgoing;
mod print;
mod quotation;
mod sender;
mod signature;
mod sorting;
mod unsubscribe;

pub use build::{
    DRAFT_HEADER, NewMessage, ORIGIN_HEADER, Part, Purpose, UNFINISHED_HEADER, build_message,
    encoded_size, mailable, plain_text, with_bcc,
};
pub use content::{
    Attachment, Content, attachment_data, attachments_data, filename_key, numbered_filename,
    parse_content, safe_filename,
};
pub use copied::copied_links;
pub use fonts::{BaseFont, DEFAULT_SIZE, FontKind, font_stack, is_font_name, is_font_size};
pub use headers::{Address, Headers, parse_headers};
pub use html::{
    Page, Pictures, Quote, is_often_refused, is_viewable, link_address, picture_type, quote_html,
    remote_address, safe_link, sanitize_html,
};
pub use links::{real_link, with_real_links};
pub use mailto::{MailTo, parse_mailto};
pub use print::{Heading, print_html, print_text};
pub use quotation::{Found, Quotation, find_quotation, text_to_quote};
pub use sender::{Doubt, Sender, sender};
pub use signature::own_html;
pub use sorting::{
    BULK_HEADERS, Clue, Examined, Kind, SORTING_RULES, Sorted, examine_message, sort_message,
};
pub use unsubscribe::{Unsubscribe, Way, find_unsubscribe};
