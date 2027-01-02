//! Account tasks, sync, the operation queue and the outbox, built on the other mail crates.

mod accounts;
pub mod answer;
pub mod api;
pub mod arrivals;
mod bodies;
mod clock;
pub mod compose;
pub mod drafts;
pub mod edition;
mod error;
mod files;
pub mod gate;
mod oauth_clients;
pub mod outbox;
pub mod preferences;
mod roles;
pub mod saves;
mod sender;
mod servers;
pub mod setup;
pub mod sorting;
mod sync;
mod tasks;
pub mod templates;
pub mod transfer;
mod trust;
pub mod undo;
mod unread;
pub mod unsubscribe;
pub mod updates;
pub mod version_one;
mod view;

pub use accounts::{Accounts, Credentials, IdentityLogin, OAuthLogin, PasswordAccount};
pub use bodies::{AttachmentFile, Bodies, Body};
pub use clock::WallClock;
pub use error::{Error, Result};
pub use files::{DraftFile, IncomingFile, MAX_FILE_BYTES};
pub use mail_proto::{
    ErrorKind,
    imap::Connector,
    proxies, secrecy,
    smtp::{SmtpConnector, SmtpTimeouts},
    web::Web,
};
pub use mail_render::Heading;
pub use mail_render::{
    copied_links, filename_key, is_viewable, numbered_filename, safe_filename, safe_link,
};
pub use mail_store::{
    KeyringSecretStore, MemorySecretStore, SecretStore, Store, Vault,
    accounts::{Account, AccountState, AuthKind, Provider, Server, TlsMode},
    bodies::Attachment,
    create_data_dir, folder_changes, folder_roles, folders, messages,
    operations::{Change, Failure, Flag},
    search,
};
pub use oauth_clients::{BrowserTurn, OAuthClients};
pub use servers::preset;
pub use sync::Sync;
pub use tasks::{Engine, Intervals, Status, Statuses};
pub use view::View;
