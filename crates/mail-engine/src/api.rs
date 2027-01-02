//! What an interface needs: reading the local database, opening messages, and events about what
//! changed. Nothing here waits for a server, except adding an account or changing its login.
//!
//! The types are exported to TypeScript with `ts-rs`. Run `COLIMAIL_UPDATE_BINDINGS=1 cargo test -p
//! mail-engine --test bindings` after changing them.

use std::{
    collections::{BTreeSet, HashSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use mail_proto::{imap::Connector, pictures::Pictures, smtp::SmtpConnector, web::Web};
use mail_render::{Address, is_viewable, link_address, parse_mailto};
use mail_store::{
    Changes, Store, Transaction,
    accounts::{self, AccountState},
    addresses::{self, Contact},
    bodies::Attachment,
    drafts,
    folder_changes::{self, Destinations, Fate, FolderChange, FolderFailure, Shown},
    folder_roles::{self, Assignment},
    folders::{self, FolderRole},
    messages::{self, Listed, Place, Rows},
    moves,
    operations::{self, Change, Failure, Flag},
    outbox,
    search::{self, Terms},
    sorting::{self, Section},
    threads,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing::{info, warn};
use ts_rs::TS;
use url::Url;

use crate::{
    Accounts, AttachmentFile, Bodies, Engine, Error, Intervals, Result, Status, Sync,
    answer::key,
    compose::Compositions,
    preferences::Preferences,
    setup::{
        self, AccountSettings, AccountSetup, Attempts, OAuthProvider, PasswordChange, PasswordInput,
    },
    trust,
    undo::Undoable,
    unsubscribe::{Requests, UnsubscribeView},
    view,
};

/// How long changes are collected before they are reported together.
const EVENT_DELAY: Duration = Duration::from_millis(100);
/// More changed messages than this are reported as "many", so that events stay small.
const MAX_REPORTED: usize = 1000;
const MAX_PAGE: u32 = 500;
/// The maximum number of search results, because finding all matches of a common word takes long.
const MAX_FOUND: usize = 10_000;
/// How many people are suggested at once.
const MAX_CONTACTS: usize = 8;

/// Errors as the interface sees them. It translates the code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub code: String,
    /// How the server explained it, in its own language.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server_text: Option<String>,
    /// For `oauth_required`: whom to log in with.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<OAuthProvider>,
}

/// Every error that the user sees comes through here, so this is where it is logged.
impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        info!(code = error.code(), %error, "the interface got an error");
        Self {
            code: error.code().to_owned(),
            server_text: error.server_text().map(str::to_owned),
            provider: match error {
                Error::OAuthRequired(provider) => OAuthProvider::of(provider),
                _ => None,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: i64,
    pub email: String,
    pub display_name: Option<String>,
    pub provider: String,
    pub status: AccountStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub state: SyncState,
    /// Why, for `retrying` and `failed`. For `login_required`, it is `login_refused` if the mail
    /// server refused the login, and `null` if the saved login is missing or invalid.
    pub code: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    /// The engine has not reported anything yet.
    Starting,
    Syncing,
    UpToDate,
    Retrying,
    LoginRequired,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Inbox,
    All,
    Archive,
    Drafts,
    Flagged,
    Junk,
    Sent,
    Trash,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub id: i64,
    pub account_id: i64,
    pub name: String,
    /// The levels of the name, the folder itself last. A parent that is not listed is still named
    /// here.
    pub path: Vec<String>,
    pub role: Option<Role>,
    /// Folders that only contain other folders cannot be opened.
    pub selectable: bool,
    /// Whether it can be renamed and deleted. The inbox and others with a role cannot.
    pub can_change: bool,
    /// Whether folders can be created in it.
    pub can_contain: bool,
    pub unread: u32,
    /// How many messages are in it.
    pub messages: u32,
}

/// Which folder of an account is used for something. The IDs are those of folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
pub struct FolderChoice {
    pub role: Role,
    /// What the user has chosen, or `null` to use the one that is found.
    pub chosen: Option<i64>,
    /// What the server says or the name suggests. `null` if there is none.
    pub found: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Person {
    pub name: Option<String>,
    pub email: String,
}

impl From<Address> for Person {
    fn from(address: Address) -> Self {
        Self {
            name: address.name,
            email: address.email,
        }
    }
}

/// A list of messages that is read by position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mailbox {
    Folder {
        id: i64,
    },
    /// The inboxes of all accounts together.
    Inboxes,
    /// The promotions in them. The other two do not have these, unless the user does not want them
    /// apart.
    Promotions,
}

impl Mailbox {
    pub(crate) fn folders(self, tx: &Transaction<'_>) -> mail_store::Result<Vec<i64>> {
        match self {
            Self::Folder { id } => Ok(vec![id]),
            Self::Inboxes | Self::Promotions => folders::inboxes(tx),
        }
    }

    /// What it shows of these folders.
    pub(crate) fn section(self, tx: &Transaction<'_>) -> mail_store::Result<Section> {
        Ok(match self {
            Self::Promotions => Section::Promotions,
            _ if Preferences::read(tx)?.sort_promotions => Section::Main,
            _ => Section::Everything,
        })
    }
}

/// What the user can change about messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// Read.
    Seen,
    /// Starred.
    Flagged,
}

impl From<Mark> for Flag {
    fn from(mark: Mark) -> Self {
        match mark {
            Mark::Seen => Self::Seen,
            Mark::Flagged => Self::Flagged,
        }
    }
}

/// Which messages to change.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Targets {
    Messages {
        ids: Vec<i64>,
        /// Where the user sees them. A message that is also in another folder is only moved out of
        /// this one. `null` for search results.
        mailbox: Option<Mailbox>,
    },
    /// Rows of a list of conversations, by thread ID. Only messages in this mailbox are changed,
    /// because the row only shows their state.
    Conversations { ids: Vec<i64>, mailbox: Mailbox },
}

/// A question to the user, before everything in a mailbox is marked as read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
pub struct ReadAll {
    /// For [`Api::action_read_all`].
    pub id: i64,
    /// How many messages are unread, as the folders show it.
    pub messages: u32,
}

/// A question to the user, before everything in the trash or a junk folder is deleted for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Emptying {
    /// For [`Api::action_empty`].
    pub id: i64,
    /// How many messages would be deleted.
    pub messages: u32,
    /// How many others are there that stay, for example drafts that are being written.
    pub kept: u32,
    /// Whether the server may have older messages there that are not known here yet. They stay too.
    pub has_older: bool,
}

/// What did not work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FailedChange {
    Mark {
        mark: Mark,
        value: bool,
    },
    Move,
    /// For good.
    Delete,
    CreateFolder {
        name: String,
    },
    RenameFolder {
        name: String,
        new_name: String,
    },
    /// Into another folder or out of one. It can have got a new name at the same time.
    MoveFolder {
        name: String,
    },
    DeleteFolder {
        name: String,
    },
}

