//! The outbox as the user sees it (DESIGN.md sections 5 and 8). Sending is in [`crate::sender`],
//! and what follows after that is a part of the sync.

use std::time::SystemTime;

use mail_store::outbox::{self as stored, Entry, State};
use serde::Serialize;
use ts_rs::TS;

use crate::{Error, Result, accounts::unix_seconds, api::Api, drafts::new_message_id};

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
    /// An earlier attempt may have arrived. Then the user must be warned before it is sent again,
    /// and nobody can say that it was not sent.
    pub may_have_arrived: bool,
    /// When it is tried again, in Unix seconds, if it has to wait.
    pub next_attempt_at: Option<i64>,
    /// For `unknown`: whether the server saves messages that it sends, so that not to find one
    /// means something.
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
    Queued,
    Sending,
    /// The last attempt was certainly not sent, see [`OutboxEntry::may_have_arrived`].
    Failed,
    /// Nobody knows whether it was sent. The user has to decide unless it is found.
    Unknown,
    /// It was sent, but the folder for sent messages has no copy.
    Uncopied,
}

fn view(entry: Entry, saves_itself: bool) -> Option<OutboxEntry> {
    let state = match entry.state {
        State::Queued => OutboxState::Queued,
        State::Sending => OutboxState::Sending,
        State::Failed => OutboxState::Failed,
        State::Unknown => OutboxState::Unknown,
        State::Uncopied => OutboxState::Uncopied,
        // Nobody has to care about it anymore.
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
        saves_itself,
        was_searched: entry.checks > 0,
    })
}

fn now() -> i64 {
    unix_seconds(SystemTime::now())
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
        let entries = entries.await?.into_iter();
        Ok(entries.filter_map(|(e, saves)| view(e, saves)).collect())
    }

    /// How many messages still have to leave this computer.
    pub async fn count_unsent(&self) -> Result<u32> {
        Ok(self.store().read(stored::count_unsent).await?)
    }

    /// Whether a message is just leaving this computer.
    pub async fn is_sending(&self) -> Result<bool> {
        let list = self.store().read(stored::list).await?;
        Ok(list.iter().any(|entry| entry.state == State::Sending))
    }

    /// Tries to send a message now. The user must have agreed to that if an earlier attempt may have
    /// arrived, because everybody may get it twice then. If it was sent and only lacks
    /// its copy, this tries to save that.
    pub async fn action_retry_sending(&self, id: i64) -> Result<()> {
        let retry = self.store().write(move |tx| stored::retry(tx, id, now()));
        let account_id = retry.await?.ok_or(Error::OutboxChanged)?;
        self.engine().send(account_id);
        self.engine().push([account_id]);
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

    /// Records that the user knows that a message was sent of which an attempt may have arrived.
    pub async fn action_confirm_sent(&self, id: i64) -> Result<()> {
        let confirm = self.store().write(move |tx| {
            let entry = stored::get(tx, id)?;
            match entry.filter(Entry::is_unsettled) {
                Some(_) => stored::sent(tx, id, now()),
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
