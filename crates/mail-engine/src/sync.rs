//! Keeps the local copy of an account the same as the server.
//!
//! Every batch is saved together with the cursor that covers it. A run can therefore end anywhere,
//! and the next one continues from there.

mod drafts;
mod outbox;

use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    marker, mem,
    sync::Arc,
    time::{Duration, SystemTime},
};

use mail_proto::{
    ErrorKind,
    imap::{
        self, Connection, Connector, Copied, ImapError, ImapSession, Item, Selected, UidSet,
        decode_folder_name, encode_folder_name,
    },
    smtp::SmtpConnector,
};
use mail_render::{BULK_HEADERS, parse_headers};
use mail_store::{
    Store, Transaction, addresses,
    drafts::{self as stored_drafts, Pace},
    emptying::{self, Contents, Refusal},
    folder_changes::{self, FolderChange, Moved, Renamed},
    folders::{self, Folder, FolderRole, NewFolder},
    messages::{self, Flags, NewMessage, Traits},
    moves::{self, Origin, Outcome, Undone},
    operations::{self, Batch, Change, Flag, Next},
    read_all::{self, Unread},
};
use serde::Serialize;
use tokio::time::{Instant, timeout};
use tracing::{debug, info, warn};

use crate::{Accounts, Error, Result, WallClock, accounts::unix_seconds, api::Mailbox, roles};

/// How many messages are fetched and saved at once. This is also how many recent messages every
/// folder gets before older ones follow.
const BATCH: usize = 500;
/// GMX fails with larger requests for the structure of messages.
const STRUCTURE_BATCH: usize = 50;
/// How many batches of messages are covered by one request that only asks which of them exist.
const BATCHES_PER_SEARCH: usize = 20;
/// How often folders are compared completely. In between, some changes can go unnoticed: flags of
/// old messages without CONDSTORE, and deletions while the history is incomplete.
const RECONCILE_INTERVAL: Duration = Duration::from_hours(6);
/// How many messages are deleted at once, so that other writes do not have to wait long.
const ORPHAN_BATCH: usize = 1000;
/// How often one run connects again because of answers that cannot be parsed. Finding such a
/// message takes a few attempts, but providers may take too many logins for an attack.
const MAX_RECONNECTS: usize = 50;
/// After this much time, a connection is checked before it is used again.
const CHECK_AFTER: Duration = Duration::from_secs(60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest pause before a change is sent again.
const MAX_CHANGE_PAUSE: Duration = Duration::from_mins(5);
/// How often a change is sent before it is given up, if the server never refuses it. Only attempts
/// that reached the server count. With the pauses, this takes about an hour.
const MAX_CHANGE_ATTEMPTS: u32 = 20;
/// How often a folder is emptied before it is deleted, because new messages keep arriving.
const MAX_EMPTYING: usize = 5;
/// Names of folders are only sent if the list of them is not older than this. After a rename by
/// somebody else, an old name could bring the folder back: Gmail creates the label even when it
/// refuses the command.
const LIST_LIFETIME: Duration = Duration::from_secs(10);
/// Every upload of a draft is a new message, and some mail programs announce those. So it waits
/// until the user pauses, but not forever.
const DRAFT_QUIET: Duration = Duration::from_secs(30);
const DRAFT_LONGEST: Duration = Duration::from_mins(5);
/// Drafts whose files have more bytes than this are only uploaded after their window was closed,
/// because a slow upload blocks everything else of the account.
const LARGE_DRAFT: i64 = 3 * 1024 * 1024;
/// The first pause after an outgoing server has asked to try again later. Many want unknown senders
/// to wait for minutes.
const SEND_PAUSE: Duration = Duration::from_mins(1);
/// How long a server gets to save the copy of a sent message, before it is done here.
const COPY_PAUSE: Duration = Duration::from_secs(10);
/// How many messages of a folder are compared to find out whether it is the same under a new name.
const COMPARED: usize = 20;
/// In how many older messages the people are counted at once.
const PEOPLE_BATCH: u32 = 500;

/// Returns whether something more urgent is waiting.
pub(crate) type Interrupt<'a> = dyn Fn() -> bool + Send + marker::Sync + 'a;

/// What every message needs, together with [`Item::Headers`], for the list, search and threads.
const ESSENTIALS: [Item; 3] = [Item::Flags, Item::ReceivedAt, Item::Size];

#[derive(Clone)]
pub struct Sync {
    store: Arc<Store>,
    accounts: Accounts,
    connector: Connector,
    batch: usize,
    reconcile_interval: Duration,
    change_pause: Duration,
    list_lifetime: Duration,
    /// How long a draft in a window is left alone after the last change, and after the first one if
    /// the user does not stop writing.
    draft_quiet: Duration,
    draft_longest: Duration,
    outgoing: SmtpConnector,
    send_pause: Duration,
    copy_pause: Duration,
    clock: WallClock,
}

impl Sync {
    pub(crate) fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub(crate) fn outgoing_connector(&self) -> &SmtpConnector {
        &self.outgoing
    }

    pub(crate) fn first_send_pause(&self) -> Duration {
        self.send_pause
    }

    pub(crate) fn connector(&self) -> &Connector {
        &self.connector
    }

    pub fn new(store: Arc<Store>, accounts: Accounts, connector: Connector) -> Self {
        Self {
            store,
            accounts,
            connector,
            batch: BATCH,
            reconcile_interval: RECONCILE_INTERVAL,
            change_pause: Duration::from_secs(1),
            list_lifetime: LIST_LIFETIME,
            draft_quiet: DRAFT_QUIET,
            draft_longest: DRAFT_LONGEST,
            outgoing: SmtpConnector::new(),
            send_pause: SEND_PAUSE,
            copy_pause: COPY_PAUSE,
            clock: WallClock::default(),
        }
    }

    /// Changes how many messages are saved at once, for tests.
    #[must_use]
    pub fn batch_size(mut self, batch: usize) -> Self {
        self.batch = batch.max(1);
        self
    }

    /// Changes how often folders are compared completely, for tests.
    #[must_use]
    pub fn reconcile_interval(mut self, interval: Duration) -> Self {
        self.reconcile_interval = interval;
        self
    }

    /// Changes the pause before a local change is sent for the second time, for tests. It doubles
    /// with every further attempt.
    #[must_use]
    pub fn change_pause(mut self, pause: Duration) -> Self {
        self.change_pause = pause;
        self
    }

    /// Changes how old the list of folders can be when a name from it is sent, for tests. Not zero,
    /// because it has to be used at least once.
    #[must_use]
    pub fn list_lifetime(mut self, lifetime: Duration) -> Self {
        self.list_lifetime = lifetime;
        self
    }

    /// Changes when a draft that a window shows is uploaded, for tests: this long after the last
    /// change, or after the first one.
    #[must_use]
    pub fn draft_pace(mut self, quiet: Duration, longest: Duration) -> Self {
        self.draft_quiet = quiet;
        self.draft_longest = longest;
        self
    }

    /// Uses this for sending messages. The default is one that trusts what the system trusts.
    #[must_use]
    pub fn outgoing(mut self, connector: SmtpConnector) -> Self {
        self.outgoing = connector;
        self
    }

    /// Changes the first pause after a server has asked to send a message later, and how long a
    /// server has time to save its copy, for tests.
    #[must_use]
    pub fn send_pace(mut self, pause: Duration, copy: Duration) -> Self {
        self.send_pause = pause;
        self.copy_pause = copy;
        self
    }

    /// Uses another time of day, for tests.
    #[must_use]
    pub fn clock(mut self, clock: WallClock) -> Self {
        self.clock = clock;
        self
    }

    pub(crate) fn wall_clock(&self) -> &WallClock {
        &self.clock
    }

    pub(crate) fn pace(&self) -> Pace {
        let seconds = |duration: Duration| duration.as_secs().cast_signed();
        Pace {
            quiet: seconds(self.draft_quiet),
            longest: seconds(self.draft_longest),
            max_pause: seconds(MAX_CHANGE_PAUSE.max(drafts::REFUSED_PAUSE)),
            large: LARGE_DRAFT,
        }
    }

    /// Changes a flag of messages in the database, and queues that for the server. Returns the
    /// accounts that have something to send.
    pub(crate) async fn set_flag(
        &self,
        messages: Vec<i64>,
        flag: Flag,
        value: bool,
    ) -> Result<BTreeSet<i64>> {
        let now = self.clock.now();
        let write = self
            .store
            .write(move |tx| operations::set_flag(tx, &messages, flag, value, now));
        Ok(write.await?)
    }

    /// Finds the unread messages in some folders.
    pub(crate) async fn unread(&self, mailbox: Mailbox) -> Result<Unread> {
        let find = move |tx: &Transaction<'_>| {
            read_all::unread(tx, &mailbox.folders(tx)?, mailbox.section(tx)?)
        };
        Ok(self.store.read(find).await?)
    }

    /// Saves which unread messages of the mailbox are to be marked as read. [`Self::read_more`]
    /// does it.
    pub(crate) async fn plan_reading(&self, mailbox: Mailbox, messages: Vec<i64>) -> Result<()> {
        let unread: HashSet<_> = self.unread(mailbox).await?.messages.into_iter().collect();
        let plan = self.store.write(move |tx| {
            let mut messages = messages;
            messages.retain(|id| unread.contains(id));
            read_all::plan(tx, &messages)
        });
        Ok(plan.await?)
    }

    /// Marks some of the messages that are to be marked as read. Returns the accounts that have
    /// something to send, or `None` if there are no more.
    pub(crate) async fn read_more(&self) -> Result<Option<BTreeSet<i64>>> {
        let now = self.clock.now();
        let step = self.store.write(move |tx| read_all::step(tx, now));
        Ok(step.await?)
    }

    /// Finds what is in the trash or a junk folder.
    pub(crate) async fn contents(&self, folder_id: i64) -> Result<Contents> {
        let find = move |tx: &Transaction<'_>| emptying::contents(tx, folder_id);
        self.store
            .read(find)
            .await?
            .map_err(|refusal| match refusal {
                Refusal::NotABin => Error::FolderUnavailable,
                Refusal::NoTrash => Error::NoTrash,
            })
    }

    /// Saves that this is to be deleted for good. [`Self::empty_more`] does it.
    pub(crate) async fn plan_emptying(&self, contents: Contents) -> Result<()> {
        let plan = move |tx: &Transaction<'_>| emptying::plan(tx, &contents);
        if self.store.write(plan).await? {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }

    /// Deletes some of the messages that are to be deleted for good. Returns the accounts that have
    /// something to send, or `None` if there are no more.
    pub(crate) async fn empty_more(&self) -> Result<Option<BTreeSet<i64>>> {
        let now = self.clock.now();
        let step = self.store.write(move |tx| emptying::step(tx, now));
        Ok(step.await?)
    }

    /// Moves messages in the database, and queues that for the server.
    pub(crate) async fn relocate(
        &self,
        messages: Vec<i64>,
        within: Vec<i64>,
        way: Way,
    ) -> Result<Outcome> {
        let now = self.clock.now();
        let write = self.store.write(move |tx| match way {
            Way::To(folder) => moves::move_to(tx, &messages, &within, folder, now),
            Way::Archive => moves::archive(tx, &messages, &within, now),
            Way::Junk { is_junk } => moves::junk(tx, &messages, &within, is_junk, now),
            Way::Delete { for_good } => moves::delete(tx, &messages, &within, for_good, now),
        });
        Ok(write.await?)
    }

    /// Counts the people in some of the messages that were not counted yet. Returns whether there
    /// are more.
    pub(crate) async fn count_people(&self) -> Result<bool> {
        let count = self.store.write(|tx| addresses::catch_up(tx, PEOPLE_BATCH));
        Ok(count.await?)
    }

    /// Undoes what [`Self::relocate`] has done.
    pub(crate) async fn undo(&self, origins: Vec<Origin>) -> Result<Undone> {
        let now = self.clock.now();
        let write = self.store.write(move |tx| moves::undo(tx, &origins, now));
        Ok(write.await?)
    }

    /// Creates a folder in the database, and queues that for the server. Returns its ID.
    pub(crate) async fn create_folder(
        &self,
        account_id: i64,
        parent: Option<i64>,
        name: String,
    ) -> Result<i64> {
        let now = self.clock.now();
        let create =
            move |tx: &Transaction<'_>| folder_changes::create(tx, account_id, parent, &name, now);
        Ok(self.store.write(create).await??)
    }

    /// Renames a folder. Returns its account.
    pub(crate) async fn rename_folder(&self, id: i64, name: String) -> Result<i64> {
        let now = self.clock.now();
        let rename = move |tx: &Transaction<'_>| folder_changes::rename(tx, id, &name, now);
        Ok(self.store.write(rename).await??)
    }

    /// Moves a folder into another one, or to the top. Returns its account.
    pub(crate) async fn relocate_folder(&self, id: i64, parent: Option<i64>) -> Result<i64> {
        let now = self.clock.now();
        let relocate = move |tx: &Transaction<'_>| folder_changes::relocate(tx, id, parent, now);
        Ok(self.store.write(relocate).await??)
    }

    /// Deletes a folder. Returns its account.
    pub(crate) async fn delete_folder(&self, id: i64, for_good: bool) -> Result<i64> {
        let now = self.clock.now();
        let delete = move |tx: &Transaction<'_>| folder_changes::delete(tx, id, for_good, now);
        Ok(self.store.write(delete).await??)
    }

    /// Queues a change that failed once more, like [`Self::set_flag`].
    pub(crate) async fn retry(&self, id: i64) -> Result<BTreeSet<i64>> {
        let now = self.clock.now();
        let write = self.store.write(move |tx| {
            Ok(match folder_changes::retry(tx, id, now)? {
                Some(result) => result.map(|account_id| BTreeSet::from([account_id])),
                None => Ok(operations::retry(tx, id, now)?),
            })
        });
        Ok(write.await??)
    }

    /// Sends local changes, updates the list of folders, fetches new messages, applies what changed
    /// on the server, and then completes the history. Folders that the server refuses to open or
    /// read are skipped. Returns their IDs. Only one run at a time makes sense for an account.
    pub async fn run(&self, account_id: i64) -> Result<Vec<i64>> {
        let mut run = Run::new(self, account_id);
        while matches!(run.push().await?, Pushed::Done | Pushed::CanWait) {}
        run.start_pass().await?;
        // Changes of messages that had to be found again can be sent in between, and can leave
        // folders to check.
        while run.push().await? == Pushed::Done || run.step(&|| false).await? == Step::Done {}
        info!(
            account = account_id,
            skipped = run.skipped.len(),
            "sync finished"
        );
        if let Some(connection) = run.connection {
            // Everything is saved, so it does not matter if this fails.
            let _ = connection.logout().await;
        }
        Ok(run.skipped)
    }

    pub(crate) async fn connect(&self, account_id: i64) -> Result<Connection> {
        self.accounts.connect(account_id, &self.connector).await
    }
}

/// How messages leave their folder.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Way {
    To(i64),
    Archive,
    /// To the junk folder, or from there to the inbox.
    Junk {
        is_junk: bool,
    },
    /// To the trash, or for good if they are there already and the user has confirmed that.
    Delete {
        for_good: bool,
    },
}