/// Where a folder can be moved. It is in none of these already.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderDestinations {
    /// Out of all others.
    pub top: bool,
    /// The ID of the inbox if the server only allows folders in there, which makes it the same
    /// place as the top.
    pub top_folder: Option<i64>,
    /// The IDs of the folders that it can be put into.
    pub folders: Vec<i64>,
}

/// What deleting a folder would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
pub struct FolderDeletion {
    /// How many folders in it would be deleted as well.
    pub subfolders: u32,
    pub messages: MessageFate,
}

/// What happens to the messages of a folder that is deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MessageFate {
    /// The folder is a label of Gmail. They stay in the folder with all mail.
    Kept,
    Trash,
    /// There is no trash.
    Gone,
}

/// The answer to a request to delete messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Deleted {
    Done,
    /// Nothing has happened yet, because so many messages would be gone for good. Ask the user, and
    /// then try again with `for_good`.
    Confirm {
        messages: u32,
    },
}

/// What came of undoing something ([`Undoable`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct UndoneView {
    /// How many messages are where they were before.
    pub count: u32,
    /// The first of them.
    pub messages: Vec<i64>,
    /// How many are not: somebody has moved them on, or their old folder is gone.
    pub left: u32,
}

/// A change that was undone because the server did not accept it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FailureView {
    pub id: i64,
    pub account_id: i64,
    pub change: FailedChange,
    /// How many messages it concerns, or 0 if it is about a folder.
    pub messages: u32,
    /// The code of the error.
    pub code: String,
}

/// A message in a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MessageRow {
    pub id: i64,
    pub account_id: i64,
    pub thread_id: i64,
    /// How many messages the conversation has, or 1 unless the list shows conversations.
    pub thread_size: u32,
    /// Unix seconds.
    pub received_at: i64,
    pub subject: Option<String>,
    pub from: Vec<Person>,
    /// The first ones, for a line of names. [`Opened`] has all of them.
    pub to: Vec<Person>,
    pub to_count: u32,
    pub cc: Vec<Person>,
    pub cc_count: u32,
    /// The user has written it, so the recipients are shown. Not in an inbox.
    pub is_outgoing: bool,
    /// It is in the junk folder, and nowhere else.
    pub is_junk: bool,
    /// Only known after the message was downloaded.
    pub preview: Option<String>,
    /// `null` while it is unknown.
    pub has_attachments: Option<bool>,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    /// It can be continued in a window for writing.
    pub draft: bool,
    /// The folders that it is in, for search results. Empty in the lists of a mailbox and in
    /// conversations.
    pub folders: Vec<i64>,
    /// It is among the promotions, and not in the inbox itself. Only in search results.
    pub is_promotion: bool,
    /// What the user searched for, if it is in what the row shows. Only in search results.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub matches: Option<RowMatches>,
}

/// Where the texts of a [`MessageRow`] have what was searched for: from and to, counted in UTF-16.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
pub struct RowMatches {
    pub subject: Vec<[u32; 2]>,
    pub preview: Vec<[u32; 2]>,
    /// The first people of each kind.
    pub from: Vec<PersonMatches>,
    pub to: Vec<PersonMatches>,
    pub cc: Vec<PersonMatches>,
}

/// The same for a [`Person`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
pub struct PersonMatches {
    pub name: Vec<[u32; 2]>,
    pub email: Vec<[u32; 2]>,
}

/// Messages or conversations of a [`Mailbox`] by position, the newest at position 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct MessageSlice {
    /// The position of the first row.
    pub offset: u32,
    pub rows: Vec<MessageRow>,
    /// How many there are, counted together with the rows.
    pub total: u32,
}

/// The messages that a search found, the newest first. Their rows are read separately, only for the
/// visible ones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub ids: Vec<i64>,
    /// Whether there are older ones that are not listed.
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentView {
    pub id: i64,
    pub filename: Option<String>,
    /// As the sender declared it.
    pub mime_type: String,
    pub size: i64,
    /// The text shows it. All others have to be listed.
    pub is_inline: bool,
    /// Whether it can be opened. If not, it can only be saved.
    pub is_viewable: bool,
}

/// A link that somebody clicked in a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    /// The whole address.
    pub address: String,
    /// What to look at before opening it: the server, or the recipient of a new message.
    /// International names are in ASCII, which reveals letters that only look alike.
    pub target: String,
    /// It starts a new message, which needs no question before.
    pub is_mail: bool,
}

impl LinkView {
    /// Reads the query of a `/link?` address in a message. Returns `None` if the link must not be
    /// opened.
    pub fn new(query: &str) -> Option<Self> {
        link_address(query).map(Self::of)
    }

    pub(crate) fn of(url: Url) -> Self {
        Self {
            target: url.host_str().unwrap_or(url.path()).to_owned(),
            is_mail: url.scheme() == "mailto",
            address: url.into(),
        }
    }

    /// What copying the link gives: its address, or the addresses of the recipients for a new
    /// message.
    pub fn to_copy(&self) -> String {
        let mail = self.is_mail.then(|| parse_mailto(&self.address)).flatten();
        let people: Vec<_> = mail
            .iter()
            .flat_map(|mail| mail.to.iter().map(|person| person.email.as_str()))
            .collect();
        if people.is_empty() {
            self.address.clone()
        } else {
            people.join(", ")
        }
    }
}

/// The remote pictures of a message. Loading them tells the sender that the message was read, and
/// from where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemotePictures {
    None,
    /// They can be shown at once.
    Shown,
    /// They are only shown if the user asks for it.
    Blocked {
        reason: BlockReason,
        /// Who can be trusted, so that the pictures are always shown. `null` if that would not
        /// help.
        sender: Option<String>,
    },
}

/// Why pictures are not shown at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BlockReason {
    /// The message is in the junk folder.
    Junk,
    /// The server that received the message could not confirm the sender.
    Unconfirmed,
    /// The name of the sender is an address of another domain.
    Disguised,
    /// The user wants to be asked, or the message is a draft and quotes somebody.
    Default,
}

/// Everybody whom a message names as a recipient.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
pub struct RecipientsView {
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    /// Only messages of the user can have these: drafts, and copies of what was sent.
    pub bcc: Vec<Person>,
}

/// The content of a message, or that it is on its way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Opened {
    #[serde(rename_all = "camelCase")]
    Ready {
        text: String,
        /// The sanitized HTML is not sent here: it is shown through its own protocol
        /// ([`Api::view`]).
        has_html: bool,
        remote_pictures: RemotePictures,
        attachments: Vec<AttachmentView>,
        recipients: RecipientsView,
        /// How to leave the mailing list that it comes from, if there is a safe way.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        unsubscribe: Option<Box<UnsubscribeView>>,
    },
    /// An event reports when it has arrived or failed.
    Downloading,
}

