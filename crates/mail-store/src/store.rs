//! The encrypted database: one writer thread and a few reader threads.

use std::{
    fs::{self, File},
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::{
    Blobs, Error, Result, SecretStore,
    changes::{self, Changes, Feed, Subscription},
    data_dir, habits,
    key::{DataKey, Purpose},
    migrations::migrate,
    sorting, vault,
};

pub(crate) const DATABASE_FILE: &str = "mail.db";
const READERS: usize = 3;
/// In bytes. Only what is left after a checkpoint is cut to this.
const LOG_SIZE: i64 = 16 << 20;
/// Only matters if another process has the same database open.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// How many statements each connection keeps ready. This has to be more than there are in the
/// crate: otherwise, work that uses more of them than fit compiles every one again each time.
const STATEMENTS: usize = 384;

/// An open database. Share it in an [`Arc`].
pub struct Store {
    writer: Workers,
    readers: Workers,
    blobs: Blobs,
    feed: Arc<Feed>,
    data_dir: PathBuf,
}

impl Store {
    /// Opens the database in `data_dir`, creating the directory, the key and the database as
    /// needed, and migrates it to the current schema. This blocks on the disk and the keyring, so
    /// async code must run it on a blocking thread. Fails with [`Error::Locked`] if there is a
    /// master password: [`crate::Access`] can also open that.
    pub fn open(data_dir: &Path, secrets: &dyn SecretStore) -> Result<Self> {
        // Keeps processes that start at the same time from creating two different keys.
        let _lock = data_dir::lock(data_dir)?;
        if vault::is_protected(data_dir)? {
            return Err(Error::Locked);
        }
        Self::open_with(data_dir, &DataKey::load_or_create(secrets, data_dir)?)
    }

    /// The caller has to hold the lock of the directory.
    pub(crate) fn open_with(data_dir: &Path, data_key: &DataKey) -> Result<Self> {
        let path = data_dir.join(DATABASE_FILE);
        let key = data_key.derive(Purpose::Database);

        let read_write = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let mut writer = connect(&path, &key, read_write)?;
        writer.pragma_update(None, "journal_mode", "wal")?;
        // Limits the size of the log, which can grow a lot during the first sync.
        writer.pragma_update_and_check(None, "journal_size_limit", LOG_SIZE, |_| Ok(()))?;
        migrate(&mut writer)?;
        changes::install(&writer)?;
        habits::install(&writer)?;
        sorting::install(&writer)?;

        let readers = (0..READERS)
            .map(|_| connect(&path, &key, OpenFlags::SQLITE_OPEN_READ_ONLY))
            .collect::<Result<_>>()?;

        Ok(Self {
            writer: Workers::start("mail-store-write", vec![writer])?,
            readers: Workers::start("mail-store-read", readers)?,
            blobs: Blobs::open(data_dir, &data_key.derive(Purpose::Blobs))?,
            feed: Arc::default(),
            data_dir: data_dir.to_owned(),
        })
    }

    /// Deletes the database and everything that belongs to it. Nobody may have it open. If this is
    /// interrupted, what is left can be opened with the same key.
    pub(crate) fn delete(data_dir: &Path) -> io::Result<()> {
        let missing_is_fine = |result: io::Result<()>| match result {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        // The log goes first: SQLite could take it for the one of the next database.
        for suffix in ["-wal", "-shm", ""] {
            let file = data_dir.join(format!("{DATABASE_FILE}{suffix}"));
            missing_is_fine(fs::remove_file(file))?;
        }
        Blobs::delete_all(data_dir)
    }

    /// Runs `work` in a read-only transaction, so that all its queries see the same state.
    pub async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        self.readers
            .run(TransactionBehavior::Deferred, work, |_| {})
            .await
    }

    /// Runs `work` in a write transaction, which is committed if it returns `Ok` and rolled back
    /// otherwise. Writes run one at a time, in the order in which they were queued. Once queued,
    /// the transaction runs to its end even if the returned future is dropped. What it changed is
    /// reported to [`Self::subscribe`] after the commit.
    pub async fn write<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        let feed = Arc::clone(&self.feed);
        let work = move |tx: &Transaction<'_>| {
            let value = work(tx)?;
            habits::settle(tx, unix_seconds())?;
            sorting::settle(tx)?;
            Ok((value, changes::take(tx)?))
        };
        let published = move |(_, changes): &(T, Changes)| feed.publish(changes);
        let (value, _) = self
            .writer
            .run(TransactionBehavior::Immediate, work, published)
            .await?;
        Ok(value)
    }

    /// Reports which accounts, folders and messages change.
    pub fn subscribe(&self) -> Subscription {
        self.feed.subscribe()
    }

    /// The encrypted files that belong to this database.
    pub fn blobs(&self) -> &Blobs {
        &self.blobs
    }

    /// Makes this the only one that sends messages with this data, until the returned file is
    /// dropped or the process ends. Fails if there is another one. This blocks.
    pub fn claim_outbox(&self) -> Result<File> {
        Ok(data_dir::claim(&self.data_dir, "outbox.lock")?)
    }

    /// Finishes all queued work and closes the database. This blocks. Whoever still uses the store
    /// gets [`Error::Closed`]. Dropping the store also finishes queued work, but in the background.
    pub fn close(&self) {
        // The writer goes last, because only it can merge the WAL into the database.
        self.readers.join();
        self.writer.join();
    }
}