/// One folder that cannot be read must not keep the others from being synced. Returns `None` for
/// it.
fn unless_refused<T>(result: Result<T>, folder: &Folder) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Imap(error @ (ImapError::Refused(_) | ImapError::InvalidInput)))
            if error.kind() == ErrorKind::Permanent =>
        {
            warn!(folder = folder.id, %error, "skipping a folder");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Sync of one account in steps, so that something more urgent can come in between. After an error
/// or a dropped future, start over with a new one. Nothing that was saved is lost.
pub(crate) struct Run<'a> {
    sync: &'a Sync,
    account_id: i64,
    connection: Option<Connection>,
    last_used: Instant,
    /// When the folders were listed, unless that was with an earlier connection.
    listed_at: Option<Instant>,
    reconnects: usize,
    inbox: Option<Folder>,
    /// The folders that have to be brought up to date, and then those with a missing history.
    recent: VecDeque<Folder>,
    history: VecDeque<Folder>,
    /// The folders that the server refused in this pass.
    skipped: Vec<i64>,
    /// Whether all folders have been checked without anything in between.
    can_remove_orphans: bool,
    /// Whether a draft was uploaded, which can leave something to do in its former account.
    has_uploaded: bool,
    /// Accounts that have something to send after a message was found.
    others: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Done,
    NothingLeft,
}

/// What [`Run::push`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pushed {
    /// There may be more.
    Done,
    /// There is more, but everything else may come first.
    CanWait,
    /// The next change has to wait until this time, in Unix seconds.
    Later(i64),
    /// Nothing can be sent. Changes of messages that are in no folder at the moment may be left.
    Nothing,
}

impl Pushed {
    /// The more urgent one.
    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Done, _) | (_, Self::Done) => Self::Done,
            (Self::CanWait, _) | (_, Self::CanWait) => Self::CanWait,
            (Self::Later(a), Self::Later(b)) => Self::Later(a.min(b)),
            (Self::Later(time), Self::Nothing) | (Self::Nothing, Self::Later(time)) => {
                Self::Later(time)
            }
            (Self::Nothing, Self::Nothing) => Self::Nothing,
        }
    }
}

/// Servers close idle connections. That is normal, and should not look like a problem.
pub(crate) async fn drop_dead(connection: &mut Option<Connection>, last_used: Instant) {
    if last_used.elapsed() < CHECK_AFTER {
        return;
    }
    if let Some(open) = connection
        && !matches!(timeout(CHECK_TIMEOUT, open.noop()).await, Ok(Ok(())))
    {
        *connection = None;
    }
}

/// A folder while it is open on the server.
struct Open {
    folder: Folder,
    selected: Selected,
}

/// How a saved batch moves the cursors.
#[derive(Clone, Copy)]
enum Cursor {
    Start {
        low: u32,
        high: u32,
        modseq: Option<u64>,
    },
    Down(u32),
    Up(u32),
    /// The messages are in the range that was already processed.
    Keep,
}

