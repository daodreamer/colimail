//! Copies the messages of an account into the local database (DESIGN.md section 4).
//!
//! Every batch is saved together with the cursor that covers it. A run can therefore end anywhere,
//! by an error, a dropped future or a killed process, and the next one continues from there.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::SystemTime,
};

use mail_proto::{
    ErrorKind,
    imap::{
        self, Connection, Connector, ImapError, ImapSession, Item, Selected, UidSet,
        decode_folder_name,
    },
};
use mail_render::parse_headers;
use mail_store::{
    Store,
    accounts::Account,
    folders::{self, Folder, FolderRole, NewFolder},
    messages::{self, NewMessage},
};
use serde::Serialize;
use tracing::{debug, info, warn};

use crate::{Accounts, Error, Result, accounts::unix_seconds};

/// How many messages are fetched and saved at once. This is also how many recent messages every
/// folder gets before older ones follow.
const BATCH: usize = 500;
/// GMX fails with larger requests for the structure of messages.
const STRUCTURE_BATCH: usize = 50;
/// How often one run connects again because of answers that cannot be parsed. Each such message
/// takes a few attempts to find. Providers may take more logins than this for an attack.
const MAX_RECONNECTS: usize = 50;

/// What every message needs. It is enough for the list, search and threads.
const ESSENTIALS: [Item; 4] = [Item::Flags, Item::ReceivedAt, Item::Size, Item::Headers];

#[derive(Clone)]
pub struct Sync {
    store: Arc<Store>,
    accounts: Accounts,
    connector: Connector,
    batch: usize,
}

impl Sync {
    pub fn new(store: Arc<Store>, accounts: Accounts, connector: Connector) -> Self {
        Self {
            store,
            accounts,
            connector,
            batch: BATCH,
        }
    }

    /// Changes how many messages are saved at once, for tests.
    #[must_use]
    pub fn batch_size(mut self, batch: usize) -> Self {
        self.batch = batch.max(1);
        self
    }

    /// Updates the list of folders, fetches new messages, and then completes the history.
    ///
    /// Folders that the server refuses to open or read are skipped. Returns their IDs.
    pub async fn run(&self, account_id: i64) -> Result<Vec<i64>> {
        let mut run = Run {
            sync: self,
            account: self.accounts.get(account_id).await?,
            connection: None,
            reconnects: 0,
        };
        let folders = run.update_folders().await?;
        let mut skipped = Vec::new();
        // All folders become usable first, because the history can take hours.
        for folder in &folders {
            let result = run.recent(folder).await;
            if was_refused(result, folder)? {
                skipped.push(folder.id);
            }
        }
        for folder in &folders {
            if !skipped.contains(&folder.id) {
                let result = run.history(folder).await;
                if was_refused(result, folder)? {
                    skipped.push(folder.id);
                }
            }
        }
        info!(
            account = account_id,
            skipped = skipped.len(),
            "sync finished"
        );
        if let Some(connection) = run.connection {
            // Everything is saved, so it does not matter if this fails.
            let _ = connection.logout().await;
        }
        Ok(skipped)
    }
}

