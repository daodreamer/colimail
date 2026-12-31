//! IMAP, SMTP, OAuth, and requests to servers that a message names. This crate never touches the database.

mod error;
pub mod imap;
pub mod oauth;
pub mod pictures;
pub mod proxies;
pub mod smtp;
mod tls;
pub mod unsubscribe;
pub mod web;

pub use error::ErrorKind;
pub use secrecy;
