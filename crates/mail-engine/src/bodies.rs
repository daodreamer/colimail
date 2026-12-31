//! Whole messages: downloading them on request or ahead of time, reading them, and limiting their
//! space.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, SystemTime},
};

use mail_proto::{
    ErrorKind,
    imap::{Connection, ImapError, ImapSession, Item, UidSet},
};
use mail_render::{
    Content, Sender, Unsubscribe, attachment_data, attachments_data, find_unsubscribe,
    parse_content, parse_headers, sender,
};
use mail_store::{
    Store, arrivals,
    bodies::{self, BodyState, Candidate, Headers, Location, NewAttachment, NewBody, Source},
    search::Words,
};
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::{
    Error, Result, Sync,
    accounts::{detached, unix_seconds},
    api::{Person, RecipientsView},
    preferences::Preferences,
    sorting::kind_of,
    sync::{drop_dead, json},
};

const CACHE_LIMIT: u64 = 2 << 30;
/// Files without a reference can belong to a download that is just being saved.
const SWEEP_AGE: Duration = Duration::from_hours(1);
const DEAD_BATCH: usize = 100;

/// The downloaded messages. Clones share them. Nothing here contacts a server; use
/// [`crate::Engine::download`] for that.
#[derive(Clone)]
pub struct Bodies {
    store: Arc<Store>,
    limit: u64,
    /// Two of them would try to delete the same files, which fails on Windows.
    cleaning: Arc<tokio::sync::Mutex<()>>,
}

/// What a message contains, with the IDs of its attachments.
#[derive(Clone, Debug)]
pub struct Body {
    pub text: String,
    /// Not sanitized.
    pub html: Option<String>,
    pub attachments: Vec<bodies::Attachment>,
    pub sender: Sender,
    pub unsubscribe: Option<Unsubscribe>,
    pub recipients: RecipientsView,
}

#[derive(Clone, Debug)]
pub struct AttachmentFile {
    pub account_id: i64,
    pub attachment: bodies::Attachment,
    pub data: Vec<u8>,
}

