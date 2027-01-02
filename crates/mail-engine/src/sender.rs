//! Sends the messages in the outbox of an account.
//!
//! Nothing here may send a message twice. The outbox records that a message is being sent before
//! its first byte leaves. If the result is lost after that, the message is
//! [unknown](outbox::State::Unknown) until it is found on the server or the user decides.

use std::{mem, sync::Arc, time::Duration};

use mail_proto::{
    ErrorKind,
    smtp::{ReadySession, SendError, SmtpConnector, SmtpError, SmtpSession},
};
use mail_render::with_date;
use mail_store::{
    Store, Transaction,
    accounts::set_max_message_size,
    outbox::{self, Begin, Entry, Next, Reason, Rejected},
};
use tokio::time::Instant;
use tracing::{info, warn};

use crate::{Accounts, Error, Result, WallClock, bodies::blocking, drafts::utc_offset};

/// After so many attempts, which take more than a day, the user has to decide.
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
    pub clock: &'a WallClock,
    /// The pause after the server has asked to try again later. It doubles every time.
    pub pause: Duration,
    pub session: Option<(SmtpSession, Instant)>,
}

/// What to do before the next call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// There may be more to send.
    More,
    /// Another message was sent. These accounts have something to do.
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
        let id = self.account_id;
        let max_pause = MAX_LATER.as_secs().cast_signed();
        loop {
            let now = self.clock.now();
            // Reading does not wait for other writes.
            let next = move |tx: &Transaction<'_>| outbox::next(tx, id, now, max_pause);
            let next = self.store.read(next).await?;
            if !matches!(next, Next::Unsettled) {
                return Ok(next);
            }
            info!(account = id, "sending was interrupted or is too late");
            let recover = move |tx: &Transaction<'_>| outbox::recover(tx, id, now);
            self.store.write(recover).await?;
        }
    }

    /// Gets a message to the point where the server waits for it. Until then, this can be dropped
    /// at any time, and nothing was sent. Problems with the message are recorded, and `None`
    /// returned. An error means that nothing can be sent at the moment.
    pub async fn prepare(&mut self, mut entry: Box<Entry>) -> Result<Option<Ready>> {
        let (blobs, key) = (self.store.blobs().clone(), entry.blob_key.clone());
        let mut message = match blocking(move || Ok(blobs.read(&key)?)).await {
            Ok(message) => message,
            Err(error) => {
                let (id, key) = (entry.id, entry.blob_key.clone());
                let now = self.store.read(move |tx| outbox::get(tx, id)).await?;
                if now.is_none_or(|now| now.blob_key != key) {
                    // An attempt that was interrupted has still given it another file, with
                    // another date.
                    return Ok(None);
                }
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
            // Not earlier, because it can take long until the server can be reached.
            if entry.needs_date && !entry.may_have_arrived {
                let Some(dated) = self.set_date(&mut entry, message).await? else {
                    self.session = Some((session, Instant::now()));
                    return Ok(None);
                };
                message = dated;
            }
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

    /// Gives the message the current date, in a new file. It is not being sent yet, so it does not
    /// matter when this is interrupted: the outbox has either the old file or the new one. Returns
    /// `None` if the message must not be sent anymore.
    async fn set_date(&self, entry: &mut Entry, message: Vec<u8>) -> Result<Option<Vec<u8>>> {
        let (blobs, now) = (self.store.blobs().clone(), self.clock.now());
        let write = blocking(move || {
            let message = with_date(&message, now, utc_offset(now));
            let key = blobs.write(&message)?;
            Ok((message, key))
        });
        let (message, key) = write.await?;
        let (id, old) = (entry.id, mem::replace(&mut entry.blob_key, key.clone()));
        let set = move |tx: &Transaction<'_>| outbox::set_date(tx, id, &old, &key, now);
        Ok(self.store.write(set).await?.then_some(message))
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
        let (id, time) = (entry.id, self.clock.now());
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
                let now = self.clock.now();
                let sent = self.store.write(move |tx| outbox::sent(tx, id, now));
                return Ok(Progress::Sent(sent.await?.unwrap_or_default()));
            }
            Err(error) => error,
        };
        self.record(&entry, error).await
    }

    /// Records what has happened instead of sending a message.
    async fn record(&self, entry: &Entry, error: SendError) -> Result<Progress> {
        let (id, now) = (entry.id, self.clock.now());
        warn!(entry = id, %error, "a message was not sent");
        let is_permanent = error.is_permanent();
        let (reason, is_lost) = match error {
            SendError::Unknown(error) => {
                let code = Error::from(error).code();
                let lose = move |tx: &Transaction<'_>| outbox::lose(tx, id, code, now);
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
        let time = now + pause.as_secs().cast_signed();
        let defer = move |tx: &Transaction<'_>| outbox::defer(tx, id, &reason, time);
        self.store.write(defer).await?;
        Ok(Progress::More)
    }

    async fn fail(&self, entry: &Entry, reason: Reason) -> Result<()> {
        let (id, now) = (entry.id, self.clock.now());
        let fail = move |tx: &Transaction<'_>| outbox::fail(tx, id, &reason, now);
        Ok(self.store.write(fail).await?)
    }

    /// Records why nothing can be sent. Returns whether another attempt makes sense without the
    /// user.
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
        let (reason, now) = (reason(error), self.clock.now());
        let write = self.store.write(move |tx| {
            if is_worth_it {
                outbox::set_waiting(tx, id, &reason.code, now)
            } else {
                outbox::fail_all(tx, id, &reason, now)
            }
        });
        write.await?;
        Ok(is_worth_it)
    }

    /// Ends an idle connection.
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

#[cfg(test)]
mod tests {
    use mail_proto::secrecy::SecretString;
    use mail_store::{MemorySecretStore, outbox::State};

    use super::*;
    use crate::{OAuthClients, PasswordAccount, Provider, Server, TlsMode};

    /// Setting the date goes on when the attempt is interrupted, for example by another network.
    #[tokio::test]
    async fn a_message_that_has_got_another_file_meanwhile_has_not_failed() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
        let server = || Server {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: TlsMode::Implicit,
        };
        let (me, other) = ("me@example.com", Provider::Other);
        let account = PasswordAccount::new(other, me, None, None, server(), server()).unwrap();
        let password = SecretString::from("secret");
        let account_id = accounts.add_password(account, &password).await.unwrap().id;

        let old = store.blobs().write(b"Subject: one\r\n\r\n").unwrap();
        let new = store.blobs().write(b"Subject: one\r\n\r\n").unwrap();
        let (clock, key) = (WallClock::default(), old.clone());
        let now = clock.now();
        let add = store.write(move |tx| {
            tx.execute(
                "INSERT INTO outbox (account_id, message_id_header, blob_key, state, subject,
                     sender, recipients_json, bcc_json, created_at, changed_at, send_at, needs_date)
                 VALUES (?1, 'id@example.com', ?2, 'queued', 'one', 'me@example.com',
                     '[\"a@example.com\"]', '[]', ?3, ?3, ?3, 1)",
                (account_id, key, now),
            )?;
            Ok(tx.last_insert_rowid())
        });
        let id = add.await.unwrap();
        let connector = SmtpConnector::new();
        let mut sender = Sender {
            store: &store,
            accounts: &accounts,
            connector: &connector,
            account_id,
            clock: &clock,
            pause: Duration::ZERO,
            session: None,
        };
        let get = async || store.read(move |tx| outbox::get(tx, id)).await.unwrap();

        let Next::Now(entry) = sender.next().await.unwrap() else {
            panic!("it is time for it");
        };
        let keys = (old.clone(), new.clone());
        let set = store.write(move |tx| outbox::set_date(tx, id, &keys.0, &keys.1, now));
        assert!(set.await.unwrap());
        store.blobs().remove(&old).unwrap();
        assert!(sender.prepare(entry).await.unwrap().is_none());
        let entry = get().await.unwrap();
        assert_eq!((entry.state, &entry.last_error), (State::Queued, &None));

        // This is not an older one.
        store.blobs().remove(&new).unwrap();
        assert!(sender.prepare(Box::new(entry)).await.unwrap().is_none());
        assert_eq!(get().await.unwrap().state, State::Failed);
    }
}
