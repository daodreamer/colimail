//! Uploads drafts and deletes their old versions (DESIGN.md section 5).
//!
//! Whether an upload has worked is not decided by the answer to it, but by finding the draft in its
//! folder. So it does not matter if the answer is lost or this process ends at any moment.

use std::time::{Duration, SystemTime};

use mail_proto::{
    ErrorKind,
    imap::{Connection, Flags, ImapError, ImapSession, UidSet},
};
use mail_store::{
    Transaction,
    drafts::{Copy, Next},
    folder_changes,
    folders::Folder,
    messages, operations,
};
use tracing::{debug, warn};

use super::{MAX_CHANGE_ATTEMPTS, Pushed, Run, drop_dead, stored_drafts, unless_refused};
use crate::{Error, Result, accounts::unix_seconds, bodies::blocking, compose::random_id, drafts};

/// After the server has refused a draft, it is only tried again if the draft changes, or after this
/// time. The user may have made space there.
pub(super) const REFUSED_PAUSE: Duration = Duration::from_hours(1);
/// The code for a draft that only stays on this computer because of its size.
const TOO_LARGE: &str = "too_large_for_folder";
/// Counts as so many attempts for the pause between two searches for an upload.
const SEARCH_PAUSE: u32 = 3;

impl Run<'_> {
    /// Does the next thing about drafts. Problems with a draft are handled here, as in
    /// [`Run::push`].
    pub(super) async fn push_draft(&mut self) -> Result<Pushed> {
        let store = &self.sync.store;
        let account_id = self.account_id;
        if !store
            .read(move |tx| stored_drafts::is_waiting(tx, account_id))
            .await?
        {
            return Ok(Pushed::Nothing);
        }
        let now = unix_seconds(SystemTime::now());
        let pace = self.sync.pace();
        let next = store.write(move |tx| {
            let before = operations::is_waiting(tx, account_id)?;
            let next = stored_drafts::next(tx, account_id, now, pace)?;
            Ok((next, !before && operations::is_waiting(tx, account_id)?))
        });
        let (next, has_new_folder) = next.await?;
        if has_new_folder {
            // It has to be created first.
            return Ok(Pushed::Done);
        }
        let next = match next {
            Next::Nothing => return Ok(Pushed::Nothing),
            Next::Later(time) => return Ok(Pushed::Later(time)),
            next => next,
        };
        drop_dead(&mut self.connection, self.last_used).await;
        self.connection().await?;
        let lifetime = self.sync.list_lifetime;
        if self.listed_at.is_none_or(|time| time.elapsed() > lifetime) {
            self.update_folders().await?;
            self.touch();
            return Ok(Pushed::Done);
        }
        match next {
            Next::Nothing | Next::Later(_) => {}
            Next::Seek { draft_id, folder } => {
                let next_attempt = self.next_attempt(SEARCH_PAUSE);
                let begin = move |tx: &Transaction<'_>| {
                    stored_drafts::begin_search(tx, draft_id, next_attempt)
                };
                self.sync.store.write(begin).await?;
                self.check(folder).await?;
            }
            Next::Upload {
                draft_id,
                folder,
                attempts,
            } => self.upload(draft_id, &folder, attempts).await?,
            Next::Remove { copy, folder } => self.remove_copy(copy, &folder).await?,
        }
        self.touch();
        Ok(Pushed::Done)
    }

    pub(super) fn touch(&mut self) {
        self.last_used = tokio::time::Instant::now();
    }

    async fn upload(&mut self, draft_id: i64, folder: &Folder, attempts: u32) -> Result<()> {
        let result = self.open(folder).await;
        let open = unless_refused(result, folder)?;
        if let Some(open) = &open
            && folder.uid_validity.is_some()
            && open.folder.uid_validity != folder.uid_validity
        {
            // An earlier version has to be found again first.
            self.check_soon(vec![open.folder.clone()]);
            return Ok(());
        }
        // Only now, so that being offline does not count as an attempt.
        let revision = random_id();
        let next_attempt = self.next_attempt(attempts);
        let (id, folder_id, now) = (draft_id, folder.id, unix_seconds(SystemTime::now()));
        let new = revision.clone();
        let begun = self.sync.store.write(move |tx| {
            let begun = stored_drafts::begin_upload(tx, id, folder_id, &new, now, next_attempt)?;
            let message = begun.as_ref().and_then(|whole| whole.draft.message_id);
            let rows = messages::rows(tx, &message.into_iter().collect::<Vec<_>>())?;
            let is_flagged = rows.iter().any(|row| row.flags.flagged);
            let sizes = stored_drafts::sizes(tx, id)?;
            Ok(begun.map(|whole| (whole, is_flagged, sizes)))
        });
        let Some((whole, is_flagged, sizes)) = begun.await? else {
            return Ok(());
        };
        if open.is_none() {
            return self.refuse(revision, "server_error").await;
        }
        let account = self.sync.accounts.get(self.account_id).await?;
        let announced = self.connection().await?.capabilities().append_limit();
        // A server that does not say takes about what it lets the user send.
        let limit = announced.unwrap_or_else(|| drafts::max_size(&account));
        if drafts::is_surely_above(drafts::message_size(&sizes), limit) {
            return self.refuse(revision, TOO_LARGE).await;
        }
        let blobs = self.sync.store.blobs().clone();
        let mark = revision.clone();
        let build = move || drafts::build_draft(whole, &account, &blobs, &mark, now);
        let raw = match blocking(build).await {
            Ok(raw) => raw,
            Err(error) => {
                warn!(draft = draft_id, %error, "cannot build a draft");
                return self.refuse(revision, error.code()).await;
            }
        };
        if raw.len() as u64 > limit {
            return self.refuse(revision, TOO_LARGE).await;
        }
        let flags = Flags {
            seen: true,
            draft: true,
            flagged: is_flagged,
            ..Flags::default()
        };
        let name = &folder.remote_name;
        let connection = self.connection().await?;
        let appended = connection.append(name, flags, Some(now), &raw).await;
        let error = match appended {
            Err(error) => error,
            Ok(place) => {
                debug!(draft = draft_id, "draft uploaded");
                self.has_uploaded = true;
                let uid_validity = open.map(|open| open.selected.uid_validity);
                let place = place.filter(|(validity, _)| Some(*validity) == uid_validity);
                let uid = place.map(|(_, uid)| uid);
                let record =
                    move |tx: &Transaction<'_>| stored_drafts::appended(tx, &revision, uid, now);
                self.sync.store.write(record).await?;
                return self.check(folder.clone()).await;
            }
        };
        let kind = error.kind();
        let is_refused = matches!(error, ImapError::Refused(_));
        let error = Error::from(error);
        warn!(draft = draft_id, %error, "cannot upload a draft");
        if is_refused && kind == ErrorKind::Permanent {
            if self.names_have_changed().await? {
                let now = unix_seconds(SystemTime::now());
                return self.refuse_until(revision, error.code(), now).await;
            }
            return self.refuse(revision, error.code()).await;
        }
        if is_refused {
            // The server only wants to be left alone for a while.
            return self
                .refuse_until(revision, error.code(), next_attempt)
                .await;
        }
        // It may have arrived.
        if self.connection.as_ref().is_some_and(Connection::is_usable) {
            Ok(())
        } else {
            Err(error)
        }
    }

    async fn refuse(&mut self, revision: String, code: &'static str) -> Result<()> {
        let time = unix_seconds(SystemTime::now()) + REFUSED_PAUSE.as_secs().cast_signed();
        self.refuse_until(revision, code, time).await
    }

    async fn refuse_until(
        &mut self,
        revision: String,
        code: &'static str,
        next_attempt: i64,
    ) -> Result<()> {
        let refuse =
            move |tx: &Transaction<'_>| stored_drafts::refused(tx, &revision, code, next_attempt);
        Ok(self.sync.store.write(refuse).await?)
    }

    /// Records which uploads were not found although the folder was just checked.
    pub(super) async fn stop_seeking(&mut self, folder: &Folder) -> Result<()> {
        let (store, id) = (&self.sync.store, folder.id);
        if store
            .read(move |tx| stored_drafts::is_seeking(tx, id))
            .await?
        {
            let now = unix_seconds(SystemTime::now());
            store
                .write(move |tx| stored_drafts::sought(tx, id, now))
                .await?;
        }
        Ok(())
    }

    /// Deletes a version of a draft that is not needed anymore.
    async fn remove_copy(&mut self, copy: Copy, folder: &Folder) -> Result<()> {
        let result = self.open(folder).await;
        let open = unless_refused(result, folder)?;
        if open
            .as_ref()
            .is_some_and(|open| open.folder.uid_validity != folder.uid_validity)
        {
            self.check_soon(open.map(|open| open.folder).into_iter().collect());
            return Ok(());
        }
        let next_attempt = self.next_attempt(copy.attempts);
        let begin =
            move |tx: &Transaction<'_>| stored_drafts::begin_removal(tx, copy.id, next_attempt);
        if !self.sync.store.write(begin).await? {
            return Ok(());
        }
        if copy.attempts >= MAX_CHANGE_ATTEMPTS || open.is_none() {
            return self.keep_copy(copy, folder).await;
        }
        let error = match self.send_removal(copy, folder).await {
            Ok(true) => {
                debug!(folder = folder.id, "old version of a draft deleted");
                let id = folder.id;
                let remove = move |tx: &Transaction<'_>| messages::remove(tx, id, &[copy.uid]);
                return Ok(self.sync.store.write(remove).await?);
            }
            Ok(false) => return self.keep_copy(copy, folder).await,
            Err(error) => error,
        };
        warn!(folder = folder.id, %error, "cannot delete an old version of a draft");
        if error.kind() == ErrorKind::Permanent && matches!(error, Error::Imap(_)) {
            if self.names_have_changed().await? {
                return Ok(());
            }
            return self.keep_copy(copy, folder).await;
        }
        if self.connection.as_ref().is_some_and(Connection::is_usable) {
            Ok(())
        } else {
            Err(error)
        }
    }

    /// Deletes a message from its folder, which is open. Returns `false` if it should stay there.
    async fn send_removal(&mut self, copy: Copy, folder: &Folder) -> Result<bool> {
        let uids = UidSet::from_uids([copy.uid]).expect("there is one");
        let account_id = self.account_id;
        let find = move |tx: &Transaction<'_>| folder_changes::trash(tx, account_id);
        let trash = self.sync.store.read(find).await?;
        let trash = trash.filter(|trash| trash.id != folder.id);
        let connection = self.connection().await?;
        if connection.existing_uids(&uids).await?.is_empty() {
            return Ok(true);
        }
        // Gmail may only take away the label otherwise, which leaves the message in all mail.
        let is_gmail = connection.capabilities().has("X-GM-EXT-1");
        let trash = match trash {
            Some(trash) if copy.is_foreign || is_gmail => trash,
            // Nobody has agreed to lose what only the other program could write.
            None if copy.is_foreign => return Ok(false),
            _ => {
                connection.delete(&uids).await?;
                return Ok(true);
            }
        };
        if !connection.capabilities().has("MOVE") {
            if !copy.is_copied {
                connection.copy_to(&uids, &trash.remote_name).await?;
                let record = move |tx: &Transaction<'_>| stored_drafts::copied(tx, copy.id);
                self.sync.store.write(record).await?;
            }
            self.connection().await?.delete(&uids).await?;
            self.check_soon(vec![trash]);
            return Ok(true);
        }
        let moved = connection.move_to(&uids, &trash.remote_name).await?;
        if !copy.is_foreign
            && let Some(moved) = moved
            && let Some(uids) = UidSet::from_uids(moved.uids.iter().map(|(_, new)| *new))
        {
            // Versions of our own are of no use to anybody. If this fails, Gmail deletes it later.
            let selected = connection.select(&trash.remote_name).await?;
            if selected.uid_validity == moved.uid_validity {
                let _ = connection.delete(&uids).await;
            }
        }
        self.check_soon(vec![trash]);
        Ok(true)
    }

    /// Shows a message again that cannot be deleted.
    async fn keep_copy(&mut self, copy: Copy, folder: &Folder) -> Result<()> {
        let forget = move |tx: &Transaction<'_>| stored_drafts::forget_copy(tx, copy.id);
        self.sync.store.write(forget).await?;
        self.check_soon(vec![folder.clone()]);
        Ok(())
    }
}
