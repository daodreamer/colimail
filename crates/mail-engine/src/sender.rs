//! Sends the messages in the outbox of an account (DESIGN.md section 5).
//!
//! Nothing here may send a message twice. So the outbox says that a message is being sent before
//! its first byte leaves. If the result is lost after that, whether by the network, by an error or
//! because this process ends, the message is [unknown](outbox::State::Unknown) and stays that way
//! until it is found on the server or the user decides.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use mail_proto::{
    ErrorKind,
    smtp::{ReadySession, SendError, SmtpConnector, SmtpError, SmtpSession},
};
use mail_store::{
    Store, Transaction,
    accounts::set_max_message_size,
    outbox::{self, Begin, Entry, Next, Reason, Rejected},
};
use tokio::time::Instant;
use tracing::{info, warn};

use crate::{Accounts, Error, Result, accounts::unix_seconds, bodies::blocking};

/// After so many attempts, which take more than a day if the server always asks to try later, the
/// user has to decide.
const MAX_ATTEMPTS: u32 = 30;
/// The longest pause between two attempts, if the server has asked for one or if the connection was
/// lost.
const MAX_LATER: Duration = Duration::from_hours(1);
const MAX_LOST: Duration = Duration::from_mins(5);
/// How long a connection stays open, in case that there is more to send.
const IDLE: Duration = Duration::from_secs(30);

pub(crate) struct Sender<'a> {
    pub store: &'a Arc<Store>,
    pub accounts: &'a Accounts,
    pub connector: &'a SmtpConnector,
    pub account_id: i64,
    /// The pause after the server has asked to try again later. It doubles every time.
    pub pause: Duration,
    pub session: Option<(SmtpSession, Instant)>,
}

/// What to do before the next call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// There may be more to send.
    More,
    /// Another message was sent. These accounts have something to do now.
    Sent(Vec<i64>),
    /// Nobody knows whether a message was sent. It should be searched for.
    Unknown,
}

/// A message that the server waits for.
pub(crate) struct Ready {
    entry: Box<Entry>,
    message: Vec<u8>,
    session: ReadySession,
}