/// What changed since the last event. Read what is shown of it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Changed {
        accounts: Vec<i64>,
        /// Also folders whose messages changed.
        folders: Vec<i64>,
        /// `null` if there were too many to list: then anything may have changed.
        messages: Option<Vec<i64>>,
    },
    #[serde(rename_all = "camelCase")]
    DownloadFailed { message_id: i64, error: ApiError },
    /// The pictures of a message on other servers cannot be loaded because of the proxy.
    #[serde(rename_all = "camelCase")]
    PicturesFailed { message_id: i64, error: ApiError },
    /// [`Api::action_unsubscribe`] is done, or has failed. [`Opened`] says which, also for other
    /// messages of the same list.
    #[serde(rename_all = "camelCase")]
    UnsubscribeEnded { message_id: i64 },
}

/// The engine with everything an interface needs. Clones share it.
#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    store: Arc<Store>,
    accounts: Accounts,
    bodies: Bodies,
    engine: Engine,
    web: Web,
    pictures: Pictures,
    unsubscribing: Requests,
    compositions: Compositions,
    imap: Connector,
    smtp: SmtpConnector,
    attempts: Attempts,
    downloads: Mutex<HashSet<i64>>,
    /// Events that are no changes of the database.
    failures: mpsc::UnboundedSender<Event>,
    events: Mutex<Option<mpsc::UnboundedReceiver<Event>>>,
}

impl Api {
    /// Starts keeping all accounts in sync. Must be called in a tokio runtime.
    pub fn start(
        sync: Sync,
        accounts: Accounts,
        store: Arc<Store>,
        smtp: SmtpConnector,
        web: Web,
        intervals: Intervals,
    ) -> Self {
        let imap = sync.connector().clone();
        let bodies = Bodies::new(Arc::clone(&store));
        let sync = sync.outgoing(smtp.clone());
        let engine = Engine::start(accounts.clone(), sync, bodies.clone(), intervals);
        let (failures, events) = mpsc::unbounded_channel();
        Self(Arc::new(Inner {
            store,
            accounts,
            bodies,
            engine,
            pictures: Pictures::new(web.clone()),
            web,
            unsubscribing: Requests::default(),
            compositions: Compositions::default(),
            imap,
            smtp,
            attempts: Attempts::default(),
            downloads: Mutex::default(),
            failures,
            events: Mutex::new(Some(events)),
        }))
    }

    pub(crate) fn store(&self) -> &Store {
        &self.0.store
    }

    pub(crate) fn engine(&self) -> &Engine {
        &self.0.engine
    }

    /// The time of day, in Unix seconds.
    pub(crate) fn now(&self) -> i64 {
        self.0.engine.now()
    }

    pub(crate) fn bodies(&self) -> &Bodies {
        &self.0.bodies
    }

    /// Tells whoever listens to [`Self::events`] about a failure.
    pub(crate) fn report(&self, failure: Event) {
        // Fails if nobody listens.
        let _ = self.0.failures.send(failure);
    }

    pub(crate) fn pictures(&self) -> &Pictures {
        &self.0.pictures
    }

    /// For requests to servers that a message names.
    pub(crate) fn web(&self) -> &Web {
        &self.0.web
    }

    pub(crate) fn unsubscribing(&self) -> &Requests {
        &self.0.unsubscribing
    }

    pub(crate) fn compositions(&self) -> &Compositions {
        &self.0.compositions
    }

    pub fn accounts(&self) -> &Accounts {
        &self.0.accounts
    }

    pub async fn query_accounts(&self) -> Result<Vec<AccountView>> {
        let statuses = self.0.engine.statuses().borrow().clone();
        let list = self.0.store.read(accounts::list).await?;
        let view = |account: accounts::Account| {
            let status = match (account.state, statuses.get(&account.id)) {
                (AccountState::LoginRequired, _) => status(SyncState::LoginRequired, None),
                (AccountState::LoginRefused, _) => {
                    status(SyncState::LoginRequired, Some("login_refused"))
                }
                (_, None) => status(SyncState::Starting, None),
                (_, Some(Status::Syncing)) => status(SyncState::Syncing, None),
                (_, Some(Status::UpToDate)) => status(SyncState::UpToDate, None),
                (_, Some(Status::Retrying(code))) => status(SyncState::Retrying, Some(code)),
                (_, Some(Status::LoginRequired)) => status(SyncState::LoginRequired, None),
                (_, Some(Status::Failed(code))) => status(SyncState::Failed, Some(code)),
            };
            AccountView {
                id: account.id,
                email: account.email,
                display_name: account.display_name,
                provider: account.provider.as_str().to_owned(),
                status,
            }
        };
        Ok(list.into_iter().map(view).collect())
    }

    pub async fn query_folders(&self, account_id: i64) -> Result<Vec<FolderView>> {
        let (list, unread, counts) = self
            .0
            .store
            .read(move |tx| {
                let shown = folder_changes::shown(tx, account_id)?;
                let section = Mailbox::Inboxes.section(tx)?;
                let counts = shown
                    .iter()
                    .map(|shown| messages::count(tx, shown.folder.id, section, Rows::Messages))
                    .collect::<mail_store::Result<Vec<_>>>()?;
                Ok((shown, folders::unread(tx, account_id, section)?, counts))
            })
            .await?;
        let view = |(shown, messages): (Shown, u32)| {
            let folder = shown.folder;
            let delimiter = folder.delimiter.as_deref().unwrap_or_default();
            let name = shown.levels.join(delimiter);
            FolderView {
                unread: unread
                    .iter()
                    .find(|(id, _)| *id == folder.id)
                    .map_or(0, |(_, count)| *count),
                id: folder.id,
                account_id,
                path: path(shown.levels, &name),
                name,
                role: folder.role.map(role),
                selectable: folder.selectable,
                can_change: shown.can_change,
                can_contain: shown.can_contain,
                messages,
            }
        };
        Ok(list.into_iter().zip(counts).map(view).collect())
    }

    /// The messages or conversations at positions `offset` to `offset + limit`, the newest first,
    /// and how many there are. A conversation is shown as its newest message in the mailbox.
    pub async fn query_messages(
        &self,
        mailbox: Mailbox,
        conversations: bool,
        offset: u32,
        limit: u32,
    ) -> Result<MessageSlice> {
        let limit = limit.clamp(1, MAX_PAGE) as usize;
        let kind = rows(conversations);
        let (rows, total) = self
            .0
            .store
            .read(move |tx| {
                let (folders, section) = (mailbox.folders(tx)?, mailbox.section(tx)?);
                let mut total = 0;
                for &folder in &folders {
                    total += messages::count(tx, folder, section, kind)?;
                }
                let rows = messages::list(tx, &folders, section, kind, offset as usize, limit)?;
                Ok((message_rows(tx, rows)?, total))
            })
            .await?;
        Ok(MessageSlice {
            offset,
            rows,
            total,
        })
    }

