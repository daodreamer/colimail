//! Which messages the user is told about.

use mail_store::{
    MemorySecretStore, Store, Transaction, arrivals,
    messages::{self, Batch, Flags, NewMessage, Rows},
    rusqlite,
    sorting::Section,
};
use tempfile::TempDir;

const NOW: i64 = 1_700_000_000;
const HOUR: i64 = 3600;
const INBOX: i64 = 10;
const ARCHIVE: i64 = 11;
const SENT: i64 = 12;

async fn open() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let fill = |tx: &Transaction<'_>| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, role) VALUES
                 (10, 1, 'INBOX', 'Inbox', 'inbox'), (11, 1, 'Archive', 'Archive', 'archive'),
                 (12, 1, 'Sent', 'Sent', 'sent');",
        )?;
        Ok(())
    };
    store.write(fill).await.unwrap();
    (dir, store)
}

fn message(uid: u32, received_at: i64) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{uid}@example.com")),
        subject: Some(format!("subject {uid}")),
        received_at,
        ..NewMessage::default()
    }
}

async fn save(store: &Store, folder: i64, batch: Batch, messages: Vec<NewMessage>) {
    let save = move |tx: &Transaction<'_>| messages::save_all(tx, 1, folder, &messages, batch, NOW);
    store.write(save).await.unwrap();
}

/// The subjects of the new messages.
async fn take(store: &Store) -> Vec<String> {
    let is_pending = store.read(arrivals::is_pending).await.unwrap();
    let taken = store.write(arrivals::take).await.unwrap();
    assert!(is_pending || taken.is_empty());
    assert!(!store.read(arrivals::is_pending).await.unwrap());
    let subjects = taken.into_iter().map(|arrival| arrival.subject.unwrap());
    subjects.collect()
}

#[tokio::test]
async fn only_what_arrives_after_the_first_sync_is_new() {
    let (_dir, store) = open().await;
    save(&store, INBOX, Batch::First, vec![message(5, NOW - 60)]).await;
    save(&store, INBOX, Batch::Older, vec![message(4, NOW - 90)]).await;
    assert!(take(&store).await.is_empty());

    let new = vec![message(6, NOW - 10), message(7, NOW)];
    save(&store, INBOX, Batch::Arrived, new).await;
    assert_eq!(take(&store).await, ["subject 6", "subject 7"]);
    assert!(take(&store).await.is_empty());

    // Other folders, such as those that filters of the server fill, stay quiet.
    save(&store, ARCHIVE, Batch::Arrived, vec![message(1, NOW)]).await;
    assert!(take(&store).await.is_empty());
}

#[tokio::test]
async fn the_first_message_of_an_empty_inbox_is_new() {
    let (_dir, store) = open().await;
    save(&store, INBOX, Batch::First, Vec::new()).await;
    let new = vec![message(1, NOW - 30 * 24 * HOUR), message(2, NOW)];
    save(&store, INBOX, Batch::Arrived, new).await;
    assert_eq!(take(&store).await, ["subject 2"]);
}

#[tokio::test]
async fn messages_that_were_moved_back_are_not_new() {
    let (_dir, store) = open().await;
    save(&store, INBOX, Batch::First, vec![message(5, NOW - 60)]).await;
    // Even if nobody has seen them before, and the inbox was emptied meanwhile.
    let empty = |tx: &Transaction<'_>| messages::remove(tx, INBOX, &[5]);
    store.write(empty).await.unwrap();
    let old = vec![message(6, NOW - 5 * HOUR)];
    save(&store, INBOX, Batch::Arrived, old).await;
    assert!(take(&store).await.is_empty());

    // One that was announced already gets another UID when it comes back.
    let new = message(7, NOW);
    save(&store, INBOX, Batch::Arrived, vec![new.clone()]).await;
    assert_eq!(take(&store).await, ["subject 7"]);
    save(&store, ARCHIVE, Batch::Arrived, vec![new.clone()]).await;
    let leave = |tx: &Transaction<'_>| messages::remove(tx, INBOX, &[7]);
    store.write(leave).await.unwrap();
    save(
        &store,
        INBOX,
        Batch::Arrived,
        vec![NewMessage { uid: 8, ..new }],
    )
    .await;
    assert!(take(&store).await.is_empty());
}

/// Gmail lists a new message in several folders, and any of them can be checked first.
#[tokio::test]
async fn a_message_that_was_seen_elsewhere_first_is_new() {
    let (_dir, store) = open().await;
    save(&store, INBOX, Batch::First, vec![message(5, NOW - 60)]).await;
    save(&store, ARCHIVE, Batch::Arrived, vec![message(6, NOW)]).await;
    save(&store, INBOX, Batch::Arrived, vec![message(6, NOW)]).await;
    assert_eq!(take(&store).await, ["subject 6"]);
}