impl Bodies {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            limit: CACHE_LIMIT,
            cleaning: Arc::default(),
        }
    }

    /// Changes how many bytes all downloaded messages together may take up. The last opened message
    /// is always kept.
    #[must_use]
    pub fn cache_limit(mut self, bytes: u64) -> Self {
        self.limit = bytes;
        self
    }

    /// Reads a message. Returns `None` if it has to be downloaded first.
    pub async fn open(&self, message_id: i64) -> Result<Option<Body>> {
        let parse = |raw: Vec<u8>| {
            let headers = parse_headers(&raw);
            let people = |list: Vec<_>| list.into_iter().map(Person::from).collect();
            let recipients = RecipientsView {
                to: people(headers.to),
                cc: people(headers.cc),
                bcc: people(headers.bcc),
            };
            let sender = sender(&raw);
            let unsubscribe = find_unsubscribe(&raw, &sender);
            (parse_content(&raw), sender, unsubscribe, recipients)
        };
        let read = self.read(message_id, parse).await?;
        let Some((content, sender, unsubscribe, recipients)) = read else {
            return Ok(None);
        };
        let attachments = self
            .store
            .read(move |tx| bodies::attachments(tx, message_id))
            .await?;
        // This is only for the cache, so the user does not have to wait for it.
        let store = Arc::clone(&self.store);
        tokio::spawn(async move {
            let now = unix_seconds(SystemTime::now());
            let touched = store.write(move |tx| bodies::touch(tx, message_id, now));
            if let Err(error) = touched.await {
                warn!(message = message_id, %error, "cannot record the use of a message");
            }
        });
        Ok(Some(Body {
            text: content.text,
            html: content.html,
            attachments,
            sender,
            unsubscribe,
            recipients,
        }))
    }

    /// Reads an attachment. Returns `None` if its message has to be downloaded first.
    pub async fn attachment(&self, attachment_id: i64) -> Result<Option<AttachmentFile>> {
        let attachment = self
            .store
            .read(move |tx| bodies::attachment(tx, attachment_id))
            .await?
            .ok_or(Error::MessageNotFound)?;
        let path = attachment.part_path.clone();
        let extract = move |raw: Vec<u8>| attachment_data(&raw, &path);
        let Some(data) = self.read(attachment.message_id, extract).await? else {
            return Ok(None);
        };
        let data = data.ok_or(Error::MessageNotFound)?;
        Ok(Some(AttachmentFile {
            account_id: self.source(attachment.message_id).await?.account_id,
            attachment,
            data,
        }))
    }

    /// Which attachments of a message these are, in the same order. All of them have to exist.
    pub async fn attachment_list(
        &self,
        message_id: i64,
        ids: Vec<i64>,
    ) -> Result<Vec<bodies::Attachment>> {
        let read = self
            .store
            .read(move |tx| bodies::attachments(tx, message_id));
        let mut known: HashMap<_, _> = read.await?.into_iter().map(|it| (it.id, it)).collect();
        let found = ids.iter().map(|id| known.remove(id));
        found.collect::<Option<_>>().ok_or(Error::MessageNotFound)
    }

    /// Reads several attachments of a message. Returns `None` if it has to be downloaded first.
    pub async fn attachments(
        &self,
        message_id: i64,
        ids: Vec<i64>,
    ) -> Result<Option<Vec<AttachmentFile>>> {
        let list = self.attachment_list(message_id, ids).await?;
        let paths: Vec<_> = list.iter().map(|file| file.part_path.clone()).collect();
        let extract = move |raw: Vec<u8>| attachments_data(&raw, &paths);
        let Some(data) = self.read(message_id, extract).await? else {
            return Ok(None);
        };
        let data = data.ok_or(Error::MessageNotFound)?;
        let account_id = self.source(message_id).await?.account_id;
        let files = list.into_iter().zip(data);
        let file = |(attachment, data)| AttachmentFile {
            account_id,
            attachment,
            data,
        };
        Ok(Some(files.map(file).collect()))
    }

    /// Takes a downloaded message apart. Returns `None` if it has to be downloaded first.
    pub(crate) async fn parse<T: Send + 'static>(
        &self,
        message_id: i64,
        work: impl FnOnce(Vec<u8>) -> T + Send + 'static,
    ) -> Result<Option<T>> {
        self.read(message_id, work).await
    }

    /// Reads the file of a message and passes it to `work`, on a blocking thread.
    async fn read<T: Send + 'static>(
        &self,
        message_id: i64,
        work: impl FnOnce(Vec<u8>) -> T + Send + 'static,
    ) -> Result<Option<T>> {
        let key = self
            .store
            .read(move |tx| bodies::blob_key(tx, message_id))
            .await?;
        let Some(key) = key else {
            return Ok(None);
        };
        let blobs = self.store.blobs().clone();
        let file = key.clone();
        match blocking(move || Ok(work(blobs.read(&file)?))).await {
            Ok(value) => Ok(Some(value)),
            Err(Error::Store(mail_store::Error::BlobUnreadable)) => {
                // The server still has it.
                warn!(message = message_id, "the file of a message is unreadable");
                self.store
                    .write(move |tx| bodies::forget(tx, message_id, &key))
                    .await?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn source(&self, message_id: i64) -> Result<Source> {
        let source = self.store.read(move |tx| bodies::source(tx, message_id));
        source.await?.ok_or(Error::MessageNotFound)
    }

    /// Returns the message of an account to download ahead of time. Up to three quarters of the
    /// cache are used for that, so that opened messages stay for a while.
    pub(crate) async fn next_ahead(
        &self,
        account_id: i64,
        excluded: HashSet<i64>,
    ) -> Result<Option<Candidate>> {
        let limit = i64::try_from(self.limit / 4 * 3).unwrap_or(i64::MAX);
        let now = unix_seconds(SystemTime::now());
        let read = self.store.read(move |tx| {
            bodies::next_missing(tx, account_id, limit, now, |id| excluded.contains(&id))
        });
        Ok(read.await?)
    }

    /// Returns the new message of an account to download first, because the user is only told about
    /// it when its text has shown that it is no promotion.
    pub(crate) async fn next_unsorted(
        &self,
        account_id: i64,
        excluded: HashSet<i64>,
    ) -> Result<Option<Candidate>> {
        let limit = i64::try_from(self.limit / 4 * 3).unwrap_or(i64::MAX);
        let read = self.store.read(move |tx| {
            if !Preferences::read(tx)?.sort_promotions {
                return Ok(None);
            }
            arrivals::next_unsorted(tx, account_id, limit, |id| excluded.contains(&id))
        });
        Ok(read.await?)
    }

    /// Keeps a message that was downloaded. See [`bodies::save`] for `used_at`.
    async fn save(&self, message_id: i64, raw: Vec<u8>, used_at: i64) -> Result<()> {
        let this = self.clone();
        // Without this, a caller that stops waiting would leave a file that nobody knows.
        detached(async move {
            let blobs = this.store.blobs().clone();
            let body = blocking(move || {
                let mut body = describe(&raw);
                body.blob_key = blobs.write(&raw)?;
                Ok(body)
            })
            .await?;
            let key = body.blob_key.clone();
            let is_saved = this
                .store
                .write(move |tx| bodies::save(tx, message_id, &body, used_at))
                .await?;
            if !is_saved {
                let blobs = this.store.blobs().clone();
                blocking(move || Ok(blobs.remove(&key)?)).await?;
                return Err(Error::MessageNotFound);
            }
            debug!(message = message_id, "message downloaded");
            if let Err(error) = this.clean().await {
                warn!(%error, "cannot clean up downloaded messages");
            }
            Ok(())
        })
        .await
    }

    /// Enforces the limit, and deletes the files of messages that do not exist.
    pub async fn clean(&self) -> Result<()> {
        let _guard = self.cleaning.lock().await;
        let limit = i64::try_from(self.limit).unwrap_or(i64::MAX);
        let forgotten = self.store.write(move |tx| bodies::shrink(tx, limit));
        let forgotten = forgotten.await?;
        if forgotten > 0 {
            debug!(messages = forgotten, "the cache was full");
        }
        loop {
            let dead = self
                .store
                .read(|tx| bodies::dead_blobs(tx, DEAD_BATCH))
                .await?;
            let is_last = dead.len() < DEAD_BATCH;
            if !dead.is_empty() {
                let blobs = self.store.blobs().clone();
                let removed = blocking(move || {
                    for key in &dead {
                        blobs.remove(key)?;
                    }
                    Ok(dead)
                });
                let removed = removed.await?;
                self.store
                    .write(move |tx| bodies::blobs_removed(tx, &removed))
                    .await?;
            }
            if is_last {
                return Ok(());
            }
        }
    }

    /// Deletes files that no message refers to, which only a crash can leave behind.
    pub(crate) async fn sweep(&self) -> Result<()> {
        let used = self.store.read(bodies::used_blobs).await?;
        let blobs = self.store.blobs().clone();
        let removed = blocking(move || {
            let used: HashSet<_> = used.into_iter().collect();
            Ok(blobs.sweep(SWEEP_AGE, |key| used.contains(key))?)
        });
        let removed = removed.await?;
        if removed > 0 {
            debug!(files = removed, "files without a message removed");
        }
        Ok(())
    }
}

fn describe(raw: &[u8]) -> NewBody {
    let content: Content = parse_content(raw);
    let headers = parse_headers(raw);
    let size = |size: usize| i64::try_from(size).unwrap_or(i64::MAX);
    NewBody {
        blob_key: String::new(),
        blob_size: size(raw.len()),
        words: Words::new(&content.searchable_text()),
        preview: content.preview(),
        has_attachments: content.has_attachments(),
        kind: Some(kind_of(raw).0),
        is_bulk: Some(headers.is_bulk),
        headers: Headers {
            message_id_header: headers.message_id,
            in_reply_to: headers.in_reply_to,
            references_json: json(&headers.references),
            subject: headers.subject,
            from_json: json(&headers.from),
            to_json: json(&headers.to),
            cc_json: json(&headers.cc),
        },
        attachments: content
            .attachments
            .into_iter()
            .map(|attachment| NewAttachment {
                part_path: attachment.path,
                filename: attachment.filename,
                mime_type: attachment.mime_type,
                size: size(attachment.size),
                content_id: attachment.content_id,
                is_inline: attachment.is_inline,
            })
            .collect(),
    }
}

/// Runs work that takes long or waits for the disk. Panics become errors, because this parses
/// untrusted messages.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => Err(Error::Panicked),
        Err(_) => Err(Error::ShuttingDown),
    }
}