    /// The IDs of the messages, or the thread IDs of the conversations, at these positions. There
    /// is no limit, so that all of them can be chosen.
    pub async fn query_message_ids(
        &self,
        mailbox: Mailbox,
        conversations: bool,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<i64>> {
        Ok(self
            .0
            .store
            .read(move |tx| {
                let folders = mailbox.folders(tx)?;
                messages::ids(
                    tx,
                    &folders,
                    mailbox.section(tx)?,
                    rows(conversations),
                    offset as usize,
                    limit as usize,
                )
            })
            .await?)
    }

    /// Those of these messages or conversations that are certainly not in the mailbox. Without a
    /// mailbox, those that are in no folder. While a folder is being fetched again, what is missing
    /// there is not certain.
    pub async fn query_missing(
        &self,
        mailbox: Option<Mailbox>,
        conversations: bool,
        ids: Vec<i64>,
    ) -> Result<Vec<i64>> {
        let find = move |tx: &Transaction<'_>| {
            let folders = mailbox.map(|mailbox| mailbox.folders(tx)).transpose()?;
            let section = mailbox.map(|mailbox| mailbox.section(tx)).transpose()?;
            messages::missing(
                tx,
                folders.as_deref(),
                section.unwrap_or(Section::Everything),
                rows(conversations),
                &ids,
            )
        };
        Ok(self.0.store.read(find).await?)
    }

