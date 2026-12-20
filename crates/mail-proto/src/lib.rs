//! IMAP, SMTP and OAuth. This crate never touches the database.

mod error;
pub mod oauth;

pub use error::ErrorKind;
pub use secrecy;