impl<'a> Run<'a> {
    pub(crate) fn new(sync: &'a Sync, account_id: i64) -> Self {
        Self {
            sync,
            account_id,
            connection: None,
            last_used: Instant::now(),
            listed_at: None,
            reconnects: 0,
            inbox: None,
            recent: VecDeque::new(),
            history: VecDeque::new(),
            skipped: Vec::new(),
            can_remove_orphans: false,
            has_uploaded: false,
            others: Vec::new(),
        }
    }

    /// Returns the other accounts that have something to send because of what was sent here since
    /// the last call.
    pub(crate) async fn others_to_push(&mut self) -> Result<Vec<i64>> {
        let mut accounts = mem::take(&mut self.others);
        if mem::take(&mut self.has_uploaded) {
            accounts.extend(self.sync.store.read(stored_drafts::left_behind).await?);
        }
        accounts.retain(|id| *id != self.account_id);
        Ok(accounts)
    }

    /// Whether the server can report changes. Only known after [`Self::start_pass`].
    pub(crate) fn can_idle(&self) -> bool {
        let connection = self.connection.as_ref();
        connection.is_some_and(|connection| connection.capabilities().has("IDLE"))
    }

    /// Updates the list of folders. The following steps check all of them.
    pub(crate) async fn start_pass(&mut self) -> Result<()> {
        drop_dead(&mut self.connection, self.last_used).await;
        self.reconnects = 0;
        let folders = self.update_folders().await?;
        let is_inbox = |folder: &&Folder| folder.role == Some(FolderRole::Inbox);
        self.inbox = folders.iter().find(is_inbox).cloned();
        self.recent = folders.into();
        self.history.clear();
        self.skipped.clear();
        self.can_remove_orphans = true;
        self.last_used = Instant::now();
        Ok(())
    }

    /// Brings only the inbox up to date.
    pub(crate) async fn check_inbox(&mut self) -> Result<()> {
        let Some(inbox) = self.inbox.clone() else {
            return Ok(());
        };
        drop_dead(&mut self.connection, self.last_used).await;
        // A message that just left the inbox may be in a folder that was already checked.
        self.can_remove_orphans = false;
        self.check(inbox).await
    }

    /// Does the most important thing that is left. A history is continued by a later step as soon
    /// as `is_interrupted` returns `true`, but every step makes some progress.
    pub(crate) async fn step(&mut self, is_interrupted: &Interrupt<'_>) -> Result<Step> {
        // All folders become usable first, because the history can take hours.
        if let Some(folder) = self.recent.pop_front() {
            self.check(folder).await?;
        } else if let Some(folder) = self.history.pop_front() {
            let result = self.history(&folder, is_interrupted).await;
            match unless_refused(result, &folder)? {
                Some(true) => self.tidy(&folder).await?,
                Some(false) => self.history.push_front(folder),
                None => self.skipped.push(folder.id),
            }
        } else if self.can_remove_orphans {
            // Only here is it certain that a message which left one folder is not in another.
            self.remove_orphans().await?;
            self.can_remove_orphans = false;
        } else {
            return Ok(Step::NothingLeft);
        }
        self.last_used = Instant::now();
        Ok(Step::Done)
    }

    /// Sends some of the oldest local changes to the server. Problems with a change are handled
    /// here, so that they cannot keep the account from being synced. An error means that something
    /// is wrong with the connection or the login.
    pub(crate) async fn push(&mut self) -> Result<Pushed> {
        // Drafts and the outbox are independent of the other changes: changes of a draft wait until
        // the server has it, and a draft with changes cannot be moved.
        let mut result = self.push_change().await?;
        if result != Pushed::Done {
            result = result.or(self.push_outbox().await?);
        }
        if result != Pushed::Done {
            result = result.or(self.push_draft().await?);
        }
        Ok(result)
    }

    async fn push_change(&mut self) -> Result<Pushed> {
        let store = &self.sync.store;
        let account_id = self.account_id;
        // This is called often, and reading does not wait for other writes.
        if !store
            .read(move |tx| operations::is_waiting(tx, account_id))
            .await?
        {
            return Ok(Pushed::Nothing);
        }
        let now = self.sync.clock.now();
        let max_pause = MAX_CHANGE_PAUSE.as_secs().cast_signed();
        let next = store.write(move |tx| operations::next(tx, account_id, now, max_pause));
        let next = next.await?;
        let can_wait = matches!(&next, Next::Now { can_wait: true, .. });
        let pushed = self.push_next(next).await?;
        Ok(if can_wait && pushed == Pushed::Done {
            Pushed::CanWait
        } else {
            pushed
        })
    }

    async fn push_next(&mut self, next: Next) -> Result<Pushed> {
        let max_age = match &next {
            Next::Nothing => return Ok(Pushed::Nothing),
            Next::Later(time) => return Ok(Pushed::Later(*time)),
            Next::Check(folders) => {
                self.check_soon(folders.clone());
                return Ok(Pushed::Done);
            }
            Next::Folder { .. }
            | Next::Now {
                change: Change::Move { .. } | Change::Copy { .. } | Change::Delete { .. },
                ..
            } => self.sync.list_lifetime,
            Next::Now { .. } => Duration::MAX,
        };
        drop_dead(&mut self.connection, self.last_used).await;
        self.connection().await?;
        if self.listed_at.is_none_or(|time| time.elapsed() > max_age) {
            // Folders can have got other names in the meantime.
            self.update_folders().await?;
            self.last_used = Instant::now();
            return Ok(Pushed::Done);
        }
        let (operation_id, change, folder, attempts, last_error) = match next {
            Next::Nothing | Next::Later(_) | Next::Check(_) => unreachable!("handled above"),
            Next::Folder {
                operation_id,
                folder,
                attempts,
                last_error,
                ..
            } => {
                self.push_folder(operation_id, &folder, attempts, last_error)
                    .await?;
                return Ok(Pushed::Done);
            }
            Next::Now {
                operation_id,
                change,
                folder,
                attempts,
                last_error,
                ..
            } => (operation_id, change, folder, attempts, last_error),
        };

        let mut may_have_copied = false;
        if let Change::Move { to, .. } = change
            && attempts > 0
            && !self.connection().await?.capabilities().has("MOVE")
        {
            // The answer to the copy may have been lost. Another one must not add it twice.
            self.find_copies(to).await?;
            may_have_copied = true;
        }
        let result = self.open(&folder).await;
        let open = unless_refused(result, &folder)?;
        self.last_used = Instant::now();
        if open.is_none() && self.names_have_changed().await? {
            return Ok(Pushed::Done);
        }
        if let Some(open) = &open
            && open.folder.uid_validity != folder.uid_validity
        {
            // The UIDs are invalid. Sync finds the messages again.
            self.recent.push_front(open.folder.clone());
            return Ok(Pushed::Done);
        }

        if may_have_copied {
            // Of these, nobody can tell whether the copy is there. They are shown where the server
            // has them, and nothing is copied again.
            let (folder_id, limit) = (folder.id, self.sync.batch);
            let find =
                move |tx: &Transaction<'_>| moves::nameless(tx, operation_id, folder_id, limit);
            let nameless = Batch {
                operation_id,
                change,
                folder_id,
                messages: self.sync.store.read(find).await?,
                is_copied: false,
            };
            self.give_up(nameless, "server_error".to_owned()).await?;
        }

        // Not earlier, so that being offline does not count as an attempt.
        let next_attempt = self.next_attempt(attempts);
        let (folder_id, limit) = (folder.id, self.sync.batch);
        let begin = self
            .sync
            .store
            .write(move |tx| operations::begin(tx, operation_id, folder_id, limit, next_attempt));
        let Some(batch) = begin.await? else {
            return Ok(Pushed::Done);
        };
        let Some(open) = open else {
            self.give_up(batch, "server_error".to_owned()).await?;
            return Ok(Pushed::Done);
        };
        if attempts >= MAX_CHANGE_ATTEMPTS {
            let code = last_error.unwrap_or_else(|| "server_error".to_owned());
            self.give_up(batch, code).await?;
            return Ok(Pushed::Done);
        }
        self.send(&open, batch).await?;
        self.last_used = Instant::now();
        Ok(Pushed::Done)
    }

    /// When to send a change again that was already sent so often, in Unix seconds.
    fn next_attempt(&self, attempts: u32) -> i64 {
        let pause = self.sync.change_pause.saturating_mul(1 << attempts.min(20));
        let pause = pause.min(MAX_CHANGE_PAUSE).as_secs().cast_signed();
        self.sync.clock.now() + pause
    }

