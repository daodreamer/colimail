//! What version 1 has left on the computer, for the interface. `mail-store` finds and removes it.

use serde::Serialize;
use ts_rs::TS;

pub use mail_store::{
    SecretError,
    version_one::{Cleaned, Directories, Leftovers, OldDrafts, OldSecrets, System, SystemSecrets},
};

/// Drafts of version 1, which are on no server. The user has to decide what becomes of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OldDraftsView {
    /// Unknown if they cannot be read.
    pub count: Option<u32>,
    pub directory: String,
}

impl From<OldDrafts> for OldDraftsView {
    fn from(drafts: OldDrafts) -> Self {
        Self {
            count: drafts.count,
            directory: drafts.directory.display().to_string(),
        }
    }
}
