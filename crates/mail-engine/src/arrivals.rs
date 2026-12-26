//! Tells the application about new messages, so that it can notify the user (DESIGN.md sections 4.6
//! and 8). Which messages are new is decided when they are saved, see [`mail_store::arrivals`].

use std::{collections::HashSet, fmt, time::Duration};

use mail_store::{Transaction, accounts, arrivals as stored, messages};
use serde::Serialize;
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use tracing::warn;
use ts_rs::TS;

use crate::{
    Result,
    api::{Api, Mailbox, Person, rows},
};

/// A message that has just arrived in an inbox.
#[derive(Clone, PartialEq, Eq)]
pub struct NewMail {
    pub message_id: i64,
    pub account_id: i64,
    pub from: Option<Person>,
    pub subject: Option<String>,
}

/// Without the content, so that it cannot get into a log by accident.
impl fmt::Debug for NewMail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewMail")
            .field("message_id", &self.message_id)
            .finish_non_exhaustive()
    }
}

/// How new messages are put together. The defaults are for users, others are for tests.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// How long to wait for more after the first one.
    pub collect: Duration,
    /// The shortest time from the end of one notification to the next one.
    pub gap: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            collect: Duration::from_secs(3),
            gap: Duration::from_secs(30),
        }
    }
}

/// What the main window should show after a click on a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailTarget {
    /// The account whose inbox to open, or `null` for all inboxes.
    pub account_id: Option<i64>,
    /// The message to open there, if there is only one.
    pub message_id: Option<i64>,
}

impl MailTarget {
    pub fn of(mails: &[NewMail]) -> Self {
        let first = mails.first().map(|mail| mail.account_id);
        Self {
            account_id: first.filter(|id| mails.iter().all(|mail| mail.account_id == *id)),
            message_id: match mails {
                [mail] => Some(mail.message_id),
                _ => None,
            },
        }
    }
}

impl Api {
    /// Calls `send` with the messages that have arrived, several at once if they come shortly after
    /// each other. Every message is only reported once, also if this process ends before the user
    /// has seen it. Call this only once, in a tokio runtime. It ends with
    /// the engine.
    ///
    /// It has to go on while the user does not want any notifications, or all that has arrived in
    /// the meantime would be reported later.
    pub fn arrivals(
        &self,
        pace: Pace,
        send: impl Fn(Vec<NewMail>) + Send + 'static,
    ) -> JoinHandle<()> {
        let this = self.clone();
        let changes = self.store().subscribe();
        let mut statuses = self.engine().statuses();
        tokio::spawn(async move {
            let mut next = Instant::now();
            loop {
                match this.store().read(stored::is_pending).await {
                    Ok(true) => {
                        sleep_until(next.max(Instant::now() + pace.collect)).await;
                        match this.take_arrivals().await {
                            Ok(mails) if mails.is_empty() => {}
                            Ok(mails) => {
                                send(mails);
                                // Not before, or the time that sending takes would shorten the gap.
                                next = Instant::now() + pace.gap;
                            }
                            Err(error) => warn!(%error, "cannot read the new messages"),
                        }
                    }
                    Ok(false) => {}
                    Err(error) => warn!(%error, "cannot look for new messages"),
                }
                tokio::select! {
                    _ = changes.next() => {}
                    // The engine has ended, so nothing arrives anymore.
                    _ = statuses.wait_for(|_| false) => return,
                }
            }
        })
    }

    async fn take_arrivals(&self) -> Result<Vec<NewMail>> {
        let take = |tx: &Transaction<'_>| Ok((stored::take(tx)?, accounts::list(tx)?));
        let (arrivals, accounts) = self.store().write(take).await?;
        let own: HashSet<_> = accounts
            .iter()
            .flat_map(|account| {
                [
                    account.email.to_lowercase(),
                    account.login_name().to_lowercase(),
                ]
            })
            .collect();
        let mails = arrivals.into_iter().map(|arrival| {
            let from: Option<Vec<Person>> = arrival
                .from_json
                .and_then(|json| serde_json::from_str(&json).ok());
            NewMail {
                message_id: arrival.message_id,
                account_id: arrival.account_id,
                from: from.and_then(|from| from.into_iter().next()),
                subject: arrival.subject,
            }
        });
        let is_own = |mail: &NewMail| {
            let from = mail.from.as_ref();
            from.is_some_and(|from| own.contains(&from.email.to_lowercase()))
        };
        Ok(mails.filter(|mail| !is_own(mail)).collect())
    }

    /// Where a message is in the list of a mailbox, or `None` if it is not there anymore. In a list
    /// of conversations, that is the row of its conversation.
    pub async fn query_position(
        &self,
        mailbox: Mailbox,
        conversations: bool,
        message_id: i64,
    ) -> Result<Option<u32>> {
        let find = move |tx: &Transaction<'_>| {
            let folders = mailbox.folders(tx)?;
            messages::position(tx, &folders, rows(conversations), message_id)
        };
        Ok(self.store().read(find).await?)
    }
}