    /// People whose name or address starts like `text`, without those that are
    /// recipients already. `account_id` is the one to write from.
    pub async fn query_addresses(
        &self,
        text: String,
        account_id: i64,
        excluded: Vec<String>,
    ) -> Result<Vec<Person>> {
        let now = self.now();
        let find = move |tx: &Transaction<'_>| {
            addresses::find(tx, &text, account_id, &excluded, now, MAX_CONTACTS)
        };
        let contacts = self.0.store.read(find).await?;
        let person = |contact: Contact| Person {
            name: contact.name,
            email: contact.address,
        };
        Ok(contacts.into_iter().map(person).collect())
    }

    /// Does not suggest an address until the user writes to it again.
    pub async fn action_hide_address(&self, address: String) -> Result<()> {
        let hide = move |tx: &Transaction<'_>| addresses::hide(tx, &address);
        Ok(self.0.store.write(hide).await?)
    }

    /// Messages that contain every part of `query`, the newest first. The text of messages that
    /// were never downloaded is not searched.
    pub async fn query_search(&self, query: String, account_id: Option<i64>) -> Result<Found> {
        let mut ids = self
            .0
            .store
            .read(move |tx| search::search(tx, account_id, &query, MAX_FOUND + 1))
            .await?;
        let has_more = ids.len() > MAX_FOUND;
        ids.truncate(MAX_FOUND);
        Ok(Found { ids, has_more })
    }

    /// These messages as a list shows them, in the same order, without those that are gone, and the
    /// folders that they are in. Only a page of them can be read at once. `query` is what they were
    /// found with.
    pub async fn query_rows(&self, mut ids: Vec<i64>, query: String) -> Result<Vec<MessageRow>> {
        ids.truncate(MAX_PAGE as usize);
        let terms = Terms::new(&query);
        let read = move |tx: &Transaction<'_>| {
            let mut rows = message_rows(tx, messages::rows(tx, &ids)?)?;
            let has_promotions = Preferences::read(tx)?.sort_promotions;
            for row in &mut rows {
                row.is_promotion = has_promotions && sorting::is_promotion(tx, row.id)?;
                row.folders = messages::folders(tx, row.id)?;
                row.matches = row_matches(&terms, row);
            }
            Ok(rows)
        };
        Ok(self.0.store.read(read).await?)
    }

    /// The messages in the conversation of a message, the newest first, also those in other
    /// folders.
    pub async fn query_conversation(&self, message_id: i64) -> Result<Vec<MessageRow>> {
        let read = move |tx: &Transaction<'_>| {
            let ids = threads::messages(tx, message_id)?;
            message_rows(tx, messages::rows(tx, &ids)?)
        };
        Ok(self.0.store.read(read).await?)
    }

    /// Returns the content of a message. If it was not downloaded yet, that starts in the
    /// background, and an event reports when it is done.
    pub async fn query_message(&self, message_id: i64) -> Result<Opened> {
        if let Some(draft) = self.unsent_draft(message_id).await? {
            // What it quotes can have some.
            let pictures = view::draft_pictures(draft.pictures, None);
            let page = view::page(draft.html, pictures).await?;
            return Ok(Opened::Ready {
                text: draft.text,
                recipients: draft.recipients,
                has_html: true,
                remote_pictures: if page.has_remote {
                    trust::ASK
                } else {
                    RemotePictures::None
                },
                // The window for writing shows them.
                attachments: Vec::new(),
                unsubscribe: None,
            });
        }
        if let Some(body) = self.0.bodies.open(message_id).await? {
            let unsubscribe = match body.unsubscribe {
                Some(offer) => {
                    let sender = body.sender.address.clone();
                    self.unsubscribe_view(message_id, offer, sender).await?
                }
                None => None,
            };
            let has_html = body.html.is_some();
            let page = match body.html {
                Some(html) => {
                    let pictures = view::pictures(&body.attachments, None);
                    Some(view::page(html, pictures).await?)
                }
                None => None,
            };
            // A picture that the text does not show would otherwise be nowhere.
            let is_shown = |attachment: &Attachment| {
                let id = attachment.content_id.as_ref();
                attachment.is_inline
                    && id
                        .is_some_and(|id| page.as_ref().is_some_and(|page| page.shown.contains(id)))
            };
            let remote_pictures = if page.as_ref().is_some_and(|page| page.has_remote) {
                self.remote_pictures(message_id, body.sender).await?
            } else {
                RemotePictures::None
            };
            let attachments = body
                .attachments
                .into_iter()
                .map(|attachment| AttachmentView {
                    is_inline: is_shown(&attachment),
                    is_viewable: attachment.filename.as_deref().is_some_and(is_viewable),
                    id: attachment.id,
                    filename: attachment.filename,
                    mime_type: attachment.mime_type,
                    size: attachment.size,
                });
            return Ok(Opened::Ready {
                attachments: attachments.collect(),
                text: body.text,
                has_html,
                remote_pictures,
                recipients: body.recipients,
                unsubscribe: unsubscribe.map(Box::new),
            });
        }
        if lock(&self.0.downloads).insert(message_id) {
            let this = self.clone();
            tokio::spawn(async move {
                let result = this.0.engine.download(message_id).await;
                lock(&this.0.downloads).remove(&message_id);
                // Success shows up as a change of the message.
                if let Err(error) = result {
                    let error = error.into();
                    this.report(Event::DownloadFailed { message_id, error });
                }
            });
        }
        Ok(Opened::Downloading)
    }

    /// Marks messages as read or starred, or as not. That is visible at once, and the server gets
    /// it as soon as it can be reached.
    pub async fn action_mark(&self, targets: Targets, mark: Mark, value: bool) -> Result<()> {
        let flag = mark.into();
        let ids = match targets {
            Targets::Messages { ids, .. } => ids,
            Targets::Conversations { ids, mailbox } => {
                let read = self.0.store.read(move |tx| {
                    let folders = mailbox.folders(tx)?;
                    threads::to_change(tx, &ids, &folders, flag, value)
                });
                read.await?
            }
        };
        self.0.engine.set_flag(&ids, flag, value).await
    }

    /// What marking everything in a mailbox as read would do. The answer is about the messages that
    /// are unread at this moment, and only valid until the next question.
    pub async fn query_read_all(&self, mailbox: Mailbox) -> Result<ReadAll> {
        let (id, messages) = self.0.engine.ask_read_all(mailbox).await?;
        Ok(ReadAll { id, messages })
    }

    /// Marks the messages as read that the user was asked about, but not what has arrived since.
    /// They change soon after this returns.
    pub async fn action_read_all(&self, id: i64) -> Result<()> {
        self.0.engine.read_all(id).await
    }

    /// What emptying the trash or a junk folder would do. The answer is about the messages that are
    /// there at this moment, and only valid until the next question.
    pub async fn query_empty(&self, folder: i64) -> Result<Emptying> {
        let (id, contents) = self.0.engine.ask_empty(folder).await?;
        Ok(Emptying {
            id,
            messages: u32::try_from(contents.placements.len()).unwrap_or(u32::MAX),
            kept: contents.kept,
            has_older: contents.has_older,
        })
    }

    /// Deletes the messages for good that the user was asked about, but not what has arrived since.
    /// They disappear soon after this returns.
    pub async fn action_empty(&self, id: i64) -> Result<()> {
        self.0.engine.empty(id).await
    }

    /// The messages to move, and the folders to move them out of.
    async fn resolve(&self, targets: Targets) -> Result<(Vec<i64>, Vec<i64>)> {
        let read = self.0.store.read(move |tx| match targets {
            Targets::Messages { ids, mailbox } => {
                let folders = mailbox.map(|mailbox| mailbox.folders(tx)).transpose()?;
                Ok((ids, folders.unwrap_or_default()))
            }
            Targets::Conversations { ids, mailbox } => {
                let folders = mailbox.folders(tx)?;
                Ok((threads::in_folders(tx, &ids, &folders)?, folders))
            }
        });
        Ok(read.await?)
    }

    /// Moves messages to another folder of their account. That is visible at once, and the server
    /// gets it as soon as it can be reached.
    pub async fn action_move(&self, targets: Targets, folder_id: i64) -> Result<()> {
        let (ids, within) = self.resolve(targets).await?;
        self.0.engine.move_to(&ids, &within, folder_id).await
    }

    /// Moves messages to the archive of their account.
    pub async fn action_archive(&self, targets: Targets) -> Result<()> {
        let (ids, within) = self.resolve(targets).await?;
        self.0.engine.archive(&ids, &within).await
    }

    /// Moves messages to the junk folder of their account, or those that are there to its inbox.
    pub async fn action_junk(&self, targets: Targets, is_junk: bool) -> Result<()> {
        let (ids, within) = self.resolve(targets).await?;
        self.0.engine.junk(&ids, &within, is_junk).await
    }

    /// Moves messages to the trash. If some of them would be gone for good, nothing happens until
    /// this is called with `for_good`, after the user has agreed.
    pub async fn action_delete(&self, targets: Targets, for_good: bool) -> Result<Deleted> {
        let (ids, within) = self.resolve(targets).await?;
        if !for_good {
            let (ids, within) = (ids.clone(), within.clone());
            let count = move |tx: &Transaction<'_>| moves::count_final(tx, &ids, &within);
            let messages = self.0.store.read(count).await?;
            if messages > 0 {
                return Ok(Deleted::Confirm { messages });
            }
        }
        self.0.engine.delete(&ids, &within, for_good).await?;
        Ok(Deleted::Done)
    }

    /// The changes that the server did not accept and that were not dismissed yet. An event reports
    /// new ones.
    pub async fn query_undo(&self) -> Option<Undoable> {
        self.0.engine.undoable().await
    }

    /// Undoes the action with this ID, or the last one. `None` if there is nothing to undo.
    pub async fn action_undo(&self, id: Option<i64>) -> Result<Option<UndoneView>> {
        let undone = self.0.engine.undo(id).await?;
        Ok(undone.map(|mut undone| {
            let count = u32::try_from(undone.messages.len()).unwrap_or(u32::MAX);
            undone.messages.truncate(MAX_FOUND);
            UndoneView {
                count,
                messages: undone.messages,
                left: undone.left,
            }
        }))
    }

    pub async fn query_failures(&self) -> Result<Vec<FailureView>> {
        let view = |failure: Failure| FailureView {
            id: failure.id,
            account_id: failure.account_id,
            change: match failure.change {
                Change::Flag { flag, value } => FailedChange::Mark {
                    mark: match flag {
                        Flag::Seen => Mark::Seen,
                        Flag::Flagged => Mark::Flagged,
                    },
                    value,
                },
                Change::Move { .. } | Change::Copy { .. } => FailedChange::Move,
                Change::Delete { .. } => FailedChange::Delete,
            },
            messages: failure.messages,
            code: failure.error.unwrap_or_else(|| "unknown".to_owned()),
        };
        let folder_view = |failure: FolderFailure| FailureView {
            id: failure.id,
            account_id: failure.account_id,
            change: match failure.change {
                FolderChange::Create { name, .. } => FailedChange::CreateFolder { name },
                FolderChange::Rename {
                    place: folder_changes::Place::Same,
                    name,
                } => FailedChange::RenameFolder {
                    name: failure.name,
                    new_name: name.unwrap_or_default(),
                },
                FolderChange::Rename { .. } => FailedChange::MoveFolder { name: failure.name },
                FolderChange::Delete { .. } => FailedChange::DeleteFolder { name: failure.name },
            },
            messages: 0,
            code: failure.error.unwrap_or_else(|| "unknown".to_owned()),
        };
        let read = self
            .0
            .store
            .read(|tx| Ok((operations::failures(tx)?, folder_changes::failures(tx)?)));
        let (failures, folder_failures) = read.await?;
        let mut all: Vec<_> = failures.into_iter().map(view).collect();
        all.extend(folder_failures.into_iter().map(folder_view));
        all.sort_by_key(|failure| failure.id);
        Ok(all)
    }

    /// Creates a folder in another one, or at the top, and returns its ID. That is visible at once,
    /// and the server gets it as soon as it can be reached.
    pub async fn action_create_folder(
        &self,
        account_id: i64,
        parent_id: Option<i64>,
        name: &str,
    ) -> Result<i64> {
        let engine = &self.0.engine;
        engine.create_folder(account_id, parent_id, name).await
    }

    /// Changes the last level of the name of a folder.
    pub async fn action_rename_folder(&self, folder_id: i64, name: &str) -> Result<()> {
        self.0.engine.rename_folder(folder_id, name).await
    }

    /// Where [`Self::action_move_folder`] can move a folder.
    pub async fn query_folder_destinations(&self, folder_id: i64) -> Result<FolderDestinations> {
        let ask = move |tx: &Transaction<'_>| folder_changes::destinations(tx, folder_id);
        let Destinations {
            top,
            top_folder,
            folders,
        } = self.0.store.read(ask).await??;
        Ok(FolderDestinations {
            top,
            top_folder,
            folders,
        })
    }

    /// Moves a folder with everything in it into another one, or to the top.
    pub async fn action_move_folder(&self, folder_id: i64, parent_id: Option<i64>) -> Result<()> {
        self.0.engine.relocate_folder(folder_id, parent_id).await
    }

    /// What to tell the user before a folder is deleted.
    pub async fn query_folder_deletion(&self, folder_id: i64) -> Result<FolderDeletion> {
        let ask = move |tx: &Transaction<'_>| folder_changes::deletion(tx, folder_id);
        let deletion = self.0.store.read(ask).await??;
        Ok(FolderDeletion {
            subfolders: deletion.subfolders,
            messages: match deletion.fate {
                Fate::Kept => MessageFate::Kept,
                Fate::Trash => MessageFate::Trash,
                Fate::Gone => MessageFate::Gone,
            },
        })
    }

    /// Deletes a folder with those in it. If its messages would be gone for good, this fails unless
    /// the user has agreed to that.
    pub async fn action_delete_folder(&self, folder_id: i64, for_good: bool) -> Result<()> {
        self.0.engine.delete_folder(folder_id, for_good).await
    }

    /// The roles that folders can be chosen for. Empty if the provider does not allow it, as Gmail.
    pub async fn query_folder_choices(&self, account_id: i64) -> Result<Vec<FolderChoice>> {
        let read = move |tx: &Transaction<'_>| folder_roles::assignments(tx, account_id);
        let view = |assignment: Assignment| FolderChoice {
            role: role(assignment.role),
            chosen: assignment.chosen,
            found: assignment.found,
        };
        let assignments = self.0.store.read(read).await?;
        Ok(assignments.into_iter().map(view).collect())
    }

    /// Uses a folder for a role such as the archive, or with `None` the one that is found. This is
    /// only stored on this computer.
    pub async fn action_choose_folder(
        &self,
        account_id: i64,
        role: Role,
        folder_id: Option<i64>,
    ) -> Result<()> {
        let role = role.into();
        let choose =
            move |tx: &Transaction<'_>| folder_roles::choose(tx, account_id, role, folder_id);
        Ok(self.0.store.write(choose).await??)
    }

    pub async fn action_dismiss_failure(&self, id: i64) -> Result<()> {
        let dismiss = self.0.store.write(move |tx| operations::dismiss(tx, id));
        Ok(dismiss.await?)
    }

    /// Tries a change that failed once more.
    pub async fn action_retry_failure(&self, id: i64) -> Result<()> {
        self.0.engine.retry(id).await
    }

    /// Reads an attachment of a message that is open.
    pub async fn attachment(&self, id: i64) -> Result<AttachmentFile> {
        let file = self.0.bodies.attachment(id).await?;
        file.ok_or(Error::NotDownloaded)
    }

    /// Which attachments of a message these are. This only reads the database.
    pub async fn attachment_list(&self, message_id: i64, ids: Vec<i64>) -> Result<Vec<Attachment>> {
        self.0.bodies.attachment_list(message_id, ids).await
    }

    /// Reads several attachments of a message. This can wait for the server, so nothing visible may
    /// wait for it.
    pub async fn attachments(&self, message_id: i64, ids: Vec<i64>) -> Result<Vec<AttachmentFile>> {
        let Inner { bodies, engine, .. } = &*self.0;
        if let Some(files) = bodies.attachments(message_id, ids.clone()).await? {
            return Ok(files);
        }
        engine.download(message_id).await?;
        let files = bodies.attachments(message_id, ids).await?;
        files.ok_or(Error::NotDownloaded)
    }

    /// How to add an account with this address. This asks no server.
    pub fn query_account_setup(&self, email: &str) -> Result<AccountSetup> {
        setup::account_setup(email)
    }

    /// Adds an account after its servers accepted the password, and returns its ID.
    pub async fn action_add_password_account(&self, input: PasswordInput) -> Result<i64> {
        let Inner {
            accounts,
            imap,
            smtp,
            attempts,
            ..
        } = &*self.0;
        let add = setup::add_password_account(accounts, imap, smtp, input);
        Ok(attempts.run(add).await?.id)
    }

    /// Adds the account that the user logs in to in the browser, and returns its ID. `email` only
    /// preselects one there. `open` has to open the address it gets, which must not be logged. The
    /// servers are not checked first, because the user could not change them.
    pub async fn action_add_oauth_account(
        &self,
        provider: OAuthProvider,
        email: Option<&str>,
        open: impl AsyncFnOnce(String) -> Result<()>,
    ) -> Result<i64> {
        let accounts = &self.0.accounts;
        let add = async {
            let login = accounts.start_login(provider.into(), email).await?;
            open(login.url().to_owned()).await?;
            accounts.add_oauth(login, None).await
        };
        Ok(self.0.attempts.run(add).await?.id)
    }

    pub async fn query_account_settings(&self, account_id: i64) -> Result<AccountSettings> {
        setup::account_settings(&self.0.accounts, account_id).await
    }

    /// Changes an account with a password after its servers accepted the login, and connects it
    /// again.
    pub async fn action_change_password_account(
        &self,
        account_id: i64,
        input: PasswordChange,
    ) -> Result<()> {
        let Inner {
            accounts,
            imap,
            smtp,
            attempts,
            engine,
            ..
        } = &*self.0;
        let change = setup::change_password_account(accounts, imap, smtp, account_id, input);
        attempts.run(change).await?;
        engine.reconnect_account(account_id);
        Ok(())
    }

    /// Changes the name that recipients see, for any account. This asks no server.
    pub async fn action_rename_account(&self, account_id: i64, name: Option<String>) -> Result<()> {
        let name = setup::trimmed(name);
        self.0.accounts.rename(account_id, name).await
    }

    /// Lets the user log in to the same account again in the browser. `open` is as in
    /// [`Api::action_add_oauth_account`].
    pub async fn action_reauthorize(
        &self,
        account_id: i64,
        open: impl AsyncFnOnce(String) -> Result<()>,
    ) -> Result<()> {
        let accounts = &self.0.accounts;
        let reauthorize = async {
            let account = accounts.get(account_id).await?;
            let login = accounts.start_login(account.provider, Some(account.login_name()));
            let login = login.await?;
            open(login.url().to_owned()).await?;
            accounts.reauthorize(account_id, login).await
        };
        self.0.attempts.run(reauthorize).await?;
        self.0.engine.reconnect_account(account_id);
        Ok(())
    }

    /// Deletes the local data of an account. Nothing changes on the server.
    pub async fn action_remove_account(&self, account_id: i64) -> Result<()> {
        let open = move |tx: &Transaction<'_>| drafts::has_open(tx, account_id);
        if self.0.store.read(open).await? {
            return Err(Error::DraftOpen);
        }
        let in_use = move |tx: &Transaction<'_>| outbox::is_in_use(tx, account_id);
        if self.0.store.read(in_use).await? {
            return Err(Error::OutboxInUse);
        }
        self.0.accounts.remove(account_id).await?;
        // The engine does this as well, but then nobody could tell when it is done.
        if let Err(error) = self.0.bodies.clean().await {
            warn!(%error, "cannot delete the files of an account yet");
        }
        Ok(())
    }

    /// Ends adding an account or changing its login, which then fails with [`Error::Cancelled`].
    pub fn action_cancel_attempt(&self) {
        self.0.attempts.cancel();
    }

    /// Checks all folders of an account immediately.
    pub fn action_sync_now(&self, account_id: i64) {
        self.0.engine.sync_now(account_id);
    }

    /// Connections may be dead after the network changed.
    pub fn reconnect(&self) {
        self.0.engine.reconnect();
    }

    /// Calls `send` with every event until the returned task is aborted. Changes are collected for
    /// a short while, so that a sync does not cause an event per message. Only the first call gets
    /// failures.
    pub fn events(&self, send: impl Fn(Event) + Send + 'static) -> tokio::task::JoinHandle<()> {
        let changes = self.0.store.subscribe();
        let mut statuses = self.0.engine.statuses();
        let mut failures = lock(&self.0.events).take();
        tokio::spawn(async move {
            loop {
                let mut collected = Changes::default();
                // The status is part of the account.
                let mut add_statuses = |statuses: &mut tokio::sync::watch::Receiver<_>| {
                    let current: &crate::Statuses = &statuses.borrow_and_update();
                    collected.accounts.extend(current.keys());
                };
                tokio::select! {
                    changed = changes.next() => collected.merge(changed),
                    Ok(()) = statuses.changed() => add_statuses(&mut statuses),
                    Some(failure) = recv(&mut failures) => {
                        send(failure);
                        continue;
                    }
                }
                tokio::time::sleep(EVENT_DELAY).await;
                if statuses.has_changed().unwrap_or(false) {
                    let current = statuses.borrow_and_update();
                    collected.accounts.extend(current.keys());
                }
                if let Ok(more) = tokio::time::timeout(Duration::ZERO, changes.next()).await {
                    collected.merge(more);
                }
                send(changed(collected));
            }
        })
    }

    /// Ends all account tasks. The local data can still be read and changed.
    pub async fn stop(&self) {
        self.0.engine.stop().await;
    }

    /// Ends all account tasks and closes the database. Everything fails after that.
    pub async fn close(&self) {
        self.stop().await;
        let store = Arc::clone(&self.0.store);
        // An error would mean that it has panicked, and then nothing can be done.
        let _ = tokio::task::spawn_blocking(move || store.close()).await;
    }
}

