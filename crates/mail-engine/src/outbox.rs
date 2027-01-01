//! The outbox as the user sees it. Sending is in [`crate::sender`].

use mail_store::{
    Transaction,
    outbox::{self as stored, Entry, State},
};
use serde::Serialize;
use ts_rs::TS;

use crate::{Account, Error, Result, api::Api, bodies::blocking, drafts::new_message_id};

/// How many seconds before its time a message is mentioned when the application ends.
const SOON: i64 = 24 * 60 * 60;

/// A message that is on its way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEntry {
    pub id: i64,
    pub account_id: i64,
    pub subject: String,
    pub recipients: Vec<String>,
    pub state: OutboxState,
    /// Why it still waits, has failed or is unknown.
    pub code: Option<String>,
    /// How the server explained that, in its own language.
    pub server_text: Option<String>,
    /// The recipients because of whom the server did not take it. This attempt has reached nobody.
    pub rejected: Vec<RejectedRecipient>,
    /// An earlier attempt may have arrived. The user must be warned before it is sent again, and it
    /// must not be called unsent.
    pub may_have_arrived: bool,
    /// When it is tried again, in Unix seconds, if it has to wait.
    pub next_attempt_at: Option<i64>,
    /// When the user wants it to be sent, in Unix seconds, unless that is as soon as possible. After
    /// a failure, it is in the past.
    pub send_at: Option<i64>,
    /// For `unknown`: whether the server saves messages that it sends, so that a missing copy means
    /// something.
    pub saves_itself: bool,
    /// For `unknown`: whether it was searched for already.
    pub was_searched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RejectedRecipient {
    pub address: String,
    pub server_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OutboxState {
    /// It waits for [`OutboxEntry::send_at`]. Nothing is wrong.
    Scheduled,
    Queued,
    Sending,
    /// The last attempt was certainly not sent, see [`OutboxEntry::may_have_arrived`].
    Failed,
    /// Nobody knows whether it was sent. The user has to decide unless it is found.
    Unknown,
    /// It was sent, but the folder for sent messages has no copy.
    Uncopied,
}

fn view(entry: Entry, saves_itself: bool, now: i64) -> Option<OutboxEntry> {
    let state = match entry.state {
        State::Queued if entry.is_scheduled(now) => OutboxState::Scheduled,
        State::Queued => OutboxState::Queued,
        State::Sending => OutboxState::Sending,
        State::Failed => OutboxState::Failed,
        State::Unknown => OutboxState::Unknown,
        State::Uncopied => OutboxState::Uncopied,
        // It needs no more attention.
        State::Sent => return None,
    };
    let may_have_arrived = entry.may_have_arrived;
    let rejected = entry.rejected.into_iter();
    Some(OutboxEntry {
        id: entry.id,
        account_id: entry.account_id,
        subject: entry.subject,
        recipients: entry.recipients,
        state,
        code: entry.last_error,
        server_text: entry.error_text,
        rejected: rejected
            .map(|rejected| RejectedRecipient {
                address: rejected.address,
                server_text: rejected.text,
            })
            .collect(),
        may_have_arrived,
        next_attempt_at: entry.next_attempt_at,
        send_at: entry.send_at,
        saves_itself,
        was_searched: entry.checks > 0,
    })
}

impl Api {
    /// Everything that has not arrived at the server, or needs the user.
    pub async fn query_outbox(&self) -> Result<Vec<OutboxEntry>> {
        let entries = self.store().read(|tx| {
            let mut entries = Vec::new();
            for entry in stored::list(tx)? {
                let saves_itself = stored::saves_itself(tx, entry.account_id)?;
                entries.push((entry, saves_itself));
            }
            Ok(entries)
        });
        let (entries, now) = (entries.await?.into_iter(), self.now());
        let view = |(entry, saves_itself)| view(entry, saves_itself, now);
        Ok(entries.filter_map(view).collect())
    }

    /// How many messages still have to leave this computer, without those that wait for their time.
    pub async fn count_unsent(&self) -> Result<u32> {
        let now = self.now();
        let count = self.store().read(move |tx| stored::count_unsent(tx, now));
        Ok(count.await?)
    }

    /// How many messages should be sent in the next 24 hours, which only happens while the
    /// application runs.
    pub async fn count_scheduled_soon(&self) -> Result<u32> {
        let now = self.now();
        let count = move |tx: &Transaction<'_>| stored::count_scheduled(tx, now, now + SOON);
        Ok(self.store().read(count).await?)
    }

    /// Whether a message is just leaving this computer.
    pub async fn is_sending(&self) -> Result<bool> {
        let list = self.store().read(stored::list).await?;
        Ok(list.iter().any(|entry| entry.state == State::Sending))
    }

    /// Tries to send a message immediately. If an earlier attempt may have arrived, the user must
    /// have agreed, because everybody may get it twice. If only its copy is missing, this tries to
    /// save that.
    pub async fn action_retry_sending(&self, id: i64) -> Result<()> {
        let now = self.now();
        let retry = self.store().write(move |tx| stored::retry(tx, id, now));
        let account_id = retry.await?.ok_or(Error::OutboxChanged)?;
        self.engine().send(account_id);
        self.engine().push([account_id]);
        Ok(())
    }

    /// Sends a message at another time, in Unix seconds. It must still wait, or have failed without
    /// any chance that it has arrived.
    pub async fn action_schedule(&self, id: i64, send_at: i64) -> Result<()> {
        let entry = self.store().read(move |tx| stored::get(tx, id)).await?;
        let entry = entry.ok_or(Error::OutboxChanged)?;
        self.can_schedule(&self.accounts().get(entry.account_id).await?, send_at)?;
        let blobs = self.store().blobs().clone();
        // The user should learn now if its file is damaged. While it waits, it has only one.
        blocking(move || Ok(blobs.read(&entry.blob_key)?)).await?;
        self.reschedule(id, Some(send_at)).await
    }

    /// Sends a message as soon as possible instead of at its time. The same rules apply as for
    /// [`Self::action_schedule`].
    pub async fn action_send_now(&self, id: i64) -> Result<()> {
        self.reschedule(id, None).await
    }

    async fn reschedule(&self, id: i64, send_at: Option<i64>) -> Result<()> {
        let now = self.now();
        let schedule = move |tx: &Transaction<'_>| stored::schedule(tx, id, send_at, now);
        let account_id = self.store().write(schedule).await?;
        self.engine().send(account_id.ok_or(Error::OutboxChanged)?);
        Ok(())
    }

    /// Finds out what would certainly go wrong at that time.
    pub(crate) fn can_schedule(&self, account: &Account, send_at: i64) -> Result<()> {
        if send_at <= self.now() {
            return Err(Error::TimePassed);
        }
        if account.state.needs_login() {
            return Err(Error::LoginRequired);
        }
        Ok(())
    }

    /// Takes a message out of the outbox to change it. Returns the message that shows its draft,
    /// for [`Api::open_draft`].
    pub async fn take_back(&self, id: i64) -> Result<i64> {
        let entry = self.store().read(move |tx| stored::get(tx, id)).await?;
        let account_id = entry.ok_or(Error::OutboxChanged)?.account_id;
        let new_id = new_message_id(&self.accounts().get(account_id).await?);
        let take_back = self
            .store()
            .write(move |tx| stored::take_back(tx, id, &new_id));
        let message_id = take_back.await?.ok_or(Error::OutboxChanged)?;
        self.engine().push([account_id]);
        Ok(message_id)
    }

    /// Records that the user knows that a message with an unknown result was sent.
    pub async fn action_confirm_sent(&self, id: i64) -> Result<()> {
        let now = self.now();
        let confirm = self.store().write(move |tx| {
            let entry = stored::get(tx, id)?;
            match entry.filter(Entry::is_unsettled) {
                Some(_) => stored::sent(tx, id, now),
                None => Ok(None),
            }
        });
        let accounts = confirm.await?.ok_or(Error::OutboxChanged)?;
        self.engine().push(accounts);
        Ok(())
    }

    /// Does without the copy of a message that was sent.
    pub async fn action_dismiss_copy(&self, id: i64) -> Result<()> {
        let dismiss = self.store().write(move |tx| stored::dismiss(tx, id));
        dismiss.await?;
        Ok(())
    }
}