    /// Creates, renames, moves or deletes a folder on the server. An error is as in [`Self::push`].
    async fn push_folder(
        &mut self,
        id: i64,
        folder: &Folder,
        attempts: u32,
        last_error: Option<String>,
    ) -> Result<()> {
        let next_attempt = self.next_attempt(attempts);
        let begin = move |tx: &Transaction<'_>| folder_changes::begin(tx, id, next_attempt);
        let Some(begun) = self.sync.store.write(begin).await? else {
            return Ok(());
        };
        if attempts >= MAX_CHANGE_ATTEMPTS {
            let code = last_error.unwrap_or_else(|| "server_error".to_owned());
            return self.give_up_folder(id, code).await;
        }
        let change = begun.change.clone();
        let result = match begun.change {
            FolderChange::Delete { for_good } => {
                self.delete_folder(id, folder, for_good, begun.is_repeated)
                    .await
            }
            change => self.name_folder(id, change, folder).await,
        };
        self.last_used = Instant::now();
        let Err(error) = result else {
            debug!(folder = folder.id, "change of a folder sent");
            return Ok(());
        };
        warn!(folder = folder.id, %error, "cannot change a folder");
        let code = error.code();
        if error.kind() == ErrorKind::Permanent && !matches!(error, Error::Store(_)) {
            // The server also refuses to do it twice, for example if the first answer was lost.
            let has_changed = self.names_have_changed().await?;
            let is_waiting = move |tx: &Transaction<'_>| folder_changes::is_waiting(tx, id);
            if !self.sync.store.read(is_waiting).await? {
                return Ok(());
            }
            if has_changed {
                return self.start_over(id).await;
            }
            // Servers say this in different ways, or not at all.
            let folder_id = folder.id;
            let find = move |tx: &Transaction<'_>| {
                folder_changes::is_in_the_way(tx, folder_id, &change, encode_folder_name)
            };
            let code = if self.sync.store.read(find).await? {
                Error::FolderExists.code()
            } else {
                code
            };
            return self.give_up_folder(id, code.to_owned()).await;
        }
        let is_usable = self.connection.as_ref().is_some_and(Connection::is_usable);
        self.sync
            .store
            .write(move |tx| operations::set_error(tx, id, code))
            .await?;
        if is_usable { Ok(()) } else { Err(error) }
    }

    /// Creates a folder or changes its name, which can also put it into another one.
    async fn name_folder(
        &mut self,
        operation_id: i64,
        change: FolderChange,
        folder: &Folder,
    ) -> Result<()> {
        let folder_id = folder.id;
        let is_new = matches!(change, FolderChange::Create { .. });
        let find = move |tx: &Transaction<'_>| {
            folder_changes::target(tx, folder_id, &change, encode_folder_name)
        };
        // Somebody else may have deleted the folder where this one should be, or moved it into
        // this one.
        let target = self.sync.store.read(find).await?;
        let target = target.ok_or(Error::FolderUnavailable)?;
        if is_new {
            let connection = self.connection().await?;
            connection.create_folder(&target.remote_name).await?;
        } else if target.remote_name != folder.remote_name {
            let connection = self.leave_folder().await?;
            connection
                .rename_folder(&folder.remote_name, &target.remote_name)
                .await?;
        }
        let named =
            move |tx: &Transaction<'_>| folder_changes::named(tx, operation_id, folder_id, &target);
        let renamed = self.sync.store.write(named).await?;
        self.reload_folders().await?;
        if is_new {
            let find = move |tx: &Transaction<'_>| moves::destination(tx, folder_id);
            let folder = self.sync.store.read(find).await?;
            self.check_soon(folder.into_iter().collect());
        }
        self.subscribe(&renamed).await;
        Ok(())
    }

    /// Moves everything in a folder to the trash and deletes it then.
    async fn delete_folder(
        &mut self,
        operation_id: i64,
        folder: &Folder,
        for_good: bool,
        is_repeated: bool,
    ) -> Result<()> {
        // There, folders are labels, and the messages stay without them.
        let is_gmail = self.connection().await?.capabilities().has("X-GM-EXT-1");
        if folder.selectable && !is_gmail {
            let account_id = self.account_id;
            let find = move |tx: &Transaction<'_>| folder_changes::trash(tx, account_id);
            let trash = self.sync.store.read(find).await?;
            match trash.filter(|trash| trash.id != folder.id) {
                Some(trash) => {
                    self.empty(operation_id, folder, &trash, is_repeated)
                        .await?;
                    self.check_soon(vec![trash]);
                }
                None if for_good => {}
                // There was one when the user was asked.
                None => return Err(Error::FolderUnavailable),
            }
        }
        let connection = self.leave_folder().await?;
        connection.delete_folder(&folder.remote_name).await?;
        // Whether it works does not matter. The folder is gone.
        let _ = connection.subscribe(&folder.remote_name, false).await;
        let folder_id = folder.id;
        self.sync
            .store
            .write(move |tx| folder_changes::deleted(tx, folder_id))
            .await?;
        self.reload_folders().await
    }

    /// Moves all messages of a folder to another one, also those that are not known here yet.
    async fn empty(
        &mut self,
        operation_id: i64,
        folder: &Folder,
        to: &Folder,
        is_repeated: bool,
    ) -> Result<()> {
        let can_move = self.connection().await?.capabilities().has("MOVE");
        // The answer to a copy may have been lost. Then the messages are in both folders.
        let may_be_copied = is_repeated && !can_move;
        if may_be_copied {
            self.check(to.clone()).await?;
        }
        for _ in 0..MAX_EMPTYING {
            let open = self.open(folder).await?;
            if open.selected.exists == 0 {
                return Ok(());
            }
            let uids = self.existing_uids(&open, &UidSet::starting_at(1)).await?;
            for batch in uids.chunks(self.sync.batch) {
                let all = UidSet::from_uids(batch.iter().copied()).expect("not empty");
                if can_move {
                    let connection = self.reopen(&open).await?;
                    connection.move_to(&all, &to.remote_name).await?;
                } else {
                    let mut missing = batch.to_vec();
                    if may_be_copied {
                        let (from, to, uids) = (folder.id, to.id, batch.to_vec());
                        let find =
                            move |tx: &Transaction<'_>| messages::also_in(tx, from, &uids, to);
                        let copied = self.sync.store.read(find).await?;
                        missing.retain(|uid| !copied.contains(uid));
                    }
                    if let Some(missing) = UidSet::from_uids(missing) {
                        let connection = self.reopen(&open).await?;
                        connection.copy_to(&missing, &to.remote_name).await?;
                    }
                    self.reopen(&open).await?.delete(&all).await?;
                }
                // This is progress, so it counts as a new attempt from here.
                let (folder_id, batch) = (folder.id, batch.to_vec());
                self.sync
                    .store
                    .write(move |tx| {
                        messages::remove(tx, folder_id, &batch)?;
                        operations::start_over(tx, operation_id)
                    })
                    .await?;
            }
        }
        // Deleting it would lose messages.
        Err(Error::FolderNotEmpty)
    }

    /// Returns the connection with the inbox open instead of a folder that is about to change.
    /// Servers disagree about what happens to the open one.
    async fn leave_folder(&mut self) -> Result<&mut Connection> {
        let connection = self.connection().await?;
        connection.select("INBOX").await?;
        Ok(connection)
    }

    /// Other mail programs often show only subscribed folders, and the subscription does not follow
    /// the name. A failure does no harm here.
    async fn subscribe(&mut self, renamed: &[Renamed]) {
        for Renamed { from, to } in renamed {
            let Some(connection) = self.connection.as_mut() else {
                return;
            };
            let _ = connection.subscribe(to, true).await;
            if let Some(from) = from {
                let _ = connection.subscribe(from, false).await;
            }
        }
    }

    /// Undoes a change of a folder that the server does not accept.
    async fn give_up_folder(&mut self, id: i64, code: String) -> Result<()> {
        warn!(
            account = self.account_id,
            code, "a change of a folder was given up"
        );
        let fail = move |tx: &Transaction<'_>| folder_changes::fail(tx, id, &code);
        let distrusted = self.sync.store.write(fail).await?;
        self.reload_folders().await?;
        self.check_soon(distrusted);
        Ok(())
    }

    /// Reads the folders again that are still to be checked, because they may have another name or
    /// be gone.
    async fn reload_folders(&mut self) -> Result<()> {
        let account_id = self.account_id;
        let list = move |tx: &Transaction<'_>| folders::list(tx, account_id);
        let folders = self.sync.store.read(list).await?;
        for queue in [&mut self.recent, &mut self.history] {
            queue.retain_mut(|folder| {
                let current = folders.iter().find(|f| f.id == folder.id && f.selectable);
                current.map(|current| folder.clone_from(current)).is_some()
            });
        }
        Ok(())
    }

    async fn find_copies(&mut self, folder_id: i64) -> Result<()> {
        let folder = self
            .sync
            .store
            .read(move |tx| moves::destination(tx, folder_id));
        match folder.await? {
            Some(folder) => self.check(folder).await,
            None => Ok(()),
        }
    }

    async fn send(&mut self, open: &Open, batch: Batch) -> Result<()> {
        let uids: Vec<_> = batch.messages.iter().map(|(_, uid)| *uid).collect();
        let set = UidSet::from_uids(uids.iter().copied()).expect("batches are not empty");
        let result = match batch.change {
            Change::Flag { flag, value } => {
                let flag = match flag {
                    Flag::Seen => imap::Flag::Seen,
                    Flag::Flagged => imap::Flag::Flagged,
                };
                let connection = self.reopen(open).await?;
                connection.set_flag(&set, flag, value).await.map(|()| None)
            }
            Change::Delete { .. } => {
                if !self.are_same(open, &uids).await? {
                    return self.start_folder_over(open, batch.operation_id).await;
                }
                let connection = self.reopen(open).await?;
                connection.delete(&set).await.map(|()| None)
            }
            Change::Move { to, .. } => {
                let destination = self.sync.store.read(move |tx| moves::destination(tx, to));
                let Some(destination) = destination.await? else {
                    let code = Error::FolderUnavailable.code();
                    return self.give_up(batch, code.to_owned()).await;
                };
                self.send_move(open, &batch, &set, &destination).await?
            }
            Change::Copy { to } => {
                let destination = self.sync.store.read(move |tx| moves::destination(tx, to));
                let Some(destination) = destination.await? else {
                    let code = Error::FolderUnavailable.code();
                    return self.give_up(batch, code.to_owned()).await;
                };
                let connection = self.reopen(open).await?;
                let copied = connection.copy_to(&set, &destination.remote_name).await;
                copied.map(|copied| with_current_uids(copied, &destination))
            }
        };
        let Err(error) = result else {
            debug!(
                folder = open.folder.id,
                messages = uids.len(),
                "change sent"
            );
            return self.complete(batch, result.ok().flatten()).await;
        };

        let is_usable = self.connection.as_ref().is_some_and(Connection::is_usable);
        let kind = error.kind();
        let error = Error::from(error);
        let code = error.code();
        warn!(folder = open.folder.id, %error, "cannot send a change");
        if kind == ErrorKind::Permanent {
            // It may have worked for some messages, or for all if only the answer was invalid.
            if let Change::Flag { .. } = batch.change {
                match self.fetch(open, &uids, &[Item::Flags]).await {
                    Ok(messages) => self.save_flags(open, messages, None).await?,
                    Err(Error::Imap(error)) if is_about_content(&error) => {}
                    Err(error) => return Err(error),
                }
                return self.give_up(batch, code.to_owned()).await;
            }
            if let Change::Copy { .. } = batch.change {
                if self.names_have_changed().await? {
                    return self.start_over(batch.operation_id).await;
                }
                return self.give_up(batch, code.to_owned()).await;
            }
            let left = self.existing_uids(open, &set).await?;
            let (left, gone) = batch
                .messages
                .iter()
                .partition(|(_, uid)| left.binary_search(uid).is_ok());
            let part = |messages| Batch {
                messages,
                ..batch.clone()
            };
            self.complete(part(gone), None).await?;
            if self.names_have_changed().await? {
                // The new folder has another name.
                return self.start_over(batch.operation_id).await;
            }
            return self.give_up(part(left), code.to_owned()).await;
        }
        let id = batch.operation_id;
        self.sync
            .store
            .write(move |tx| operations::set_error(tx, id, code))
            .await?;
        // Otherwise the server only wants to be left alone for a while.
        if is_usable { Ok(()) } else { Err(error) }
    }

    /// Whether the server has the messages under these UIDs that are to be deleted there, or none.
    /// The UIDVALIDITY of the folder is not enough: some servers give the same one to every folder,
    /// and another folder can have got its name.
    async fn are_same(&mut self, open: &Open, uids: &[u32]) -> Result<bool> {
        let (folder_id, wanted) = (open.folder.id, uids.to_vec());
        let read = move |tx: &Transaction<'_>| moves::traits(tx, folder_id, &wanted);
        let known = self.sync.store.read(read).await?;
        let known: BTreeMap<_, _> = known.into_iter().map(|known| (known.uid, known)).collect();
        let mut items = vec![Item::ReceivedAt, Item::Size];
        if self.reopen(open).await?.capabilities().has("X-GM-EXT-1") {
            items.push(Item::GmailMessageId);
        }
        let found = self.fetch(open, uids, &items).await?;
        Ok(found.iter().all(|found| {
            known.get(&found.uid).is_some_and(|known| {
                match (known.gm_msgid, found.gmail_message_id) {
                    (Some(known), Some(found)) => known == found,
                    // A server may change one of them when it moves a message.
                    _ => {
                        found.received_at == Some(known.received_at)
                            || found.size == Some(known.size)
                    }
                }
            })
        }))
    }

    /// Forgets the UIDs of a folder that has other messages than expected. Sync finds those again
    /// that are to be deleted, if they are there.
    async fn start_folder_over(&mut self, open: &Open, operation_id: i64) -> Result<()> {
        let id = open.folder.id;
        warn!(
            folder = id,
            "the folder has other messages under known UIDs"
        );
        let reset = move |tx: &Transaction<'_>| {
            folders::reset(tx, id)?;
            operations::start_over(tx, operation_id)?;
            moves::destination(tx, id)
        };
        let folder = self.sync.store.write(reset).await?;
        self.check_soon(folder.into_iter().collect());
        Ok(())
    }

    /// Lets a change be sent again without a pause.
    async fn start_over(&mut self, operation_id: i64) -> Result<()> {
        let write = self
            .sync
            .store
            .write(move |tx| operations::start_over(tx, operation_id));
        Ok(write.await?)
    }

    /// Moves messages, or copies and then deletes them if the server cannot do both at once. The
    /// inner error is one of the server for the last command. Everything before that is saved.
    async fn send_move(
        &mut self,
        open: &Open,
        batch: &Batch,
        uids: &UidSet,
        destination: &Folder,
    ) -> Result<std::result::Result<Option<Copied>, ImapError>> {
        let connection = self.reopen(open).await?;
        if !batch.is_copied {
            if connection.capabilities().has("MOVE") {
                let moved = connection.move_to(uids, &destination.remote_name).await;
                return Ok(moved.map(|moved| with_current_uids(moved, destination)));
            }
            let copied = match connection.copy_to(uids, &destination.remote_name).await {
                Ok(copied) => with_current_uids(copied, destination),
                Err(error) => return Ok(Err(error)),
            };
            let batch = batch.clone();
            let known = copied.clone().unwrap_or_default().uids;
            self.sync
                .store
                .write(move |tx| moves::copied(tx, &batch, &known))
                .await?;
            let connection = self.reopen(open).await?;
            return Ok(connection.delete(uids).await.map(|()| copied));
        }
        Ok(connection.delete(uids).await.map(|()| None))
    }

    /// Records that the server has made a change.
    async fn complete(&mut self, batch: Batch, copied: Option<Copied>) -> Result<()> {
        let unknown = self.sync.store.write(move |tx| {
            if let Change::Flag { .. } = batch.change {
                operations::complete(tx, &batch)?;
                return Ok(Vec::new());
            }
            moves::complete(tx, &batch, &copied.unwrap_or_default().uids)
        });
        let unknown = unknown.await?;
        self.check_soon(unknown);
        Ok(())
    }

    /// Checks these folders before anything else that is left.
    fn check_soon(&mut self, folders: Vec<Folder>) {
        for folder in folders {
            self.recent.retain(|other| other.id != folder.id);
            self.recent.push_front(folder);
        }
    }

    /// Shows what the server has instead of a change that it does not accept.
    async fn give_up(&mut self, batch: Batch, code: String) -> Result<()> {
        if batch.messages.is_empty() {
            return Ok(());
        }
        warn!(
            account = self.account_id,
            messages = batch.messages.len(),
            code,
            "a change was given up"
        );
        let fail = move |tx: &Transaction<'_>| operations::fail(tx, &batch, &code);
        let distrusted = self.sync.store.write(fail).await?;
        self.check_soon(distrusted);
        Ok(())
    }

    async fn check(&mut self, folder: Folder) -> Result<()> {
        let result = self.recent(&folder).await;
        let result = unless_refused(result, &folder)?;
        if result.is_some() {
            self.stop_seeking(&folder).await?;
        }
        match result {
            Some(true) => self.tidy(&folder).await?,
            Some(false) if self.history.iter().any(|other| other.id == folder.id) => {}
            Some(false) => self.history.push_back(folder),
            None => self.skipped.push(folder.id),
        }
        self.last_used = Instant::now();
        Ok(())
    }

    /// Removes messages that were moved to a folder but did not turn up there. Only makes sense if
    /// the folder is completely known.
    async fn tidy(&mut self, folder: &Folder) -> Result<()> {
        let (store, id) = (&self.sync.store, folder.id);
        if store.read(move |tx| moves::is_untidy(tx, id)).await? {
            store.write(move |tx| moves::tidy(tx, id)).await?;
        }
        Ok(())
    }

    async fn connection(&mut self) -> Result<&mut Connection> {
        if self.connection.as_ref().is_none_or(|c| !c.is_usable()) {
            self.listed_at = None;
            self.connection = Some(self.sync.connect(self.account_id).await?);
        }
        Ok(self.connection.as_mut().expect("set above"))
    }

    /// Lists the folders again after the server has refused something. Returns whether a folder was
    /// renamed or is gone, which can be the reason. After this, no folder is open.
    async fn names_have_changed(&mut self) -> Result<bool> {
        let account_id = self.account_id;
        let names = move |tx: &Transaction<'_>| folder_changes::names(tx, account_id);
        let before = self.sync.store.read(names).await?;
        self.update_folders().await?;
        let after = self.sync.store.read(names).await?;
        let is_same = |(id, name)| after.get(&id) == Some(&name);
        Ok(!before.into_iter().all(is_same))
    }

    /// Finds the folders that somebody else has renamed. In the list, they look like a deleted
    /// folder and a new one, but keep their UIDs. Because some servers use the same UIDVALIDITY for
    /// many folders, the messages have to agree as well. If there are none to compare, no other
    /// folder may have this UIDVALIDITY. When in doubt, it is a new folder.
    async fn find_moved(&mut self, found: &[NewFolder]) -> Result<Vec<Moved>> {
        let (account_id, listed) = (self.account_id, found.to_vec());
        let find = move |tx: &Transaction<'_>| folder_changes::strangers(tx, account_id, &listed);
        let (new, mut known) = self.sync.store.read(find).await?;
        let mut opened = Vec::new();
        if !known.is_empty() {
            for folder in new {
                if let Some(selected) = self.peek(&folder.remote_name).await? {
                    opened.push((folder, selected.uid_validity));
                }
            }
        }
        // How many folders have a UIDVALIDITY, by their old and current names.
        let count = |known: &[Folder], opened: &[(NewFolder, u32)], uid_validity| {
            let known = known
                .iter()
                .filter(|f| f.uid_validity == Some(uid_validity));
            let opened = opened.iter().filter(|(_, value)| *value == uid_validity);
            (known.count(), opened.count())
        };
        let list = move |tx: &Transaction<'_>| folders::list(tx, account_id);
        let all = self.sync.store.read(list).await?;

        let mut moved = Vec::new();
        for (folder, uid_validity) in &opened {
            let is_alone = count(&all, &opened, *uid_validity) == (1, 1);
            let mut candidates = Vec::new();
            for candidate in &known {
                if candidate.uid_validity == Some(*uid_validity) {
                    let id = candidate.id;
                    let traits =
                        move |tx: &Transaction<'_>| messages::newest_known(tx, id, COMPARED);
                    candidates.push((candidate, self.sync.store.read(traits).await?));
                }
            }
            let uids: BTreeSet<_> = candidates
                .iter()
                .flat_map(|(_, traits)| traits.iter().map(|traits| traits.uid))
                .collect();
            let uids: Vec<_> = uids.into_iter().collect();
            let Some(there) = self.traits(&folder.remote_name, &uids).await? else {
                continue;
            };
            // Those that agree, and those that do not.
            let compare = |known: &[Traits]| {
                let known = known.iter().filter_map(|k| Some((k, there.get(&k.uid)?)));
                let (same, other): (Vec<_>, Vec<_>) =
                    known.partition(|(k, found)| is_same(k, found));
                (same.len(), other.len())
            };
            let is_missing =
                |folder: &Folder| found.iter().all(|f| f.remote_name != folder.remote_name);
            let best = candidates
                .iter()
                .map(|(candidate, traits)| (*candidate, compare(traits)))
                .filter(|(_, (same, other))| same > other || (is_alone && same + other == 0))
                .max_by_key(|(candidate, (same, _))| (*same, is_missing(candidate)));
            let Some((candidate, _)) = best else {
                continue;
            };
            let id = candidate.id;
            if !is_missing(candidate) {
                // Either both exist and only look the same, or there is a new one with the old
                // name.
                let old = self.peek(&candidate.remote_name.clone()).await?;
                if old.is_none_or(|old| old.uid_validity == *uid_validity) {
                    continue;
                }
            }
            info!(folder = id, "a folder was renamed on the server");
            known.retain(|folder| folder.id != id);
            moved.push(Moved {
                folder_id: id,
                remote_name: folder.remote_name.clone(),
                display_name: folder.display_name.clone(),
            });
        }
        Ok(moved)
    }

    /// Opens a folder without recording anything. Returns `None` if the server does not allow it.
    async fn peek(&mut self, name: &str) -> Result<Option<Selected>> {
        match self.connection().await?.select(name).await {
            Ok(selected) => Ok(Some(selected)),
            Err(error) if error.kind() == ErrorKind::Permanent => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Returns what the server has under these UIDs in a folder, or `None` if it does not say.
    async fn traits(
        &mut self,
        name: &str,
        uids: &[u32],
    ) -> Result<Option<BTreeMap<u32, imap::Message>>> {
        let mut found = BTreeMap::new();
        if uids.is_empty() || self.peek(name).await?.is_none() {
            return Ok(uids.is_empty().then_some(found));
        }
        let mut items = vec![Item::ReceivedAt, Item::Size];
        let connection = self.connection().await?;
        if connection.capabilities().has("X-GM-EXT-1") {
            items.push(Item::GmailMessageId);
        }
        for uids in uids.chunks(BATCH) {
            let uids = UidSet::from_uids(uids.iter().copied()).expect("not empty");
            match connection.fetch(&uids, &items).await {
                Ok(messages) => found.extend(messages.into_iter().map(|m| (m.uid, m))),
                Err(error) if error.kind() == ErrorKind::Permanent => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Some(found))
    }

    /// Returns the folders that can be opened, the most important ones first. No folder is open
    /// after this.
    async fn update_folders(&mut self) -> Result<Vec<Folder>> {
        let mut found = self.connection().await?.list_folders().await?;
        roles::assign(&mut found);
        let account_id = self.account_id;
        // Every account has an inbox, so a list without one is not complete.
        let is_complete = found
            .iter()
            .any(|folder| folder.role == Some(imap::FolderRole::Inbox));
        if !is_complete {
            warn!(account = account_id, "the list of folders has no inbox");
        }
        let found: Vec<_> = found.into_iter().map(new_folder).collect();
        let moved = if is_complete {
            self.find_moved(&found).await?
        } else {
            Vec::new()
        };
        let listed = self.sync.store.write(move |tx| {
            let encode = encode_folder_name;
            let renamed =
                folder_changes::listed(tx, account_id, &found, is_complete, &moved, encode)?;
            Ok((renamed, folders::list(tx, account_id)?))
        });
        let (renamed, mut folders) = listed.await?;
        self.listed_at = Some(Instant::now());
        // Messages of a folder that is gone can be in one that this pass does not know.
        self.can_remove_orphans = false;
        self.reload_folders().await?;
        self.subscribe(&renamed).await;
        folders.retain(|folder| folder.selectable);
        folders.sort_by_key(|folder| match folder.role {
            Some(FolderRole::Inbox) => 0,
            Some(FolderRole::Sent | FolderRole::Drafts) => 1,
            // It mostly repeats what other folders contain.
            Some(FolderRole::All) => 3,
            _ => 2,
        });
        Ok(folders)
    }

    async fn open(&mut self, folder: &Folder) -> Result<Open> {
        let selected = self.connection().await?.select(&folder.remote_name).await?;
        let (id, uid_validity) = (folder.id, selected.uid_validity);
        let folder = self
            .sync
            .store
            .write(move |tx| folders::open(tx, id, uid_validity))
            .await?;
        Ok(Open { folder, selected })
    }

    /// Brings the part of the folder that was already processed up to date, or fetches the latest
    /// messages in the first run. Returns whether nothing is left for [`Self::history`].
    async fn recent(&mut self, folder: &Folder) -> Result<bool> {
        let mut open = self.open(folder).await?;
        if open.folder.backfill_uid_low.is_some() {
            let new = UidSet::starting_at(open.folder.synced_uid_high.saturating_add(1));
            // An empty folder has a cursor of 0 here, so this covers its first message too.
            let uids = self.existing_uids(&open, &new).await?;
            for batch in uids.chunks(self.sync.batch) {
                let high = batch[batch.len() - 1];
                self.save_batch(&open, batch, Cursor::Up(high)).await?;
                open.folder.synced_uid_high = high;
            }
            self.update(&open).await?;
            return Ok(open.folder.backfill_uid_low == Some(1));
        }

        let newest = if open.selected.exists == 0 {
            // Later messages are above this.
            open.selected
                .uid_next
                .map_or(0, |next| next.saturating_sub(1))
        } else if let Some(next) = open.selected.uid_next {
            next.saturating_sub(1)
        } else {
            let all = self.existing_uids(&open, &UidSet::starting_at(1)).await?;
            all.last().copied().unwrap_or(0)
        };
        let start = |low| Cursor::Start {
            low,
            high: newest,
            modseq: open.selected.highest_modseq,
        };
        if open.selected.exists == 0 || newest == 0 {
            self.save_batch(&open, &[], start(1)).await?;
            return Ok(true);
        }
        let mut window = Window::ending_at(newest, self.sync.batch);
        let mut found = self.step_down(&open, &mut window, start).await?;
        while found < self.sync.batch && window.top > 0 {
            found += self.step_down(&open, &mut window, Cursor::Down).await?;
        }
        Ok(window.top == 0)
    }

    /// Applies flag changes and deletions to the messages that are already known.
    async fn update(&mut self, open: &Open) -> Result<()> {
        let now = self.sync.clock.now();
        let is_due = open.folder.last_reconciled_at.is_none_or(|last| {
            // A clock that was set back must not prevent it for a long time.
            now.abs_diff(last) >= self.sync.reconcile_interval.as_secs()
        });
        self.update_flags(open, is_due).await?;
        if is_due {
            self.compare_uids(open).await?;
            let folder_id = open.folder.id;
            self.sync
                .store
                .write(move |tx| folders::set_reconciled(tx, folder_id, now))
                .await?;
            return Ok(());
        }
        // While the history is incomplete, the numbers always differ.
        if open.folder.backfill_uid_low == Some(1) {
            self.compare_count(open).await?;
        }
        Ok(())
    }

    async fn update_flags(&mut self, open: &Open, is_due: bool) -> Result<()> {
        let folder = &open.folder;
        let Some(modseq) = open.selected.highest_modseq else {
            return self.compare_flags(open, is_due).await;
        };
        match folder.highest_modseq {
            Some(known) if known == modseq => return Ok(()),
            Some(known) if known < modseq => {
                let low = folder.backfill_uid_low.unwrap_or(1);
                // Older messages get their current flags when the history reaches them.
                let result = match UidSet::range(low..=folder.synced_uid_high) {
                    Some(uids) => self.reopen(open).await?.changed_flags(&uids, known).await,
                    None => Ok(Vec::new()),
                };
                match result {
                    Ok(changed) => return self.save_flags(open, changed, Some(modseq)).await,
                    Err(error) if is_about_content(&error) => {
                        warn!(folder = folder.id, %error, "cannot ask for changed flags");
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            // The server has only just started to count, or it has lost its state.
            _ => {}
        }
        self.compare_flags(open, true).await?;
        self.save_flags(open, Vec::new(), Some(modseq)).await
    }

    /// Fetches the flags of the newest messages, or of all that are known.
    async fn compare_flags(&mut self, open: &Open, all: bool) -> Result<()> {
        let mut top = open.folder.synced_uid_high;
        loop {
            let uids = self.known_uids(open, top, self.sync.batch).await?;
            let messages = self.fetch(open, &uids, &[Item::Flags]).await?;
            self.save_flags(open, messages, None).await?;
            if !all || uids.len() < self.sync.batch {
                return Ok(());
            }
            top = uids[0] - 1;
        }
    }

    /// Saves flags, and with them the state of the server that they complete.
    async fn save_flags(
        &mut self,
        open: &Open,
        messages: Vec<imap::Message>,
        modseq: Option<u64>,
    ) -> Result<()> {
        let folder_id = open.folder.id;
        self.sync
            .store
            .write(move |tx| {
                for message in messages {
                    if let Some(flags) = message.flags {
                        messages::set_flags(tx, folder_id, message.uid, new_flags(flags))?;
                    }
                }
                match modseq {
                    Some(modseq) => folders::set_highest_modseq(tx, folder_id, modseq),
                    None => Ok(()),
                }
            })
            .await?;
        Ok(())
    }

    /// Looks for deleted messages if the folder does not have as many as on the server. Only makes
    /// sense if the history is complete.
    async fn compare_count(&mut self, open: &Open) -> Result<()> {
        let folder_id = open.folder.id;
        let count = self
            .sync
            .store
            .read(move |tx| messages::count_known(tx, folder_id))
            .await?;
        if count != open.selected.exists {
            self.compare_uids(open).await?;
        }
        Ok(())
    }

    /// Makes the processed range contain exactly the messages that the server has there.
    async fn compare_uids(&mut self, open: &Open) -> Result<()> {
        let low = open.folder.backfill_uid_low.unwrap_or(1);
        let high = open.folder.synced_uid_high;
        let limit = self.sync.batch.saturating_mul(BATCHES_PER_SEARCH);
        // What was moved here is known before the range gets to it, and may be gone by then.
        let newest = self.known_uids(open, u32::MAX, 1).await?;
        let mut top = newest.last().map_or(high, |newest| high.max(*newest));
        // Going through it in parts keeps the answers small.
        while top >= low {
            let known = self.known_uids(open, top, limit).await?;
            let bottom = if known.len() < limit { low } else { known[0] };
            let Some(range) = UidSet::range(bottom..=top) else {
                break;
            };
            let existing = self.existing_uids(open, &range).await?;

            // Both lists are sorted.
            let mut gone = known.clone();
            gone.retain(|uid| existing.binary_search(uid).is_err());
            // Above the range is new mail, which has its turn later.
            let mut missing = existing;
            missing.retain(|uid| *uid <= high && known.binary_search(uid).is_err());
            if !gone.is_empty() {
                let folder_id = open.folder.id;
                debug!(folder = folder_id, messages = gone.len(), "removing");
                self.sync
                    .store
                    .write(move |tx| messages::remove(tx, folder_id, &gone))
                    .await?;
            }
            // This should not happen, but nothing else would ever find them.
            for batch in missing.chunks(self.sync.batch) {
                self.save_batch(open, batch, Cursor::Keep).await?;
            }
            top = bottom - 1;
        }
        Ok(())
    }

    /// Returns the highest UIDs in the database that are not above `top`, in ascending order.
    async fn known_uids(&mut self, open: &Open, top: u32, limit: usize) -> Result<Vec<u32>> {
        let folder_id = open.folder.id;
        let read = self
            .sync
            .store
            .read(move |tx| messages::uids_up_to(tx, folder_id, top, limit));
        Ok(read.await?)
    }

    /// Deletes the content of messages that are not in any folder.
    async fn remove_orphans(&mut self) -> Result<()> {
        let account_id = self.account_id;
        loop {
            let removed = self
                .sync
                .store
                .write(move |tx| messages::remove_orphans(tx, account_id, ORPHAN_BATCH))
                .await?;
            if removed < ORPHAN_BATCH {
                return Ok(());
            }
        }
    }

    /// Fetches the older messages, from new to old. Returns whether that is complete.
    async fn history(&mut self, folder: &Folder, is_interrupted: &Interrupt<'_>) -> Result<bool> {
        // `recent` may have got further than the state that is known here.
        let mut open = self.open(folder).await?;
        let Some(low) = open.folder.backfill_uid_low else {
            // The server has started to count from the beginning in the meantime.
            return Err(Error::FolderReset);
        };
        let mut window = Window::ending_at(low.saturating_sub(1), self.sync.batch);
        while window.top > 0 {
            self.step_down(&open, &mut window, Cursor::Down).await?;
            if window.top > 0 && is_interrupted() {
                return Ok(false);
            }
        }
        open.folder.backfill_uid_low = Some(1);
        // Messages may have been deleted since they were fetched, which can be hours ago.
        self.compare_count(&open).await?;
        Ok(true)
    }

    /// Processes the UIDs at the top of `window` and returns how many messages there were.
    async fn step_down(
        &mut self,
        open: &Open,
        window: &mut Window,
        cursor: impl Fn(u32) -> Cursor,
    ) -> Result<usize> {
        let batch = self.sync.batch;
        let range = UidSet::range(window.bottom()..=window.top).expect("the window is not empty");
        let mut uids = self.existing_uids(open, &range).await?;
        let low = if uids.len() > batch {
            uids.drain(..uids.len() - batch);
            window.width = (window.width / 2).max(1);
            uids[0]
        } else {
            let low = window.bottom();
            if uids.len() < batch / 2 {
                // UIDs have gaps where messages were deleted or moved.
                window.width = window.width.saturating_mul(4);
            }
            low
        };
        self.save_batch(open, &uids, cursor(low)).await?;
        window.top = low - 1;
        Ok(uids.len())
    }

    async fn existing_uids(&mut self, open: &Open, uids: &UidSet) -> Result<Vec<u32>> {
        Ok(self.reopen(open).await?.existing_uids(uids).await?)
    }

    /// Returns a connection that has the folder open, after a new login if necessary.
    async fn reopen(&mut self, open: &Open) -> Result<&mut Connection> {
        if self.connection.as_ref().is_none_or(|c| !c.is_usable()) {
            if self.reconnects == MAX_RECONNECTS {
                return Err(ImapError::InvalidResponse.into());
            }
            self.reconnects += 1;
            let connection = self.connection().await?;
            let selected = connection.select(&open.folder.remote_name).await?;
            if selected.uid_validity != open.selected.uid_validity {
                return Err(Error::FolderReset);
            }
        }
        self.connection().await
    }

    /// Fetches `uids`, which are all the messages that `cursor` newly covers, and saves both.
    async fn save_batch(&mut self, open: &Open, uids: &[u32], cursor: Cursor) -> Result<()> {
        let messages = self.essentials(open, uids).await?;
        let saved: Vec<_> = messages.iter().map(|message| message.uid).collect();
        let (account_id, folder_id) = (self.account_id, open.folder.id);
        let now = self.sync.clock.now();
        self.sync
            .store
            .write(move |tx| {
                let batch = match cursor {
                    Cursor::Start { .. } => messages::Batch::First,
                    Cursor::Up(_) => messages::Batch::Arrived,
                    Cursor::Down(_) | Cursor::Keep => messages::Batch::Older,
                };
                messages::save_all(tx, account_id, folder_id, &messages, batch, now)?;
                match cursor {
                    Cursor::Start { low, high, modseq } => {
                        folders::start_sync(tx, folder_id, low, high, modseq, now)
                    }
                    Cursor::Down(low) => folders::extend_down(tx, folder_id, low),
                    Cursor::Up(high) => folders::extend_up(tx, folder_id, high),
                    Cursor::Keep => Ok(()),
                }
            })
            .await?;
        debug!(folder = folder_id, messages = saved.len(), "batch saved");
        self.save_attachment_marks(open, &saved).await
    }

    /// Returns what is known about each of `uids` that still exists.
    async fn essentials(&mut self, open: &Open, uids: &[u32]) -> Result<Vec<NewMessage>> {
        let mut items = ESSENTIALS.to_vec();
        let is_gmail = self.reopen(open).await?.capabilities().has("X-GM-EXT-1");
        if is_gmail {
            items.push(Item::GmailMessageId);
        }
        let mut found = BTreeMap::new();
        let mut known = HashSet::new();
        let mut unknown = uids.to_vec();
        if is_gmail {
            // Almost every message is in several folders. Its headers are only needed once.
            let messages = self.fetch(open, uids, &items).await?;
            let ids: Vec<_> = messages.iter().filter_map(|m| m.gmail_message_id).collect();
            let account_id = self.account_id;
            known = self
                .sync
                .store
                .read(move |tx| messages::known_gmail(tx, account_id, &ids))
                .await?;
            for message in messages {
                found.insert(message.uid, message);
            }
            let is_known = |message: &imap::Message| {
                message
                    .gmail_message_id
                    .is_some_and(|id| known.contains(&id))
            };
            unknown.retain(|uid| !found.get(uid).is_some_and(is_known));
        }
        let with_headers = [&items[..], &[Item::Headers(BULK_HEADERS)]].concat();
        for message in self.fetch(open, &unknown, &with_headers).await? {
            found.insert(message.uid, message);
        }
        let incomplete = |found: &BTreeMap<u32, imap::Message>| -> Vec<u32> {
            let is_complete = |message: &imap::Message| {
                let id = message.gmail_message_id;
                let has_headers =
                    message.headers.is_some() || id.is_some_and(|id| known.contains(&id));
                has_headers && message.received_at.is_some()
            };
            let mut uids = uids.to_vec();
            uids.retain(|uid| !found.get(uid).is_some_and(is_complete));
            uids
        };

        // The cursor is about to move past these messages, so nothing would ever ask for them
        // again. Save whatever can be found out.
        let missing = incomplete(&found);
        if !missing.is_empty() {
            for message in self.fetch(open, &missing, &items).await? {
                found.entry(message.uid).or_insert(message);
            }
            let missing = UidSet::from_uids(missing).expect("not empty");
            let existing: HashSet<_> = self
                .existing_uids(open, &missing)
                .await?
                .into_iter()
                .collect();
            for uid in incomplete(&found) {
                if existing.contains(&uid) {
                    let folder = open.folder.id;
                    warn!(folder, uid, "the server does not describe this message");
                    found.entry(uid).or_insert_with(|| imap::Message {
                        uid,
                        ..imap::Message::default()
                    });
                } else {
                    // Deleted since the search.
                    found.remove(&uid);
                }
            }
        }
        Ok(found.into_values().map(new_message).collect())
    }

    /// Finds out which messages have attachments. This is separate because servers often answer it
    /// with errors. What remains unknown is decided by the body later.
    async fn save_attachment_marks(&mut self, open: &Open, uids: &[u32]) -> Result<()> {
        // Copies of known messages have the same attachments.
        let (folder_id, uids) = (open.folder.id, uids.to_vec());
        let uids = self
            .sync
            .store
            .read(move |tx| messages::without_attachment_mark(tx, folder_id, &uids))
            .await?;
        for uids in uids.chunks(STRUCTURE_BATCH) {
            let messages = match self.fetch(open, uids, &[Item::Attachments]).await {
                Ok(messages) => messages,
                Err(Error::Imap(error)) if is_about_content(&error) => {
                    warn!(folder = open.folder.id, %error, "cannot look for attachments");
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let marks: Vec<_> = messages
                .into_iter()
                .filter_map(|message| Some((message.uid, message.has_attachments?)))
                .collect();
            self.sync
                .store
                .write(move |tx| {
                    for (uid, has_attachments) in marks {
                        messages::set_has_attachments(tx, folder_id, uid, has_attachments)?;
                    }
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }

    /// Fetches messages one by one if the server cannot answer for all of them at once, and leaves
    /// out those that do not work alone either. Fails if that leaves nothing of several messages,
    /// because then the problem is not a single message.
    async fn fetch(
        &mut self,
        open: &Open,
        uids: &[u32],
        items: &[Item],
    ) -> Result<Vec<imap::Message>> {
        let mut messages = Vec::with_capacity(uids.len());
        let mut failure = None;
        // Halving finds a single bad message with few requests.
        let mut pending = vec![uids];
        while let Some(uids) = pending.pop() {
            let Some(set) = UidSet::from_uids(uids.iter().copied()) else {
                continue;
            };
            match self.reopen(open).await?.fetch(&set, items).await {
                Ok(found) => messages.extend(found),
                Err(error) if is_about_content(&error) => {
                    if uids.len() > 1 {
                        let (first, second) = uids.split_at(uids.len() / 2);
                        pending.extend([first, second]);
                    } else {
                        let (folder, uid) = (open.folder.id, uids[0]);
                        warn!(folder, uid, %error, "cannot fetch a message");
                        failure = Some(error);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        match failure {
            Some(error) if messages.is_empty() && uids.len() > 1 => Err(error.into()),
            _ => Ok(messages),
        }
    }
}

/// Leaves out UIDs that belong to another version of the folder than the known one.
fn with_current_uids(copied: Option<Copied>, folder: &Folder) -> Option<Copied> {
    copied.filter(|copied| folder.uid_validity == Some(copied.uid_validity))
}

/// Whether the server has the same message under a UID as it is known here.
fn is_same(known: &Traits, found: &imap::Message) -> bool {
    match (known.gm_msgid, found.gmail_message_id) {
        (Some(known), Some(found)) => known == found,
        _ => found.received_at == Some(known.received_at) && found.size == Some(known.size),
    }
}

/// Whether an error can be caused by one of the messages that were requested.
fn is_about_content(error: &ImapError) -> bool {
    matches!(error, ImapError::InvalidResponse | ImapError::Refused(_))
        && error.kind() == ErrorKind::Permanent
}

/// The range of UIDs to look at next, on the way from new to old.
struct Window {
    /// 0 if there is nothing left.
    top: u32,
    width: u32,
}

impl Window {
    fn ending_at(top: u32, batch: usize) -> Self {
        Self {
            top,
            width: u32::try_from(batch).unwrap_or(u32::MAX),
        }
    }

    fn bottom(&self) -> u32 {
        self.top.saturating_sub(self.width - 1).max(1)
    }
}

fn new_folder(folder: imap::Folder) -> NewFolder {
    NewFolder {
        display_name: decode_folder_name(&folder.name),
        remote_name: folder.name,
        role: folder.role.map(|role| match role {
            imap::FolderRole::Inbox => FolderRole::Inbox,
            imap::FolderRole::All => FolderRole::All,
            imap::FolderRole::Archive => FolderRole::Archive,
            imap::FolderRole::Drafts => FolderRole::Drafts,
            imap::FolderRole::Flagged => FolderRole::Flagged,
            imap::FolderRole::Junk => FolderRole::Junk,
            imap::FolderRole::Sent => FolderRole::Sent,
            imap::FolderRole::Trash => FolderRole::Trash,
        }),
        delimiter: folder.delimiter,
        selectable: folder.selectable,
    }
}

fn new_message(message: imap::Message) -> NewMessage {
    let headers = parse_headers(message.headers.as_deref().unwrap_or_default());
    NewMessage {
        is_bulk: message.headers.is_some().then_some(headers.is_bulk),
        draft_revision: headers.draft_revision,
        uid: message.uid,
        gm_msgid: message.gmail_message_id,
        message_id_header: headers.message_id,
        original_message_id: headers.original_message_id,
        in_reply_to: headers.in_reply_to,
        references_json: json(&headers.references),
        subject: headers.subject,
        from_json: json(&headers.from),
        to_json: json(&headers.to),
        cc_json: json(&headers.cc),
        // Only servers that break the standard leave it out. Such a message should be noticed.
        received_at: message
            .received_at
            .unwrap_or_else(|| unix_seconds(SystemTime::now())),
        size: message.size.unwrap_or_default(),
        flags: new_flags(message.flags.unwrap_or_default()),
    }
}

fn new_flags(flags: imap::Flags) -> Flags {
    Flags {
        seen: flags.seen,
        flagged: flags.flagged,
        answered: flags.answered,
        draft: flags.draft,
    }
}

pub(crate) fn json<T: Serialize>(values: &[T]) -> Option<String> {
    let json = || serde_json::to_string(values).expect("plain strings serialize");
    (!values.is_empty()).then(json)
}
