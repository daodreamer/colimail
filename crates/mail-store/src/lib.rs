//! Database, migrations, keys, search and encrypted files. This crate never touches the network.

pub mod accounts;
pub mod addresses;
pub mod arrivals;
mod blobs;
pub mod bodies;
mod changes;
mod data_dir;
pub mod drafts;
pub mod emptying;
mod error;
pub mod folder_changes;
pub mod folder_roles;
pub mod folders;
pub mod habits;
mod key;
mod labels;
pub mod messages;
mod migrations;
pub mod moves;
pub mod operations;
pub mod outbox;
pub mod read_all;
pub mod search;
mod secret;
pub mod settings;
pub mod signatures;
pub mod sorting;
mod store;
pub mod templates;
mod text_enum;
pub mod threads;
pub mod trusted_senders;
pub mod unsubscriptions;
mod vault;
pub mod version_one;

pub use blobs::Blobs;
pub use changes::{Changes, Subscription, touch_inboxes};
pub use data_dir::create as create_data_dir;
pub use error::{Error, Result, describe_io};
pub use rusqlite::{self, Transaction};
pub use secret::{
    KeyringSecretStore, MemorySecretStore, Secret, SecretError, SecretStore, USER_SESSION,
};
pub use store::Store;
pub use vault::{Access, Lock, Vault};