/// One folder that cannot be read must not keep the others from being synced.
fn was_refused(result: Result<()>, folder: &Folder) -> Result<bool> {
    match result {
        Ok(()) => Ok(false),
        Err(Error::Imap(error @ (ImapError::Refused(_) | ImapError::InvalidInput)))
            if error.kind() == ErrorKind::Permanent =>
        {
            warn!(folder = folder.id, %error, "skipping a folder");
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

struct Run<'a> {
    sync: &'a Sync,
    account: Account,
    connection: Option<Connection>,
    reconnects: usize,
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
}

impl Run<'_> {
    async fn connection(&mut self) -> Result<&mut Connection> {
        if self.connection.as_ref().is_none_or(|c| !c.is_usable()) {
            let connector = &self.sync.connector;
            let connection = self.sync.accounts.connect(self.account.id, connector).await;
            self.connection = Some(connection?);
        }
        Ok(self.connection.as_mut().expect("set above"))
    }

    /// Returns the folders that can be opened, the most important ones first.
    async fn update_folders(&mut self) -> Result<Vec<Folder>> {
        let found = self.connection().await?.list_folders().await?;
        let account_id = self.account.id;
        let mut folders = self
            .sync
            .store
            .write(move |tx| {
                for folder in found {
                    folders::save(tx, account_id, &new_folder(folder))?;
                }
                folders::list(tx, account_id)
            })
            .await?;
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

    /// Fetches everything that arrived since the last run, or the latest messages in the first one.
    async fn recent(&mut self, folder: &Folder) -> Result<()> {
        let open = self.open(folder).await?;
        if open.folder.backfill_uid_low.is_some() {
            let new = UidSet::starting_at(open.folder.synced_uid_high.saturating_add(1));
            // An empty folder has a cursor of 0 here, so this covers its first message too.
            let uids = self.existing_uids(&open, &new).await?;
            for batch in uids.chunks(self.sync.batch) {
                let high = batch[batch.len() - 1];
                self.save_batch(&open, batch, Cursor::Up(high)).await?;
            }
            return Ok(());
        }

        let newest = if open.selected.exists == 0 {
            // Messages that arrive from now on are above this.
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
            return self.save_batch(&open, &[], start(1)).await;
        }
        let mut window = Window::ending_at(newest, self.sync.batch);
        let mut found = self.step_down(&open, &mut window, start).await?;
        while found < self.sync.batch && window.top > 0 {
            found += self.step_down(&open, &mut window, Cursor::Down).await?;
        }
        Ok(())
    }

    /// Fetches the older messages, from new to old.
    async fn history(&mut self, folder: &Folder) -> Result<()> {
        // `recent` may have got further than the state that is known here.
        let open = self.open(folder).await?;
        let Some(low) = open.folder.backfill_uid_low else {
            // The server has started to count from the beginning in the meantime.
            return Err(Error::FolderReset);
        };
        let mut window = Window::ending_at(low.saturating_sub(1), self.sync.batch);
        while window.top > 0 {
            self.step_down(&open, &mut window, Cursor::Down).await?;
        }
        Ok(())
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
        let (account_id, folder_id) = (self.account.id, open.folder.id);
        self.sync
            .store
            .write(move |tx| {
                for message in &messages {
                    messages::save(tx, account_id, folder_id, message)?;
                }
                match cursor {
                    Cursor::Start { low, high, modseq } => {
                        folders::start_sync(tx, folder_id, low, high, modseq)
                    }
                    Cursor::Down(low) => folders::extend_down(tx, folder_id, low),
                    Cursor::Up(high) => folders::extend_up(tx, folder_id, high),
                }
            })
            .await?;
        debug!(folder = folder_id, messages = saved.len(), "batch saved");
        self.save_attachment_marks(open, &saved).await
    }

    /// Returns what is known about each of `uids` that still exists.
    async fn essentials(&mut self, open: &Open, uids: &[u32]) -> Result<Vec<NewMessage>> {
        let mut items = ESSENTIALS.to_vec();
        if self.reopen(open).await?.capabilities().has("X-GM-EXT-1") {
            items.push(Item::GmailMessageId);
        }
        let mut found = BTreeMap::new();
        for message in self.fetch(open, uids, &items).await? {
            found.insert(message.uid, message);
        }
        let incomplete = |found: &BTreeMap<u32, imap::Message>| -> Vec<u32> {
            let is_complete = |message: &imap::Message| {
                message.headers.is_some() && message.received_at.is_some()
            };
            let mut uids = uids.to_vec();
            uids.retain(|uid| !found.get(uid).is_some_and(is_complete));
            uids
        };

        // The cursor is about to move past these messages, so nothing would ever ask for them
        // again. Save whatever can be found out.
        let missing = incomplete(&found);
        if !missing.is_empty() {
            let items = [Item::Flags, Item::ReceivedAt, Item::Size];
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

    /// Finds out which messages have attachments. This is separate because servers answer it with
    /// errors more often than anything else. What remains unknown is decided by the body later.
    async fn save_attachment_marks(&mut self, open: &Open, uids: &[u32]) -> Result<()> {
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
            let folder_id = open.folder.id;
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
    let flags = message.flags.unwrap_or_default();
    NewMessage {
        uid: message.uid,
        gm_msgid: message.gmail_message_id,
        message_id_header: headers.message_id,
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
        seen: flags.seen,
        flagged: flags.flagged,
        answered: flags.answered,
        draft: flags.draft,
    }
}

fn json<T: Serialize>(values: &[T]) -> Option<String> {
    let json = || serde_json::to_string(values).expect("plain strings serialize");
    (!values.is_empty()).then(json)
}