/// Why a message is downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Opened,
    /// Nobody has asked for it yet.
    Ahead,
}

/// Downloads the messages of one account, over a connection of its own.
pub(crate) struct Downloader<'a> {
    sync: &'a Sync,
    bodies: &'a Bodies,
    account_id: i64,
    connection: Option<Connection>,
    last_used: Instant,
    /// The folder that is open, with its UIDVALIDITY.
    selected: Option<(String, u32)>,
}

impl<'a> Downloader<'a> {
    pub(crate) fn new(sync: &'a Sync, bodies: &'a Bodies, account_id: i64) -> Self {
        Self {
            sync,
            bodies,
            account_id,
            connection: None,
            last_used: Instant::now(),
            selected: None,
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    pub(crate) fn last_used(&self) -> Instant {
        self.last_used
    }

    pub(crate) fn disconnect(&mut self) {
        self.connection = None;
    }

    /// Downloads a message, unless that has already happened.
    pub(crate) async fn fetch(&mut self, message_id: i64, reason: Reason) -> Result<()> {
        let source = self.bodies.source(message_id).await?;
        if source.state == BodyState::Downloaded {
            return Ok(());
        }
        drop_dead(&mut self.connection, self.last_used).await;
        let mut failure = Error::MessageNotFound;
        for location in &source.locations {
            let is_reused = self.connection.is_some();
            let is_open = self.has_open(location);
            let mut result = self.fetch_from(location).await;
            if is_reused && matches!(&result, Err(error) if error.kind() == ErrorKind::Retry) {
                // Servers may close a connection at any time. That says nothing about a new one.
                self.disconnect();
                result = self.fetch_from(location).await;
            } else if is_open && matches!(result, Ok(None)) {
                // What has arrived since the folder was opened may only be there once it is opened
                // again.
                self.selected = None;
                result = self.fetch_from(location).await;
            }
            match result {
                Ok(Some(raw)) => {
                    let now = unix_seconds(SystemTime::now());
                    let used_at = match reason {
                        Reason::Opened => now,
                        // Otherwise the oldest messages, which arrive last, would stay the longest.
                        Reason::Ahead => now.min(source.received_at),
                    };
                    return self.bodies.save(message_id, raw, used_at).await;
                }
                // It was moved or deleted, and the next sync will notice.
                Ok(None) => {}
                // Another folder may work.
                Err(error) if error.kind() == ErrorKind::Permanent => failure = error,
                Err(error) => return Err(error),
            }
        }
        Err(failure)
    }

    fn has_open(&self, location: &Location) -> bool {
        let is_usable = self.connection.as_ref().is_some_and(Connection::is_usable);
        let selected = self.selected.as_ref();
        is_usable && selected.is_some_and(|(name, _)| *name == location.remote_name)
    }

    /// Returns `None` if the message is not there.
    async fn fetch_from(&mut self, location: &Location) -> Result<Option<Vec<u8>>> {
        if self.connection.as_ref().is_none_or(|c| !c.is_usable()) {
            self.selected = None;
            self.connection = Some(self.sync.connect(self.account_id).await?);
            self.last_used = Instant::now();
        }
        let connection = self.connection.as_mut().expect("set above");
        let is_open = |(name, _): &(String, u32)| *name == location.remote_name;
        let uid_validity = match self.selected.take().filter(is_open) {
            Some((_, uid_validity)) => uid_validity,
            None => connection.select(&location.remote_name).await?.uid_validity,
        };
        self.selected = Some((location.remote_name.clone(), uid_validity));
        if uid_validity != location.uid_validity {
            // The UID belongs to another message.
            return Ok(None);
        }
        let uid = UidSet::from_uids([location.uid]).ok_or(Error::MessageNotFound)?;
        let messages = connection.fetch(&uid, &[Item::Body]).await?;
        self.last_used = Instant::now();
        match messages.into_iter().next() {
            Some(message) => match message.body {
                Some(body) => Ok(Some(body)),
                // It exists, but the server does not send it.
                None => Err(ImapError::InvalidResponse.into()),
            },
            None => Ok(None),
        }
    }
}
