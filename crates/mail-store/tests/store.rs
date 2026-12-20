//! The store as its users see it: opening, keys, transactions and concurrency.

use std::{
    fs,
    future::ready,
    sync::{Arc, Barrier, mpsc},
    thread,
    time::Duration,
};

use mail_store::{Error, MemorySecretStore, Result, SecretStore, Store, Transaction, rusqlite};
use tempfile::TempDir;

/// Long enough for a loaded CI machine. Only reached if something is broken.
const DEADLOCK: Duration = Duration::from_secs(60);

fn open() -> (TempDir, MemorySecretStore, Store) {
    let dir = TempDir::new().unwrap();
    let secrets = MemorySecretStore::default();
    let store = Store::open(dir.path(), &secrets).unwrap();
    (dir, secrets, store)
}

fn set(tx: &Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

async fn settings(store: &Store) -> Vec<String> {
    store
        .read(|tx| {
            let mut statement = tx.prepare("SELECT key || '=' || value FROM settings")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn data_survives_reopening() {
    let (dir, secrets, store) = open();
    store.write(|tx| set(tx, "a", "1")).await.unwrap();
    store.close();
    assert!(!dir.path().join("mail.db-wal").exists(), "WAL is merged");

    let store = Store::open(dir.path(), &secrets).unwrap();
    assert_eq!(settings(&store).await, ["a=1"]);
    store.close();
}

#[test]
fn lost_key_is_reported_and_not_replaced() {
    let (dir, secrets, store) = open();
    store.close();
    let before = fs::read(dir.path().join("mail.db")).unwrap();
    assert!(!before.starts_with(b"SQLite format 3"), "encrypted");

    secrets.delete("data-key").unwrap();
    let result = Store::open(dir.path(), &secrets);
    assert!(matches!(result, Err(Error::KeyMissing)));
    assert!(secrets.get("data-key").unwrap().is_none());

    secrets.set("data-key", &[1; 32]).unwrap();
    let result = Store::open(dir.path(), &secrets);
    assert!(matches!(result, Err(Error::Undecryptable)));
    assert_eq!(fs::read(dir.path().join("mail.db")).unwrap(), before);
}

#[test]
fn empty_file_from_an_interrupted_start_is_not_data() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("mail.db"), b"").unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    store.close();
}

#[tokio::test]
async fn simultaneous_first_starts_agree_on_one_key() {
    let dir = TempDir::new().unwrap();
    let secrets = MemorySecretStore::default();
    let start = Barrier::new(4);
    let stores: Vec<Store> = thread::scope(|scope| {
        let open = || {
            start.wait();
            Store::open(dir.path(), &secrets).unwrap()
        };
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(open)).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });

    stores[0].write(|tx| set(tx, "a", "1")).await.unwrap();
    for store in stores {
        assert_eq!(settings(&store).await, ["a=1"]);
        store.close();
    }
}

#[tokio::test]
async fn failed_and_panicking_writes_are_rolled_back() {
    let (_dir, _secrets, store) = open();
    store.write(|tx| set(tx, "a", "1")).await.unwrap();

    let failed: Result<()> = store
        .write(|tx| {
            set(tx, "a", "2")?;
            Err(Error::Closed)
        })
        .await;
    assert!(matches!(failed, Err(Error::Closed)));

    let panicked: Result<()> = store
        .write(|tx| {
            set(tx, "a", "3")?;
            panic!("expected by this test");
        })
        .await;
    assert!(matches!(panicked, Err(Error::JobPanicked)));

    assert_eq!(settings(&store).await, ["a=1"]);
    store.write(|tx| set(tx, "a", "4")).await.unwrap();
    assert_eq!(settings(&store).await, ["a=4"]);
    store.close();
}

#[tokio::test]
async fn reads_cannot_write() {
    let (_dir, _secrets, store) = open();
    assert!(store.read(|tx| set(tx, "a", "1")).await.is_err());
    assert!(settings(&store).await.is_empty());
    store.close();
}

/// A write that is still running must neither block readers nor be visible to them.
#[tokio::test(flavor = "multi_thread")]
async fn reads_continue_during_a_write() {
    let (_dir, _secrets, store) = open();
    let store = Arc::new(store);
    let (started, has_started) = mpsc::channel();
    let (finish, may_finish) = mpsc::channel();

    let writer = Arc::clone(&store);
    let write = tokio::spawn(async move {
        writer
            .write(move |tx| {
                set(tx, "a", "1")?;
                started.send(()).unwrap();
                may_finish.recv_timeout(DEADLOCK).unwrap();
                Ok(())
            })
            .await
    });
    tokio::task::spawn_blocking(move || has_started.recv_timeout(DEADLOCK))
        .await
        .unwrap()
        .unwrap();

    assert!(settings(&store).await.is_empty());
    finish.send(()).unwrap();
    write.await.unwrap().unwrap();
    assert_eq!(settings(&store).await, ["a=1"]);
}

#[tokio::test]
async fn one_slow_read_does_not_block_others() {
    let (_dir, _secrets, store) = open();
    let (finish, may_finish) = mpsc::channel();
    let slow = store.read(move |_| Ok(may_finish.recv_timeout(DEADLOCK).is_ok()));
    let quick = async {
        for _ in 0..10 {
            settings(&store).await;
        }
        finish.send(()).unwrap();
    };
    let (finished_after_quick, ()) = tokio::join!(slow, quick);
    assert!(finished_after_quick.unwrap());
    store.close();
}

/// Adds a message to the only folder and moves the folder's cursor.
fn append(tx: &Transaction<'_>) -> Result<()> {
    let uid: i64 = tx.query_row(
        "UPDATE folders SET synced_uid_high = synced_uid_high + 1 RETURNING synced_uid_high",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO messages (id, account_id, received_at, size) VALUES (?1, 1, 0, 1)",
        [uid],
    )?;
    tx.execute(
        "INSERT INTO placements (folder_id, message_id, uid, received_at) VALUES (1, ?1, ?1, 0)",
        [uid],
    )?;
    Ok(())
}

/// Returns the cursor, messages and placements. The queries are separate, so that this also checks
/// that a read is a single snapshot.
fn progress(tx: &Transaction<'_>) -> Result<[i64; 3]> {
    let get = |query| tx.query_row(query, [], |row| row.get(0));
    Ok([
        get("SELECT synced_uid_high FROM folders")?,
        get("SELECT count(*) FROM messages")?,
        get("SELECT count(*) FROM placements")?,
    ])
}

/// Sync relies on this: a cursor and the rows it describes change together, or not at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_readers_always_see_whole_transactions() {
    const WRITERS: i64 = 4;
    const WRITES: i64 = 50;

    let (_dir, _secrets, store) = open();
    let store = Arc::new(store);
    store
        .write(|tx| {
            tx.execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES (1, 'a@example.com', 'other', 'password', 'imap.example.com', 993,
                     'tls', 'smtp.example.com', 465, 'tls', 'active', 0);
                 INSERT INTO folders (id, account_id, remote_name, display_name)
                 VALUES (1, 1, 'INBOX', 'Inbox');",
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let mut tasks = Vec::new();
    for _ in 0..WRITERS {
        let store = Arc::clone(&store);
        tasks.push(tokio::spawn(async move {
            for _ in 0..WRITES {
                store.write(append).await.unwrap();
            }
        }));
    }
    for _ in 0..8 {
        let store = Arc::clone(&store);
        tasks.push(tokio::spawn(async move {
            let mut previous = 0;
            while previous < WRITERS * WRITES {
                let [cursor, messages, placements] = store.read(progress).await.unwrap();
                assert_eq!([messages, placements], [cursor, cursor]);
                assert!(cursor >= previous, "went back in time");
                previous = cursor;
            }
        }));
    }
    // If a writer failed, the readers would wait for its rows forever.
    tokio::time::timeout(DEADLOCK, async {
        for task in tasks {
            task.await.unwrap();
        }
    })
    .await
    .unwrap();
}

/// The first sync writes a lot. The space must not stay occupied until the application ends.
#[tokio::test]
async fn log_shrinks_after_a_large_write() {
    let (dir, _secrets, store) = open();
    let log = || {
        std::fs::metadata(dir.path().join("mail.db-wal"))
            .unwrap()
            .len()
            >> 20
    };
    let large = "x".repeat(40 << 20);
    store
        .write(move |tx| set(tx, "large", &large))
        .await
        .unwrap();
    assert!(log() >= 40, "{}", log());
    for value in ["1", "2"] {
        store
            .write(move |tx| set(tx, "small", value))
            .await
            .unwrap();
    }
    assert!(log() <= 16, "{}", log());
}

#[tokio::test]
async fn closing_finishes_queued_writes() {
    let (dir, secrets, store) = open();
    for index in 0..20 {
        // Polled once, which queues the job, and then dropped.
        tokio::select! {
            biased;
            result = store.write(move |tx| set(tx, &index.to_string(), "x")) => result.unwrap(),
            () = ready(()) => {}
        }
    }
    store.close();

    let store = Store::open(dir.path(), &secrets).unwrap();
    assert_eq!(settings(&store).await.len(), 20);
    store.close();
}