#[tokio::test]
async fn a_wrong_date_does_not_silence_the_others() {
    let (_dir, store) = open().await;
    let future = message(5, NOW + 365 * 24 * HOUR);
    save(&store, INBOX, Batch::First, vec![future.clone()]).await;
    save(
        &store,
        INBOX,
        Batch::Arrived,
        vec![NewMessage { uid: 6, ..future }],
    )
    .await;
    take(&store).await;
    save(&store, INBOX, Batch::Arrived, vec![message(7, NOW)]).await;
    assert_eq!(take(&store).await, ["subject 7"]);
}

#[tokio::test]
async fn read_deleted_and_own_messages_are_left_out() {
    let (_dir, store) = open().await;
    save(&store, INBOX, Batch::First, Vec::new()).await;
    let seen = Flags {
        seen: true,
        ..Flags::default()
    };
    let read_before = NewMessage {
        flags: seen,
        ..message(1, NOW)
    };
    let new = vec![
        read_before,
        message(2, NOW),
        message(3, NOW),
        message(4, NOW),
        message(5, NOW),
    ];
    save(&store, INBOX, Batch::Arrived, new).await;
    // The copy of a message that was sent to oneself.
    let copy = NewMessage {
        size: 7,
        ..message(4, NOW - 1)
    };
    save(&store, SENT, Batch::Arrived, vec![copy]).await;
    let change = move |tx: &Transaction<'_>| {
        messages::set_flags(tx, INBOX, 2, seen)?;
        messages::remove(tx, INBOX, &[3])
    };
    store.write(change).await.unwrap();
    assert_eq!(take(&store).await, ["subject 5"]);
}

#[tokio::test]
async fn nothing_is_announced_again_after_a_restart() {
    let dir = TempDir::new().unwrap();
    let secrets = MemorySecretStore::default();
    let store = Store::open(dir.path(), &secrets).unwrap();
    let fill = |tx: &Transaction<'_>| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, role)
             VALUES (10, 1, 'INBOX', 'Inbox', 'inbox');",
        )?;
        Ok(())
    };
    store.write(fill).await.unwrap();
    save(&store, INBOX, Batch::Arrived, vec![message(1, NOW)]).await;
    assert_eq!(take(&store).await.len(), 1);
    save(&store, INBOX, Batch::Arrived, vec![message(2, NOW)]).await;
    store.close();
    let closed = store.read(arrivals::is_pending).await;
    assert!(matches!(closed, Err(mail_store::Error::Closed)));

    let store = Store::open(dir.path(), &secrets).unwrap();
    assert_eq!(take(&store).await, ["subject 2"]);
}

/// The database is one file again, so the next start has nothing to recover.
#[tokio::test]
async fn closing_leaves_no_log() {
    let (dir, store) = open().await;
    assert!(dir.path().join("mail.db-wal").exists());
    store.close();
    // Closing twice does no harm.
    store.close();
    assert!(!dir.path().join("mail.db-wal").exists());
}

#[tokio::test]
async fn positions_agree_with_the_list() {
    let (_dir, store) = open().await;
    // Some have the same time, and some are answers.
    for (folder, uids) in [(INBOX, 1..30_u32), (ARCHIVE, 20..50)] {
        let of = |uid: u32| NewMessage {
            in_reply_to: uid
                .is_multiple_of(3)
                .then(|| format!("{}@example.com", uid - 1)),
            ..message(uid, i64::from(uid / 4))
        };
        save(&store, folder, Batch::Older, uids.map(of).collect()).await;
    }
    let check = |tx: &Transaction<'_>| {
        let all: Vec<i64> = tx
            .prepare("SELECT id FROM messages")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for folders in [&[INBOX][..], &[ARCHIVE], &[INBOX, ARCHIVE]] {
            let ids = messages::ids(tx, folders, Section::Everything, Rows::Messages, 0, 1000)?;
            for id in &all {
                let expected = ids.iter().position(|other| other == id);
                let found =
                    messages::position(tx, folders, Section::Everything, Rows::Messages, *id)?;
                assert_eq!(found.map(|position| position as usize), expected);
            }
        }
        let threads = messages::ids(
            tx,
            &[INBOX],
            Section::Everything,
            Rows::Conversations,
            0,
            1000,
        )?;
        for id in messages::ids(tx, &[INBOX], Section::Everything, Rows::Messages, 0, 1000)? {
            let thread: i64 = tx.query_row(
                "SELECT thread_id FROM messages WHERE id = ?1",
                [id],
                |row| row.get(0),
            )?;
            let position =
                messages::position(tx, &[INBOX], Section::Everything, Rows::Conversations, id)?
                    .unwrap();
            assert_eq!(threads[position as usize], thread);
        }
        Ok(())
    };
    store.read(check).await.unwrap();
}
