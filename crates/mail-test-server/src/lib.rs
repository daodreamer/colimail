//! Mail servers for tests. Only use this crate as a dev-dependency.
//!
//! - [`FakeServer`] runs inside the test and does what the test tells it to: disconnect, stall or
//!   send nonsense. It knows no more about IMAP than that takes.
//! - [`FakeSmtp`] is the outgoing counterpart. It accepts messages, and fails where
//!   the test tells it to.
//! - [`FakeWeb`] is for what messages ask servers on the web for.
//! - [`FakeOAuth`] is where users log in with the browser, and it is also the browser.
//! - [`FakeSupabase`] knows who is signed in to Colimail itself.
//! - [`Dovecot`] is a real server in a container, for everything that depends on how a server
//!   behaves. Tests that use it are in a file called `tests/dovecot.rs` and marked `#[ignore]`, so
//!   that `cargo test` works without Docker.
//!
//! [`RawClient`] talks to both without the code under test, for example to change a mailbox the way
//! another mail program would.

mod client;
mod clock;
mod dovecot;
mod fake;
mod oauth;
mod smtp;
mod supabase;
mod tls;
mod web;
mod wire;

pub use client::RawClient;
pub use clock::{give_up, pass_time};
pub use dovecot::Dovecot;
pub use fake::{FakeServer, GREETING, Step, current_connection};
pub use oauth::{FakeOAuth, OAuthState};
pub use smtp::{Accepted, FakeSmtp, Fault, SmtpStep};
pub use supabase::{FakeSupabase, UserFault};
pub use web::{FakeWeb, WebAnswer};
