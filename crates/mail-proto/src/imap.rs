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
mod patience;
mod uid_set;

use std::collections::HashSet;

pub use connection::Connection;
pub use connector::{Connector, Login, ServerAddress, TlsMode};
pub use error::{ImapError, Refusal};
pub use names::{decode_folder_name, encode_folder_name};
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

    /// Fetches the flags of those messages in `uids` that changed after the state `since` of the
    /// folder, which is an earlier [`Selected::highest_modseq`]. Needs the CONDSTORE extension.
    fn changed_flags(
        &mut self,
        uids: &UidSet,
        since: u64,
    ) -> impl Future<Output = Result<Vec<Message>>> + Send;

    /// Returns which of `uids` exist, in ascending order.
    fn existing_uids(&mut self, uids: &UidSet) -> impl Future<Output = Result<Vec<u32>>> + Send;

    /// Sets or removes a flag of the messages in `uids`. UIDs without a message are ignored.
    ///
    /// If this fails for another reason than a refusal, the server may have done it anyway.
    /// Repeating it does no harm.
    fn set_flag(
        &mut self,
        uids: &UidSet,
        flag: Flag,
        value: bool,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Moves messages to another folder. Needs the MOVE extension.
    ///
    /// UIDs without a message are ignored, so repeating it does no harm. The result has the new UIDs
    /// if the server tells them.
    fn move_to(
        &mut self,
        uids: &UidSet,
        folder: &str,
    ) -> impl Future<Output = Result<Option<Copied>>> + Send;

    /// Like [`Self::move_to`] for servers without the extension: the messages stay here as well.
    /// Repeating it adds more copies.
    fn copy_to(
        &mut self,
        uids: &UidSet,
        folder: &str,
    ) -> impl Future<Output = Result<Option<Copied>>> + Send;

    /// Deletes messages for good, and no others: messages that somebody else has marked as deleted
    /// stay. Without the UIDPLUS extension, they lose this mark for a moment.
    fn delete(&mut self, uids: &UidSet) -> impl Future<Output = Result<()>> + Send;

    /// Creates a folder. The name is as in [`Folder::name`], with all levels.
    fn create_folder(&mut self, name: &str) -> impl Future<Output = Result<()>> + Send;

    /// Gives a folder another name. The folders in it get the new name as well.
    fn rename_folder(&mut self, name: &str, new: &str) -> impl Future<Output = Result<()>> + Send;

    /// Deletes a folder with all messages in it, for good. The folders in it stay.
    ///
    /// It should not be the open one, because servers disagree about what happens then.
    fn delete_folder(&mut self, name: &str) -> impl Future<Output = Result<()>> + Send;

    /// Adds a folder to those that the user wants to see, or takes it off that list. Many mail
    /// programs only show the folders on it, but this one shows all.
    fn subscribe(&mut self, name: &str, value: bool) -> impl Future<Output = Result<()>> + Send;

    /// Waits until the server reports a change in the open folder, and returns `true`. Returns
    /// `false` if `stop` finishes first. Needs the IDLE extension.
    ///
    /// Servers end a session after 30 minutes without a command, so `stop` must come before that.
    /// Changes between two calls are reported by the second one. What changed is not returned,
    /// because servers describe it with sequence numbers.
    fn idle(
        &mut self,
        stop: impl Future<Output = ()> + Send,
    ) -> impl Future<Output = Result<bool>> + Send;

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

    /// The largest message that can be added to any folder, in bytes (RFC 7889).
    pub fn append_limit(&self) -> Option<u64> {
        let mut names = self.0.iter();
        names.find_map(|name| name.strip_prefix("APPENDLIMIT=")?.parse().ok())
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
    /// The flags that can be changed for good. Servers that do not say keep all of them.
    pub permanent_flags: Option<Vec<String>>,
}

impl Selected {
    /// Whether the folder keeps a flag for good.
    pub fn keeps(&self, flag: Flag) -> bool {
        let Some(flags) = &self.permanent_flags else {
            // Such a server does not promise anything about flags of others.
            return flag != Flag::Forwarded;
        };
        let is_it = |name: &String| name.eq_ignore_ascii_case(flag.name());
        flags.iter().any(is_it)
            || (flag == Flag::Forwarded && flags.iter().any(|name| name == r"\*"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Flags,
    /// Needs the CONDSTORE extension.
    ModSeq,
    ReceivedAt,
    Size,
    /// The headers that a message list and threads need, and the one that marks our own drafts. They are fetched as text instead of as
    /// ENVELOPE, so that the server does not interpret them, and one odd message cannot produce an
    /// answer that is impossible to parse. ENVELOPE also lacks `References`.
    Headers,
    /// Whether the message has attachments.
    Attachments,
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
    /// The header lines, ending with an empty one.
    pub headers: Option<Vec<u8>>,
    pub has_attachments: Option<bool>,
    pub gmail_message_id: Option<u64>,
    pub body: Option<Vec<u8>>,
}

/// Where messages are after they were moved or copied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Copied {
    /// The [`Selected::uid_validity`] of the new folder that the UIDs belong to.
    pub uid_validity: u32,
    /// The old UID of each message with the new one.
    pub uids: Vec<(u32, u32)>,
}

/// A flag that [`ImapSession::set_flag`] can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Seen,
    Flagged,
    Answered,
    /// A keyword that not every server knows, see [`Selected::keeps`].
    Forwarded,
}

impl Flag {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Seen => r"\Seen",
            Self::Flagged => r"\Flagged",
            Self::Answered => r"\Answered",
            Self::Forwarded => "$Forwarded",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
    pub deleted: bool,
}
