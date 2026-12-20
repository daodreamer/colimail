//! IMAP connections.
//!
//! `async-imap` transmits and parses, but nothing of it is visible outside this module. Its methods
//! for single commands are not used: they report a refused command or a lost connection during
//! `FETCH`, `SEARCH` and `LIST` as a success without results, which sync would take for an empty
//! mailbox.

mod connection;
mod connector;
mod error;
mod names;
mod uid_set;

use std::collections::HashSet;

pub use connection::Connection;
pub use connector::{Connector, Login, ServerAddress, TlsMode};
pub use error::{ImapError, Refusal};
pub use names::decode_folder_name;
pub use uid_set::UidSet;

type Result<T> = std::result::Result<T, ImapError>;

/// What sync needs from a server once it is logged in. The rest of the engine depends on this
/// trait, so that the library behind it can be replaced (D-03).
///
/// After an error that does not come from the server's answer, and after a future was dropped
/// before it finished, the connection is out of step with the server. It then refuses further
/// commands with [`ImapError::ConnectionLost`].
pub trait ImapSession: Send {
    fn capabilities(&self) -> &Capabilities;

    /// Whether commands can still be sent.
    fn is_usable(&self) -> bool;

    fn list_folders(&mut self) -> impl Future<Output = Result<Vec<Folder>>> + Send;

    /// Opens a folder by its [`Folder::name`]. UIDs in later calls refer to it.
    fn select(&mut self, folder: &str) -> impl Future<Output = Result<Selected>> + Send;

    /// Fetches `items` of the messages in `uids`, in ascending order of their UIDs.
    ///
    /// UIDs without a message are left out, and so are single items that the server did not send.
    /// Nothing is marked as read.
    fn fetch(
        &mut self,
        uids: &UidSet,
        items: &[Item],
    ) -> impl Future<Output = Result<Vec<Message>>> + Send;

    /// Returns which of `uids` exist, in ascending order.
    fn existing_uids(&mut self, uids: &UidSet) -> impl Future<Output = Result<Vec<u32>>> + Send;

    /// Keeps the connection alive, and shows whether it still is.
    fn noop(&mut self) -> impl Future<Output = Result<()>> + Send;

    /// Ends the session properly.
    fn logout(self) -> impl Future<Output = Result<()>> + Send;
}

/// The extensions that a server supports after logging in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities(HashSet<String>);

impl Capabilities {
    pub fn has(&self, name: &str) -> bool {
        self.0.contains(&name.to_ascii_uppercase())
    }
}

impl<S: AsRef<str>> FromIterator<S> for Capabilities {
    fn from_iter<I: IntoIterator<Item = S>>(names: I) -> Self {
        let upper = |name: S| name.as_ref().to_ascii_uppercase();
        Self(names.into_iter().map(upper).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    /// The name as the server writes it. Use it for commands and [`decode_folder_name`] for users.
    pub name: String,
    pub delimiter: Option<String>,
    pub role: Option<FolderRole>,
    /// Folders like `[Gmail]` only contain other folders and cannot be opened.
    pub selectable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderRole {
    Inbox,
    All,
    Archive,
    Drafts,
    Flagged,
    Junk,
    Sent,
    Trash,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub uid_validity: u32,
    pub uid_next: Option<u32>,
    pub exists: u32,
    /// `None` if the server does not support CONDSTORE for this folder.
    pub highest_modseq: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Flags,
    /// Needs the CONDSTORE extension.
    ModSeq,
    ReceivedAt,
    Size,
    Envelope,
    /// Needs the X-GM-EXT-1 extension.
    GmailMessageId,
    /// The whole message.
    Body,
}

/// What a server sent about a message. Items that were not requested are `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub uid: u32,
    pub flags: Option<Flags>,
    pub modseq: Option<u64>,
    /// INTERNALDATE, in Unix seconds.
    pub received_at: Option<i64>,
    pub size: Option<u32>,
    pub envelope: Option<Envelope>,
    pub gmail_message_id: Option<u64>,
    pub body: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
    pub deleted: bool,
}

/// Headers of a message as they are in it, with encoded words still encoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Envelope {
    pub subject: Option<Vec<u8>>,
    pub from: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub in_reply_to: Option<Vec<u8>>,
    pub message_id: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub name: Option<Vec<u8>>,
    /// The part before the `@`.
    pub mailbox: Vec<u8>,
    pub host: Vec<u8>,
}