fn unix_seconds() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| i64::try_from(now.as_secs()).unwrap_or(i64::MAX))
}

fn connect(path: &Path, key: &[u8; 32], access: OpenFlags) -> Result<Connection> {
    // Each connection stays on one thread, so SQLite does not need its own locking.
    let flags = access | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    // SQLCipher prints errors to stderr by default. They are also returned, so nothing is lost.
    connection.pragma_update_and_check(None, "cipher_log_level", "NONE", |_| Ok(()))?;

    let mut raw_key = Zeroizing::new(String::with_capacity(2 * key.len() + 3));
    raw_key.push_str("x'");
    for byte in key {
        for digit in [byte >> 4, byte & 0xf] {
            raw_key.push(char::from_digit(digit.into(), 16).expect("a nibble is a hex digit"));
        }
    }
    raw_key.push('\'');
    connection.pragma_update(None, "key", raw_key.as_str())?;

    // The key is only checked when the first page is read.
    connection
        .query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::NotADatabase) => Error::Undecryptable,
            _ => error.into(),
        })?;
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.set_prepared_statement_cache_capacity(STATEMENTS);
    Ok(connection)
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// Threads that each own a connection and take jobs from a shared queue.
struct Workers {
    /// `None` once it is closed.
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Workers {
    fn start(name: &str, connections: Vec<Connection>) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        let threads = connections
            .into_iter()
            .map(|mut connection| {
                let queue = Arc::clone(&queue);
                // A function of its own, so that the lock is released before the job runs.
                let next = move || {
                    let queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
                    queue.recv().ok()
                };
                thread::Builder::new().name(name.to_owned()).spawn(move || {
                    while let Some(job) = next() {
                        job(&mut connection);
                    }
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            jobs: Mutex::new(Some(jobs)),
            threads: Mutex::new(threads),
        })
    }

    /// `committed` runs after a successful commit, also if the caller has stopped waiting.
    async fn run<T, F, C>(&self, behavior: TransactionBehavior, work: F, committed: C) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
        C: FnOnce(&T) + Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            let transact = || {
                let transaction = connection.transaction_with_behavior(behavior)?;
                let value = work(&transaction)?;
                transaction.commit()?;
                committed(&value);
                Ok(value)
            };
            // Unwinding drops the transaction, which rolls it back, so the connection stays usable.
            let outcome =
                catch_unwind(AssertUnwindSafe(transact)).unwrap_or(Err(Error::JobPanicked));
            // The caller may have stopped waiting.
            let _ = reply.send(outcome);
        });
        match &*self.jobs.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(jobs) => jobs.send(job).map_err(|_| Error::Closed)?,
            None => return Err(Error::Closed),
        }
        result.await.map_err(|_| Error::Closed)?
    }

    fn join(&self) {
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        drop(jobs.take());
        drop(jobs);
        let mut threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        for thread in threads.drain(..) {
            // Jobs catch their panics, so there is nothing to report here.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

    use super::*;
    use crate::messages::{self, NewMessage};

    #[test]
    fn saving_messages_compiles_nothing_again() {
        let dir = tempfile::tempdir().unwrap();
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let mut connection = connect(&dir.path().join(DATABASE_FILE), &[7; 32], flags).unwrap();
        migrate(&mut connection).unwrap();
        changes::install(&connection).unwrap();
        habits::install(&connection).unwrap();
        sorting::install(&connection).unwrap();
        connection
            .execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
                 INSERT INTO folders (id, account_id, remote_name, display_name, role)
                 VALUES (1, 1, 'INBOX', 'Inbox', 'inbox');",
            )
            .unwrap();
        // SQLite only asks this while it compiles a statement. It compiles some queries again for
        // other parameters, but nothing that writes.
        let compiled = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&compiled);
        let count = move |context: AuthContext<'_>| {
            if matches!(context.action, AuthAction::Insert { .. }) {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        };
        connection.authorizer(Some(count)).unwrap();
        let mut save = |uids: std::ops::Range<u32>| {
            let tx = connection.transaction().unwrap();
            let started = compiled.load(Ordering::Relaxed);
            for uid in uids {
                let message = NewMessage {
                    uid,
                    message_id_header: Some(format!("{uid}@example.com")),
                    // Some start a conversation, and some continue one.
                    in_reply_to: (uid % 3 != 0).then(|| format!("{}@example.com", uid - 1)),
                    subject: Some(format!("subject {uid}")),
                    received_at: uid.into(),
                    ..NewMessage::default()
                };
                messages::save(&tx, 1, 1, &message).unwrap();
            }
            habits::settle(&tx, 0).unwrap();
            sorting::settle(&tx).unwrap();
            let saved = compiled.load(Ordering::Relaxed);
            tx.commit().unwrap();
            saved - started
        };
        assert!(save(1..10) > 0, "this does not count anything");
        assert_eq!(save(10..40), 0);
    }
}
