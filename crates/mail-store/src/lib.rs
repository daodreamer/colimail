//! Database, migrations, keys, search and encrypted files. This crate never touches the network.

pub mod accounts;
mod data_dir;
mod error;
mod key;
mod migrations;
mod secret;
mod store;

pub use error::{Error, Result};
pub use rusqlite::{self, Transaction};
pub use secret::{KeyringSecretStore, MemorySecretStore, Secret, SecretError, SecretStore};
pub use store::Store;