async fn recv<T>(receiver: &mut Option<mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

fn changed(changes: Changes) -> Event {
    let list = |ids: BTreeSet<i64>| ids.into_iter().collect::<Vec<_>>();
    Event::Changed {
        accounts: list(changes.accounts),
        folders: list(changes.folders),
        messages: (changes.messages.len() <= MAX_REPORTED).then(|| list(changes.messages)),
    }
}

/// Drops empty levels of a folder name, as in `a//b` or with a trailing delimiter.
fn path(mut levels: Vec<String>, name: &str) -> Vec<String> {
    levels.retain(|level| !level.is_empty());
    if levels.is_empty() {
        levels.push(name.to_owned());
    }
    levels
}

fn status(state: SyncState, code: Option<&str>) -> AccountStatus {
    AccountStatus {
        state,
        code: code.map(str::to_owned),
    }
}

fn role(role: FolderRole) -> Role {
    match role {
        FolderRole::Inbox => Role::Inbox,
        FolderRole::All => Role::All,
        FolderRole::Archive => Role::Archive,
        FolderRole::Drafts => Role::Drafts,
        FolderRole::Flagged => Role::Flagged,
        FolderRole::Junk => Role::Junk,
        FolderRole::Sent => Role::Sent,
        FolderRole::Trash => Role::Trash,
    }
}

impl From<Role> for FolderRole {
    fn from(role: Role) -> Self {
        match role {
            Role::Inbox => Self::Inbox,
            Role::All => Self::All,
            Role::Archive => Self::Archive,
            Role::Drafts => Self::Drafts,
            Role::Flagged => Self::Flagged,
            Role::Junk => Self::Junk,
            Role::Sent => Self::Sent,
            Role::Trash => Self::Trash,
        }
    }
}

pub(crate) fn rows(conversations: bool) -> Rows {
    if conversations {
        Rows::Conversations
    } else {
        Rows::Messages
    }
}

fn message_rows(tx: &Transaction<'_>, rows: Vec<Listed>) -> mail_store::Result<Vec<MessageRow>> {
    let ids: Vec<_> = rows.iter().map(|row| row.message_id).collect();
    let drafts = drafts::editable(tx, &ids)?;
    let mut own = HashSet::new();
    for account in accounts::list(tx)? {
        own.insert((account.id, key(&account.email)));
        own.insert((account.id, key(account.login_name())));
    }
    let row = |row: Listed| {
        let is_draft = drafts.contains(&row.message_id);
        message_row(row, is_draft, &own)
    };
    Ok(rows.into_iter().map(row).collect())
}

/// How many recipients a row names.
const NAMED: usize = 3;

/// `own` has the addresses of each account, from [`key`].
fn message_row(row: Listed, draft: bool, own: &HashSet<(i64, String)>) -> MessageRow {
    let people = |json: Option<String>| -> Vec<Person> {
        json.and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    };
    let first = |mut list: Vec<Person>| {
        let count = u32::try_from(list.len()).unwrap_or(u32::MAX);
        list.truncate(NAMED);
        (list, count)
    };
    let from = people(row.from_json);
    let is_own = |person: &Person| own.contains(&(row.account_id, key(&person.email)));
    let is_outgoing = match row.place {
        Place::Inbox => false,
        Place::Written => true,
        Place::Junk | Place::Other => draft || from.iter().any(is_own),
    };
    let (to, to_count) = first(people(row.to_json));
    let (cc, cc_count) = first(people(row.cc_json));
    MessageRow {
        id: row.message_id,
        account_id: row.account_id,
        thread_id: row.thread_id,
        thread_size: row.thread_size,
        received_at: row.received_at,
        subject: row.subject,
        from,
        to,
        to_count,
        cc,
        cc_count,
        is_outgoing,
        is_junk: row.place == Place::Junk,
        preview: row.preview,
        has_attachments: row.has_attachments,
        seen: row.flags.seen,
        flagged: row.flags.flagged,
        answered: row.flags.answered,
        draft,
        folders: Vec::new(),
        is_promotion: false,
        matches: None,
    }
}

/// How much of a text can be marked, which is more than a row has room for.
const MARKED_CHARS: usize = 1000;

/// The most places that are marked in a message.
const MAX_MATCHES: usize = 1000;

/// Where these texts have what `query` searches for, each with the number of its text and counted
/// like in JavaScript. Words that begin in one text and end in the next are not found.
pub fn text_matches(query: &str, texts: &[String]) -> Vec<[u32; 3]> {
    let terms = Terms::new(query);
    let places = (0..).zip(texts).flat_map(|(index, text)| {
        let mut places = terms.find(text);
        places.truncate(MAX_MATCHES);
        let places = search::utf16_places(text, &places).into_iter();
        places.map(move |[from, to]| [index, from, to])
    });
    places.take(MAX_MATCHES).collect()
}

fn row_matches(terms: &Terms, row: &MessageRow) -> Option<RowMatches> {
    let find = |text: &str| {
        let end = text.char_indices().nth(MARKED_CHARS);
        let text = end.map_or(text, |(end, _)| &text[..end]);
        search::utf16_places(text, &terms.find(text))
    };
    let person = |person: &Person| PersonMatches {
        name: person.name.as_deref().map(find).unwrap_or_default(),
        email: find(&person.email),
    };
    let people = |list: &[Person]| -> Vec<_> { list.iter().take(NAMED).map(person).collect() };
    let matches = RowMatches {
        subject: row.subject.as_deref().map(find).unwrap_or_default(),
        preview: row.preview.as_deref().map(find).unwrap_or_default(),
        from: people(&row.from),
        to: people(&row.to),
        cc: people(&row.cc),
    };
    let RowMatches { from, to, cc, .. } = &matches;
    let has_people = [from, to, cc]
        .into_iter()
        .flatten()
        .any(|person| *person != PersonMatches::default());
    (has_people || !matches.subject.is_empty() || !matches.preview.is_empty()).then_some(matches)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use mail_store::search::Terms;

    use super::{
        MARKED_CHARS, MAX_MATCHES, MessageRow, Person, RowMatches, path, row_matches, text_matches,
    };

    fn person(name: Option<&str>, email: &str) -> Person {
        Person {
            name: name.map(str::to_owned),
            email: email.to_owned(),
        }
    }

    fn row(subject: Option<&str>) -> MessageRow {
        MessageRow {
            id: 1,
            account_id: 1,
            thread_id: 1,
            thread_size: 1,
            received_at: 0,
            subject: subject.map(str::to_owned),
            from: vec![person(Some("Ada 👍 王小明"), "ada@example.com")],
            to: Vec::new(),
            to_count: 0,
            cc: Vec::new(),
            cc_count: 0,
            is_outgoing: false,
            is_junk: false,
            preview: None,
            has_attachments: None,
            seen: true,
            flagged: false,
            answered: false,
            draft: false,
            folders: Vec::new(),
            is_promotion: false,
            matches: None,
        }
    }

    fn matches(query: &str, row: &MessageRow) -> Option<RowMatches> {
        row_matches(&Terms::new(query), row)
    }

    #[test]
    fn matches_are_told_apart_by_where_they_are() {
        let found = matches("ada 小明", &row(None)).unwrap();
        assert_eq!(found.from[0].name, [[0, 3], [8, 10]]);
        assert_eq!(found.from[0].email, [[0, 3]]);
        assert!(found.subject.is_empty() && found.preview.is_empty());

        let found = matches("example", &row(Some(" An example"))).unwrap();
        assert_eq!(found.subject, [[4, 11]]);
        assert!(found.from[0].name.is_empty());
        assert_eq!(found.from[0].email, [[4, 11]]);

        // Only in the text of the message, or no search at all.
        assert_eq!(matches("other", &row(Some("Subject"))), None);
        assert_eq!(matches("", &row(Some("Subject"))), None);
    }

    /// The sender decides how long a subject is.
    #[test]
    fn only_the_beginning_of_a_long_text_is_marked() {
        let found = matches("a", &row(Some(&"a ".repeat(100_000)))).unwrap();
        assert_eq!(found.subject.len(), MARKED_CHARS / 2);
    }

    #[test]
    fn places_in_texts_have_the_number_of_the_text() {
        let texts = ["😀 Harbour", "har", "bour", "", "the HARBOUR, 港口"].map(str::to_owned);
        assert_eq!(
            text_matches("harbour 港口", &texts),
            [[0, 3, 10], [4, 4, 11], [4, 13, 15]]
        );
        assert!(text_matches("", &texts).is_empty());
        let many = vec!["a ".repeat(300); 10];
        let found = text_matches("a", &many);
        assert_eq!(found.len(), MAX_MATCHES);
        assert_eq!(found.last(), Some(&[3, 198, 199]));
    }

    #[test]
    fn empty_levels_are_not_shown() {
        for (levels, expected) in [
            (&["Work", "2026"][..], &["Work", "2026"][..]),
            (&["a", "", "b", ""], &["a", "b"]),
            (&["", ""], &["/"]),
        ] {
            let levels = levels.iter().map(|&level| level.to_owned()).collect();
            assert_eq!(path(levels, "/"), expected);
        }
    }
}
