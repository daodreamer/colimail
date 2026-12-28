//! What the interface shows while the desktop application saves all attachments of a message, which
//! does that itself, because the files leave the data directory.

use serde::Serialize;
use ts_rs::TS;

/// Attachments of a message on their way to a directory, or those that did not get there. Which one
/// it is stays in Rust.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SaveView {
    pub id: i64,
    pub message_id: i64,
    /// Whether this goes on.
    pub is_running: bool,
    /// How many of the files are finished, whether that has worked or not.
    pub done: usize,
    pub total: usize,
    /// What did not work the last time. This stays while it is tried again.
    pub failed: Vec<UnsavedFile>,
}

/// An attachment that was not saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UnsavedFile {
    pub name: Option<String>,
    /// The code of an [`crate::api::ApiError`].
    pub code: String,
}

/// How saving has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub saved: usize,
    pub failed: usize,
}
