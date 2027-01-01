//! What is left to do on the mail server after sending a message: finding out whether one with an
//! unknown result was sent, saving a copy, and marking the original. Whatever goes wrong here, the
//! message is not sent again.

use std::time::Duration;

use mail_proto::{
    ErrorKind,
    imap::{self, Connection, Flags, ImapError, ImapSession, UidSet},
};
use mail_render::with_bcc;
use mail_store::{
    Transaction,
    drafts::OriginKind,
    outbox::{self, Entry, Mark, Next, NextMark, Reason, State},
};
use tracing::{debug, warn};

use super::{MAX_CHANGE_ATTEMPTS, Pushed, Run, drop_dead, unless_refused};
use crate::{Error, Result, bodies::blocking};

/// The longest pause between two searches.
const MAX_PAUSE: Duration = Duration::from_hours(1);
/// How long to wait for the copy of a provider that saves one itself. It is only missing for so
/// long if the user has hidden the folder or deleted the message.
const PATIENCE: Duration = Duration::from_hours(1);

fn seconds(duration: Duration) -> i64 {
    duration.as_secs().cast_signed()
}

impl Run<'_> {
    /// Does the next thing about messages that were sent, or may have been. Errors are as in
    /// [`Run::push`].
    pub(super) async fn push_outbox(&mut self) -> Result<Pushed> {
        let (id, now) = (self.account_id, self.sync.clock.now());
        let longest = seconds(MAX_PAUSE);
        let find = self.sync.store.read(move |tx| {
            let check = outbox::next_check(tx, id, now, longest)?;
            Ok((outbox::next_mark(tx, id, now, longest)?, check))
        });
        let (mark, check) = find.await?;
        let later = match (&mark, &check) {
            (NextMark::Now(_), _) | (_, Next::Now(_)) => None,
            (NextMark::Later(a), Next::Later(b)) => Some(Pushed::Later(*a.min(b))),
            (NextMark::Later(time), _) | (_, Next::Later(time)) => Some(Pushed::Later(*time)),
            (NextMark::Nothing, _) => Some(Pushed::Nothing),
        };
        if let Some(later) = later {
            return Ok(later);
        }
        drop_dead(&mut self.connection, self.last_used).await;
        self.connection().await?;
        let lifetime = self.sync.list_lifetime;
        if self.listed_at.is_none_or(|time| time.elapsed() > lifetime) {
            self.update_folders().await?;
            self.touch();
            return Ok(Pushed::Done);
        }
        // First, because it is quick.
        if let NextMark::Now(mark) = mark {
            self.mark(&mark).await?;
        } else if let Next::Now(entry) = check {
            self.look_for(&entry).await?;
        }
        self.touch();
        Ok(Pushed::Done)
    }

    async fn mark(&mut self, mark: &Mark) -> Result<()> {
        let result = self.open(&mark.folder).await;
        let open = unless_refused(result, &mark.folder)?;
        let (id, next_attempt) = (mark.id, self.next_attempt(mark.attempts));
        let begin = move |tx: &Transaction<'_>| outbox::begin_mark(tx, id, next_attempt);
        self.sync.store.write(begin).await?;
        if let Some(open) = &open
            && open.folder.uid_validity != mark.folder.uid_validity
        {
            self.check_soon(vec![open.folder.clone()]);
            return Ok(());
        }
        let flag = match mark.kind {
            OriginKind::Answered => imap::Flag::Answered,
            OriginKind::Forwarded => imap::Flag::Forwarded,
        };
        let is_possible = open.is_some_and(|open| open.selected.keeps(flag));
        if !is_possible || mark.attempts >= MAX_CHANGE_ATTEMPTS {
            debug!(folder = mark.folder.id, "the server does not keep a mark");
            return self.end_mark(mark, false).await;
        }
        let uids = UidSet::from_uids([mark.uid]).expect("there is one");
        let connection = self.connection().await?;
        let Err(error) = connection.set_flag(&uids, flag, true).await else {
            return self.end_mark(mark, true).await;
        };
        warn!(folder = mark.folder.id, %error, "cannot mark a message");
        if error.kind() == ErrorKind::Permanent {
            return self.end_mark(mark, false).await;
        }
        self.unless_lost(error)
    }

    async fn end_mark(&mut self, mark: &Mark, is_set: bool) -> Result<()> {
        let mark = mark.clone();
        let end = move |tx: &Transaction<'_>| outbox::end_mark(tx, &mark, is_set);
        Ok(self.sync.store.write(end).await?)
    }

    /// Only passes an error on if the connection is unusable.
    fn unless_lost(&self, error: ImapError) -> Result<()> {
        if self.connection.as_ref().is_some_and(Connection::is_usable) {
            Ok(())
        } else {
            Err(error.into())
        }
    }

    /// Looks for a message on the server, and saves the copy if there is none.
    async fn look_for(&mut self, entry: &Entry) -> Result<()> {
        let (id, account_id) = (entry.id, self.account_id);
        // Also if it waits to be sent again, or that has failed.
        let is_unsettled = entry.state != State::Sent;
        // Not earlier, so that being offline does not make the pauses longer.
        let first = self.sync.copy_pause.max(Duration::from_secs(1));
        let pause = first.saturating_mul(1 << entry.checks.min(20));
        let now = self.sync.clock.now();
        let next = now + seconds(pause.min(MAX_PAUSE));
        let begin = self.sync.store.write(move |tx| {
            outbox::begin_check(tx, id, next)?;
            Ok((
                outbox::places(tx, account_id, is_unsettled)?,
                outbox::saves_itself(tx, account_id)?,
            ))
        });
        let (places, saves_itself) = begin.await?;
        for folder in places {
            self.check(folder).await?;
            let is_there = move |tx: &Transaction<'_>| outbox::is_there(tx, id, is_unsettled);
            if self.sync.store.read(is_there).await? {
                debug!(entry = id, "a message that was sent was found");
                let now = self.sync.clock.now();
                let accounts = self.sync.store.write(move |tx| {
                    if is_unsettled {
                        // If it was only in the inbox, there may be no copy yet.
                        return Ok(outbox::sent(tx, id, now)?.unwrap_or_default());
                    }
                    outbox::finish(tx, id)?;
                    Ok(Vec::new())
                });
                let accounts = accounts.await?;
                self.others.extend(accounts);
                return Ok(());
            }
        }
        if is_unsettled {
            // Not to find it proves nothing.
            return Ok(());
        }
        let age = self.sync.clock.now() - entry.changed_at;
        if saves_itself {
            if age > seconds(PATIENCE) {
                debug!(entry = id, "the copy of the provider was not found");
                let finish = move |tx: &Transaction<'_>| outbox::finish(tx, id);
                self.sync.store.write(finish).await?;
            }
            return Ok(());
        }
        // The server gets a moment to do it itself, and so does our own copy after a lost answer.
        if entry.checks > 0 && age >= seconds(self.sync.copy_pause) {
            self.save_copy(entry).await?;
        }
        Ok(())
    }

    async fn save_copy(&mut self, entry: &Entry) -> Result<()> {
        let (id, account_id) = (entry.id, self.account_id);
        let now = self.sync.clock.now();
        let find = self.sync.store.write(move |tx| {
            let folder = outbox::folder(tx, account_id, now)?;
            let is_ready = match &folder {
                Some(folder) => outbox::is_ready(tx, folder.id)?,
                None => false,
            };
            Ok((folder, is_ready))
        });
        let (folder, is_ready) = find.await?;
        let Some(folder) = folder else {
            return self.give_up_copy(id, Reason::new("no_sent_folder")).await;
        };
        if !is_ready {
            // It is created next.
            return Ok(());
        }
        let blobs = self.sync.store.blobs().clone();
        let (key, bcc) = (entry.blob_key.clone(), entry.bcc.clone());
        let read = blocking(move || {
            let raw = blobs.read(&key)?;
            Ok(with_bcc(&String::from_utf8_lossy(&raw), &bcc))
        });
        let raw = match read.await {
            Ok(raw) => raw,
            Err(error) => return self.give_up_copy(id, Reason::new(error.code())).await,
        };
        let flags = Flags {
            seen: true,
            ..Flags::default()
        };
        let name = &folder.remote_name;
        let connection = self.connection().await?;
        let appended = connection.append(name, flags, Some(entry.changed_at), &raw);
        let error = match appended.await {
            Ok(_) => {
                debug!(entry = id, "copy of a sent message saved");
                let finish = move |tx: &Transaction<'_>| outbox::finish(tx, id);
                self.sync.store.write(finish).await?;
                return self.check(folder).await;
            }
            Err(error) => error,
        };
        warn!(entry = id, %error, "cannot save the copy of a sent message");
        let is_refused =
            matches!(error, ImapError::Refused(_)) && error.kind() == ErrorKind::Permanent;
        if is_refused || entry.checks >= MAX_CHANGE_ATTEMPTS {
            if self.names_have_changed().await? {
                return Ok(());
            }
            let error = Error::from(error);
            let reason = Reason {
                text: error.server_text().map(str::to_owned),
                ..Reason::new(error.code())
            };
            return self.give_up_copy(id, reason).await;
        }
        self.unless_lost(error)
    }

    async fn give_up_copy(&mut self, id: i64, reason: Reason) -> Result<()> {
        warn!(entry = id, code = reason.code, "a sent message has no copy");
        let now = self.sync.clock.now();
        let give_up = move |tx: &Transaction<'_>| outbox::give_up_copy(tx, id, &reason, now);
        Ok(self.sync.store.write(give_up).await?)
    }
}
