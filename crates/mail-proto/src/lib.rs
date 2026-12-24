//! IMAP, SMTP, OAuth and pictures on other servers. This crate never touches the database.

mod error;
pub mod imap;
pub mod oauth;
pub mod pictures;
pub mod proxies;
pub mod smtp;
mod tls;

pub use error::ErrorKind;
pub use secrecy;
