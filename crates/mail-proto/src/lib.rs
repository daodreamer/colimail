//! IMAP, SMTP and OAuth. This crate never touches the database.

mod error;
pub mod imap;
pub mod oauth;
mod tls;

pub use error::ErrorKind;
pub use secrecy;
