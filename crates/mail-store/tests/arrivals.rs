//! Which messages the user is told about.

use std::collections::HashSet;

use mail_store::{
    MemorySecretStore, Store, Transaction,
    arrivals::{self, Standing},
    bodies::{self, NewBody},
    messages::{self, Batch, Flags, NewMessage, Rows},
    rusqlite,
    sorting::{self, Kind, Section},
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
    let pending = |tx: &Transaction<'_>| arrivals::pending(tx, true);
    let before = store.read(pending).await.unwrap();
    let take = |tx: &Transaction<'_>| arrivals::take(tx, true, &HashSet::new());
    let taken = store.write(take).await.unwrap();
    assert!(!before.is_empty() || taken.is_empty());
    assert!(store.read(pending).await.unwrap().is_empty());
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
    let closed = store.read(|tx| arrivals::pending(tx, true)).await;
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

fn bulk(uid: u32) -> NewMessage {
    NewMessage {
        from_json: Some(r#"[{"name":null,"email":"shop@store.example"}]"#.to_owned()),
        is_bulk: Some(true),
        ..message(uid, NOW + i64::from(uid))
    }
}

async fn standings(store: &Store, has_promotions: bool) -> Vec<(i64, Standing)> {
    let pending = store.read(move |tx| arrivals::pending(tx, has_promotions));
    let pending = pending.await.unwrap().into_iter();
    pending.map(|new| (new.message_id, new.standing)).collect()
}

async fn sort(store: &Store, id: i64, kind: Kind) {
    let set = store.write(move |tx| sorting::set_kind(tx, id, kind, 1));
    set.await.unwrap();
}

/// The IDs of the messages that are taken, with these given up.
async fn take_with(store: &Store, has_promotions: bool, given_up: &[i64]) -> Vec<i64> {
    let given_up = given_up.iter().copied().collect();
    let take = store.write(move |tx| arrivals::take(tx, has_promotions, &given_up));
    let taken = take.await.unwrap().into_iter();
    taken.map(|arrival| arrival.message_id).collect()
}

#[tokio::test]
async fn bulk_mail_waits_for_its_text() {
    let (_dir, store) = open().await;
    let unknown = NewMessage {
        is_bulk: None,
        ..bulk(4)
    };
    let regular = NewMessage {
        is_bulk: Some(false),
        ..bulk(5)
    };
    let new = vec![bulk(1), bulk(2), bulk(3), unknown, regular];
    save(&store, INBOX, Batch::Arrived, new).await;
    use Standing::{Promotion, Ready, Unsorted};
    let expected = [
        (1, Unsorted),
        (2, Unsorted),
        (3, Unsorted),
        (4, Ready),
        (5, Ready),
    ];
    assert_eq!(standings(&store, true).await, expected);
    let all: Vec<_> = (1..=5).map(|id| (id, Ready)).collect();
    assert_eq!(
        standings(&store, false).await,
        all,
        "if promotions are not apart"
    );

    // One that has to wait stays when the others are taken.
    sort(&store, 1, Kind::Promotion).await;
    sort(&store, 2, Kind::Other).await;
    assert_eq!(
        standings(&store, true).await[..2],
        [(1, Promotion), (2, Ready)]
    );
    assert_eq!(take_with(&store, true, &[]).await, [2, 4, 5]);
    assert_eq!(standings(&store, true).await, [(3, Unsorted)]);
    assert_eq!(take_with(&store, true, &[3]).await, [3]);
    // Nothing comes back, whatever is found out or decided later.
    sort(&store, 3, Kind::Promotion).await;
    sort(&store, 1, Kind::Other).await;
    for has_promotions in [true, false] {
        assert!(standings(&store, has_promotions).await.is_empty());
        assert!(
            take_with(&store, has_promotions, &[1, 2, 3])
                .await
                .is_empty()
        );
    }
}

#[tokio::test]
async fn promotions_are_dismissed_alone() {
    let (_dir, store) = open().await;
    let new = vec![bulk(1), bulk(2), message(3, NOW)];
    save(&store, INBOX, Batch::Arrived, new).await;
    sort(&store, 1, Kind::Promotion).await;
    store.write(arrivals::dismiss_promotions).await.unwrap();
    let expected = [(2, Standing::Unsorted), (3, Standing::Ready)];
    assert_eq!(standings(&store, true).await, expected);
}

/// The user has put the sender among the promotions, but a bill from there still belongs in the
/// inbox.
#[tokio::test]
async fn a_chosen_sender_may_still_send_a_transaction() {
    let (_dir, store) = open().await;
    let choose =
        |tx: &Transaction<'_>| sorting::choose_sender(tx, "shop@store.example", Some(true));
    store.write(choose).await.unwrap();
    let regular = |uid| NewMessage {
        is_bulk: Some(false),
        ..bulk(uid)
    };
    let new = vec![regular(1), regular(2), regular(3)];
    save(&store, INBOX, Batch::Arrived, new).await;
    let expected = [1, 2, 3].map(|id| (id, Standing::Unsorted));
    assert_eq!(standings(&store, true).await, expected);
    sort(&store, 1, Kind::Transaction).await;
    sort(&store, 2, Kind::Offer).await;
    sort(&store, 3, Kind::Other).await;
    let expected = [
        (1, Standing::Ready),
        (2, Standing::Promotion),
        (3, Standing::Ready),
    ];
    assert_eq!(standings(&store, true).await, expected);
}

#[tokio::test]
async fn the_newest_unsorted_message_is_downloaded_first() {
    let (_dir, store) = open().await;
    let new = vec![bulk(1), bulk(2), bulk(3), message(4, NOW + 9)];
    save(&store, INBOX, Batch::Arrived, new).await;
    save(&store, INBOX, Batch::Older, vec![bulk(5)]).await;
    let next = async |account: i64, excluded: i64| {
        let find = move |tx: &Transaction<'_>| {
            arrivals::next_unsorted(tx, account, 1 << 20, |id| id == excluded)
        };
        let next = store.read(find).await.unwrap();
        next.map(|next| next.message_id)
    };
    assert_eq!(next(1, 0).await, Some(3));
    assert_eq!(next(1, 3).await, Some(2));
    assert_eq!(next(2, 0).await, None, "another account");
    let body = NewBody {
        kind: Some((Kind::Doubtful, 7)),
        ..NewBody::default()
    };
    let save = store.write(move |tx| bodies::save(tx, 3, &body, 0));
    assert!(save.await.unwrap());
    assert_eq!(next(1, 0).await, Some(2));
    assert_eq!(standings(&store, true).await[2], (3, Standing::Ready));
    // Nobody waits for it any more.
    take_with(&store, true, &[2]).await;
    assert_eq!(next(1, 0).await, Some(1));
}