impl Sender<'_> {
    /// Finds out what to send. Call this only while nothing else is being sent.
    pub async fn next(&self) -> Result<Next> {
        let (id, now) = (self.account_id, now());
        let max_pause = MAX_LATER.as_secs().cast_signed();
        let next = move |tx: &Transaction<'_>| outbox::next(tx, id, now, max_pause);
        // Reading does not wait for other writes.
        let has_interrupted = move |tx: &Transaction<'_>| outbox::is_sending(tx, id);
        if self.store.read(has_interrupted).await? {
            let recover = move |tx: &Transaction<'_>| outbox::recover(tx, id, now);
            self.store.write(recover).await?;
        }
        Ok(self.store.read(next).await?)
    }

    /// Gets a message to the point where the server waits for it. Until then, this can be dropped
    /// at any time, and nothing was sent.
    ///
    /// Problems with the message are recorded, and `None` returned. An error means that nothing can
    /// be sent at the moment.
    pub async fn prepare(&mut self, entry: Box<Entry>) -> Result<Option<Ready>> {
        let (blobs, key) = (self.store.blobs().clone(), entry.blob_key.clone());
        let message = match blocking(move || Ok(blobs.read(&key)?)).await {
            Ok(message) => message,
            Err(error) => {
                warn!(entry = entry.id, %error, "cannot read a message to send");
                self.fail(&entry, Reason::new(error.code())).await?;
                return Ok(None);
            }
        };
        let old = self
            .session
            .take()
            .filter(|(_, used)| used.elapsed() < IDLE);
        let mut is_new = old.is_none();
        let mut session = match old {
            Some((session, _)) => session,
            None => self.connect().await?,
        };
        loop {
            let announced = session.announce(&entry.sender, &entry.recipients, message.len());
            let error = match announced.await {
                Ok(session) => {
                    return Ok(Some(Ready {
                        entry,
                        message,
                        session,
                    }));
                }
                Err(error) => error,
            };
            if !is_new && !matches!(error, SendError::Recipients(_)) && !error.is_permanent() {
                // Servers close connections that nobody uses. That says nothing.
                session = self.connect().await?;
                is_new = true;
                continue;
            }
            self.record(&entry, error).await?;
            return Ok(None);
        }
    }

    async fn connect(&self) -> Result<SmtpSession> {
        let id = self.account_id;
        let session = self.accounts.connect_outgoing(id, self.connector).await?;
        // For the next message, which is then refused while the user can still change it.
        let size = session.max_size().and_then(|size| size.try_into().ok());
        if self.accounts.get(id).await?.max_message_size != size {
            let learn = move |tx: &Transaction<'_>| set_max_message_size(tx, id, size);
            self.store.write(learn).await?;
        }
        Ok(session)
    }

    /// Sends the message. Dropping this makes the result unknown.
    pub async fn send(&mut self, ready: Ready) -> Result<Progress> {
        let Ready {
            entry,
            message,
            session,
        } = ready;
        let (id, time) = (entry.id, now());
        let begin = self.store.write(move |tx| outbox::begin(tx, id, time));
        match begin.await? {
            Begin::Go => {}
            Begin::Gone => return Ok(Progress::More),
            Begin::Arrived(accounts) => {
                info!(
                    entry = id,
                    "an earlier attempt to send a message has arrived"
                );
                return Ok(Progress::Sent(accounts));
            }
        }
        let error = match session.send(&message).await {
            Ok(session) => {
                self.session = Some((session, Instant::now()));
                info!(entry = id, "message sent");
                let sent = self.store.write(move |tx| outbox::sent(tx, id, now()));
                return Ok(Progress::Sent(sent.await?.unwrap_or_default()));
            }
            Err(error) => error,
        };
        self.record(&entry, error).await
    }

    /// Records what has happened instead of sending a message.
    async fn record(&self, entry: &Entry, error: SendError) -> Result<Progress> {
        let id = entry.id;
        warn!(entry = id, %error, "a message was not sent");
        let is_permanent = error.is_permanent();
        let (reason, is_lost) = match error {
            SendError::Unknown(error) => {
                let code = Error::from(error).code();
                let lose = move |tx: &Transaction<'_>| outbox::lose(tx, id, code, now());
                self.store.write(lose).await?;
                return Ok(Progress::Unknown);
            }
            SendError::Recipients(rejections) => {
                let rejected = |rejection: mail_proto::smtp::Rejection| Rejected {
                    text: rejection.reply.text().to_owned(),
                    address: rejection.address,
                };
                let reason = Reason {
                    rejected: rejections.into_iter().map(rejected).collect(),
                    ..Reason::new("recipients_refused")
                };
                (reason, false)
            }
            SendError::NotSent(error) => {
                let is_lost = !matches!(error, SmtpError::Unavailable(_));
                (reason(&Error::from(error)), is_lost)
            }
        };
        if is_permanent || entry.attempts + 1 >= MAX_ATTEMPTS {
            self.fail(entry, reason).await?;
            return Ok(Progress::More);
        }
        let pause = if is_lost {
            self.pause.min(Duration::from_secs(1))
        } else {
            self.pause
        };
        let pause = pause.saturating_mul(1 << entry.attempts.min(20));
        let pause = pause.min(if is_lost { MAX_LOST } else { MAX_LATER });
        let time = now() + pause.as_secs().cast_signed();
        let defer = move |tx: &Transaction<'_>| outbox::defer(tx, id, &reason, time);
        self.store.write(defer).await?;
        Ok(Progress::More)
    }

    async fn fail(&self, entry: &Entry, reason: Reason) -> Result<()> {
        let id = entry.id;
        let fail = move |tx: &Transaction<'_>| outbox::fail(tx, id, &reason, now());
        Ok(self.store.write(fail).await?)
    }

    /// Records why nothing can be sent. Returns whether it makes sense to try again without the
    /// user doing anything.
    pub async fn suspend(&self, error: &Error) -> Result<bool> {
        let id = self.account_id;
        let is_worth_it = match error {
            // The account says that it needs a login, and continues after that.
            Error::LoginRequired => true,
            // Networks with a login page can answer anything.
            Error::Smtp(SmtpError::InvalidResponse) | Error::Store(_) => true,
            // Trying it for every message could get the account locked.
            Error::Smtp(SmtpError::LoginRefused(_)) => false,
            _ => error.kind() != ErrorKind::Permanent,
        };
        let reason = reason(error);
        let write = self.store.write(move |tx| {
            if is_worth_it {
                outbox::set_waiting(tx, id, &reason.code)
            } else {
                outbox::fail_all(tx, id, &reason, now())
            }
        });
        write.await?;
        Ok(is_worth_it)
    }

    /// Ends a connection that is not needed anymore.
    pub async fn disconnect(&mut self) {
        if let Some((session, _)) = self.session.take() {
            session.quit().await;
        }
    }

    /// When to call [`Self::disconnect`].
    pub fn idle_until(&self) -> Option<Instant> {
        self.session.as_ref().map(|(_, used)| *used + IDLE)
    }
}

fn reason(error: &Error) -> Reason {
    Reason {
        text: error.server_text().map(str::to_owned),
        ..Reason::new(error.code())
    }
}

fn now() -> i64 {
    unix_seconds(SystemTime::now())
}
