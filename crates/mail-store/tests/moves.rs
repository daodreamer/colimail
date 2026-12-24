//! Messages that are moved and deleted before the server knows, next to a sync that keeps reporting
//! where it has them.

use std::collections::{BTreeMap, BTreeSet};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction, bodies, folders,
    messages::{self, Flags, NewMessage, Rows},
    moves::{self, Outcome},
    operations::{self, Batch, Change, Flag, Next},
    threads,
};
use tempfile::TempDir;
use tokio::task::JoinSet;

const INBOX: i64 = 1;
const WORK: i64 = 2;
const TRASH: i64 = 3;
const ARCHIVE: i64 = 4;
const ALL: i64 = 5;
const OTHER_ACCOUNT: i64 = 6;
const JUNK: i64 = 7;
const MAX_PAUSE: i64 = 300;

struct Fixture {
    store: Store,
    _dir: TempDir,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let fixture = Fixture { store, _dir: dir };
    fixture
        .write(|tx| {
            tx.execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0),
                        (2, 'b', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
                 INSERT INTO folders (id, account_id, remote_name, display_name, role, uidvalidity,
                     backfill_uid_low, last_reconciled_at)
                 VALUES (1, 1, 'INBOX', 'Inbox', 'inbox', 1, 1, 0), (2, 1, 'Work', 'Work', NULL, 1, 1, 0),
                        (3, 1, 'Trash', 'Trash', 'trash', 1, 1, 0),
                        (4, 1, 'Archive', 'Archive', 'archive', 1, 1, 0),
                        (5, 1, 'All', 'All', 'all', 1, 1, 0),
                        (6, 2, 'INBOX', 'Inbox', 'inbox', 1, 1, 0),
                        (7, 1, 'Spam', 'Spam', 'junk', 1, 1, 0);",
            )?;
            Ok(())
        })
        .await;
    fixture
}

fn message(number: u32, uid: u32) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{number}@example.com")),
        subject: Some(number.to_string()),
        received_at: i64::from(number),
        ..NewMessage::default()
    }
}

fn gmail(number: u32, uid: u32) -> NewMessage {
    NewMessage {
        gm_msgid: Some(number.into()),
        ..message(number, uid)
    }
}

type Shown = BTreeSet<(i64, i64)>;

impl Fixture {
    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> T {
        self.store.write(work).await.unwrap()
    }

    async fn save(&self, folder: i64, message: NewMessage) {
        let account = if folder == OTHER_ACCOUNT { 2 } else { 1 };
        self.write(move |tx| messages::save(tx, account, folder, &message))
            .await;
    }

    async fn move_to(&self, messages: &[i64], within: &[i64], to: i64) -> Outcome {
        let (messages, within) = (messages.to_vec(), within.to_vec());
        self.write(move |tx| moves::move_to(tx, &messages, &within, to, 0))
            .await
    }

    async fn delete(&self, messages: &[i64], within: &[i64], for_good: bool) -> Outcome {
        let (messages, within) = (messages.to_vec(), within.to_vec());
        self.write(move |tx| moves::delete(tx, &messages, &within, for_good, 0))
            .await
    }

    async fn next(&self) -> Option<Batch> {
        self.write(|tx| {
            let Next::Now {
                operation_id,
                folder,
                ..
            } = operations::next(tx, 1, 0, MAX_PAUSE)?
            else {
                return Ok(None);
            };
            operations::begin(tx, operation_id, folder.id, 100, 0)
        })
        .await
    }

    async fn complete(&self, batch: Batch, new_uids: &[(u32, u32)]) -> Vec<i64> {
        let new_uids = new_uids.to_vec();
        let folders = self.write(move |tx| moves::complete(tx, &batch, &new_uids));
        folders.await.into_iter().map(|folder| folder.id).collect()
    }

    /// Folders with the messages in them, as the user sees it.
    async fn shown(&self) -> Shown {
        let read = self.store.read(|tx| {
            let mut shown = Shown::new();
            for folder in [INBOX, WORK, TRASH, ARCHIVE, ALL, OTHER_ACCOUNT, JUNK] {
                let rows = messages::list(tx, &[folder], Rows::Messages, 0, 1000)?;
                assert_eq!(
                    messages::count(tx, folder, Rows::Messages)? as usize,
                    rows.len()
                );
                let conversations = messages::list(tx, &[folder], Rows::Conversations, 0, 1000)?;
                assert_eq!(
                    messages::count(tx, folder, Rows::Conversations)? as usize,
                    conversations.len()
                );
                shown.extend(rows.iter().map(|row| (folder, row.message_id)));
            }
            Ok(shown)
        });
        read.await.unwrap()
    }

    async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }

    async fn is_clean(&self) {
        for sql in [
            "SELECT count(*) FROM operations",
            "SELECT count(*) FROM departures",
            "SELECT count(*) FROM placements WHERE uid < 0",
        ] {
            assert_eq!(self.count(sql).await, 0, "{sql}");
        }
    }
}

#[tokio::test]
async fn a_moved_message_is_only_shown_in_its_new_folder() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(INBOX, message(2, 12)).await;
    fixture.save(OTHER_ACCOUNT, message(3, 13)).await;
    let outcome = fixture
        .move_to(&[1, 3, 99], &[INBOX, OTHER_ACCOUNT], WORK)
        .await;
    assert_eq!(outcome.accounts, BTreeSet::from([1]));
    assert_eq!(outcome.impossible, 1, "of another account");
    let expected = Shown::from([(WORK, 1), (INBOX, 2), (OTHER_ACCOUNT, 3)]);
    assert_eq!(fixture.shown().await, expected);

    // The server still has it in the old folder, and that is where its content comes from.
    let read = fixture.store.read(|tx| {
        assert_eq!(messages::uids_up_to(tx, INBOX, 100, 100)?, [11, 12]);
        assert_eq!(messages::count_known(tx, INBOX)?, 2);
        assert!(messages::uids_up_to(tx, WORK, 100, 100)?.is_empty());
        assert_eq!(messages::count_known(tx, WORK)?, 0);
        let source = bodies::source(tx, 1)?.unwrap();
        let locations = source.locations.iter().map(|l| (l.folder_id, l.uid));
        assert_eq!(locations.collect::<Vec<_>>(), [(INBOX, 11)]);
        Ok(())
    });
    read.await.unwrap();
    fixture.save(INBOX, message(1, 11)).await;
    assert_eq!(fixture.shown().await, expected);

    let batch = fixture.next().await.unwrap();
    assert_eq!(
        batch.change,
        Change::Move {
            from: INBOX,
            to: WORK
        }
    );
    assert_eq!(
        (batch.folder_id, &batch.messages[..]),
        (INBOX, &[(1, 11)][..])
    );
    let unknown = fixture.complete(batch, &[(11, 21)]).await;
    assert!(unknown.is_empty(), "nothing is left to find out");
    fixture.is_clean().await;
    // Sync finds it where it is expected.
    fixture.save(WORK, message(1, 21)).await;
    assert_eq!(fixture.shown().await, expected);
}

/// Without the UIDPLUS extension, or if the answer was lost.
#[tokio::test]
async fn a_message_with_an_unknown_uid_is_recognized() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(INBOX, message(2, 12)).await;
    fixture.move_to(&[1, 2], &[INBOX], WORK).await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(fixture.complete(batch, &[]).await, [WORK]);
    fixture.save(WORK, message(1, 21)).await;
    // The other one was deleted there by somebody else before it was seen.
    fixture.write(|tx| moves::tidy(tx, WORK)).await;
    assert_eq!(fixture.shown().await, Shown::from([(WORK, 1)]));
    fixture.is_clean().await;
}

#[tokio::test]
async fn moving_back_before_it_was_sent_leaves_nothing_to_do() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.move_to(&[1], &[INBOX], WORK).await;
    fixture.move_to(&[1], &[WORK], ARCHIVE).await;
    let batch = fixture.next().await.unwrap();
    let change = Change::Move {
        from: INBOX,
        to: ARCHIVE,
    };
    assert_eq!(batch.change, change, "in one step");

    // From here on, the server may have done it.
    fixture.move_to(&[1], &[ARCHIVE], INBOX).await;
    assert_eq!(fixture.shown().await, Shown::from([(INBOX, 1)]));
    fixture.complete(batch, &[(11, 41)]).await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        (batch.folder_id, &batch.messages[..]),
        (ARCHIVE, &[(1, 41)][..])
    );
    fixture.complete(batch, &[(41, 15)]).await;
    assert_eq!(fixture.shown().await, Shown::from([(INBOX, 1)]));
    fixture.is_clean().await;

    fixture.move_to(&[1], &[INBOX], WORK).await;
    fixture.move_to(&[1], &[WORK], INBOX).await;
    fixture.is_clean().await;
    assert_eq!(fixture.shown().await, Shown::from([(INBOX, 1)]));
}

#[tokio::test]
async fn deleting_for_good_has_to_be_confirmed() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(TRASH, message(2, 32)).await;
    let count = |tx: &Transaction<'_>| moves::count_final(tx, &[1, 2], &[]);
    assert_eq!(fixture.store.read(count).await.unwrap(), 1);
    fixture.delete(&[1, 2], &[], false).await;
    let expected = Shown::from([(TRASH, 1), (TRASH, 2)]);
    assert_eq!(fixture.shown().await, expected);

    fixture.delete(&[1, 2], &[TRASH], true).await;
    assert!(fixture.shown().await.is_empty());
    // The server may refuse, so the messages are not forgotten yet.
    fixture
        .write(|tx| messages::remove_orphans(tx, 1, 10))
        .await;
    assert_eq!(fixture.count("SELECT count(*) FROM messages").await, 2);
    let mut deleted = BTreeMap::new();
    while let Some(batch) = fixture.next().await {
        assert_eq!(
            batch.change,
            Change::Delete {
                from: batch.folder_id
            }
        );
        deleted.insert(batch.folder_id, batch.messages.clone());
        fixture.complete(batch, &[]).await;
    }
    // The first one never went to the trash of the server.
    let expected = [(INBOX, vec![(1, 11)]), (TRASH, vec![(2, 32)])];
    assert_eq!(deleted, expected.into());
    fixture.is_clean().await;
    fixture
        .write(|tx| messages::remove_orphans(tx, 1, 10))
        .await;
    assert_eq!(fixture.count("SELECT count(*) FROM messages").await, 0);

    // An account without a trash.
    fixture.save(OTHER_ACCOUNT, message(3, 13)).await;
    let outcome = fixture.delete(&[3], &[], false).await;
    assert_eq!(outcome, Outcome::default());
    assert_eq!(fixture.shown().await, Shown::from([(OTHER_ACCOUNT, 3)]));
}

#[tokio::test]
async fn failures_are_found_out_from_the_server() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(INBOX, message(2, 12)).await;
    fixture.move_to(&[1, 2], &[INBOX], WORK).await;
    let batch = fixture.next().await.unwrap();
    // The user was faster than the answer.
    fixture.delete(&[2], &[WORK], false).await;
    let folders = fixture
        .write(move |tx| operations::fail(tx, &batch, "server_error"))
        .await;
    let folders: Vec<_> = folders
        .iter()
        .map(|folder| (folder.id, folder.last_reconciled_at))
        .collect();
    assert_eq!(
        folders,
        [(INBOX, None), (WORK, None)],
        "compared completely"
    );
    assert!(fixture.shown().await.is_empty());
    assert!(fixture.next().await.is_none());
    for number in [1, 2] {
        fixture.save(INBOX, message(number, 10 + number)).await;
    }
    let expected = Shown::from([(INBOX, 1), (INBOX, 2)]);
    assert_eq!(fixture.shown().await, expected);

    let failures = async || fixture.store.read(operations::failures).await.unwrap();
    let failure = failures().await.pop().unwrap();
    assert_eq!(
        failure.change,
        Change::Move {
            from: INBOX,
            to: WORK
        }
    );
    assert_eq!(failure.messages, 2);

    // Trying again only concerns those that are still there.
    fixture.move_to(&[2], &[INBOX], ARCHIVE).await;
    assert_eq!(failures().await[0].messages, 1);
    let id = failure.id;
    fixture.write(move |tx| operations::retry(tx, id, 0)).await;
    let expected = Shown::from([(WORK, 1), (ARCHIVE, 2)]);
    assert_eq!(fixture.shown().await, expected);
    assert!(failures().await.is_empty());
}

/// The labels of Gmail are folders, but a message is only there once.
#[tokio::test]
async fn gmail_has_labels_instead_of_folders() {
    let fixture = fixture().await;
    for (folder, uid) in [(INBOX, 11), (WORK, 21), (ALL, 51)] {
        fixture.save(folder, gmail(1, uid)).await;
    }
    // Archiving takes it out of the inbox, and is the same as moving it to all mail.
    fixture
        .write(|tx| moves::archive(tx, &[1], &[ALL], 0))
        .await;
    assert_eq!(fixture.shown().await, Shown::from([(WORK, 1), (ALL, 1)]));
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        batch.change,
        Change::Move {
            from: INBOX,
            to: ALL
        }
    );
    fixture.complete(batch, &[(11, 51)]).await;
    fixture.is_clean().await;
    let again = fixture
        .write(|tx| moves::archive(tx, &[1], &[ALL], 0))
        .await;
    assert_eq!(again.impossible, 0);
    fixture.is_clean().await;

    // Moving it from all mail replaces a label.
    fixture.move_to(&[1], &[ALL], INBOX).await;
    assert_eq!(fixture.shown().await, Shown::from([(INBOX, 1), (ALL, 1)]));
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        batch.change,
        Change::Move {
            from: WORK,
            to: INBOX
        }
    );
    fixture.complete(batch, &[(21, 12)]).await;

    // In the trash, it has no labels. Taking that back restores them.
    fixture.delete(&[1], &[ALL], false).await;
    assert_eq!(fixture.shown().await, Shown::from([(TRASH, 1)]));
    fixture.move_to(&[1], &[TRASH], INBOX).await;
    assert_eq!(fixture.shown().await, Shown::from([(INBOX, 1), (ALL, 1)]));
    fixture.is_clean().await;

    fixture.delete(&[1], &[INBOX], false).await;
    for (folder, uid) in [(INBOX, 12), (ALL, 51)] {
        fixture.save(folder, gmail(1, uid)).await;
    }
    assert_eq!(fixture.shown().await, Shown::from([(TRASH, 1)]));
    let batch = fixture.next().await.unwrap();
    let uid = batch.messages[0].1;
    fixture.complete(batch, &[(uid, 31)]).await;
    assert!(fixture.next().await.is_none(), "once is enough");
    assert_eq!(fixture.shown().await, Shown::from([(TRASH, 1)]));
    fixture.is_clean().await;
}

#[tokio::test]
async fn junk_goes_to_its_folder_and_back_to_the_inbox() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(WORK, message(2, 21)).await;
    fixture.save(JUNK, message(3, 71)).await;
    fixture.save(OTHER_ACCOUNT, message(4, 61)).await;
    let junk = async |ids: &'static [i64], within: &'static [i64], is_junk| {
        let junk = move |tx: &Transaction<'_>| moves::junk(tx, ids, within, is_junk, 0);
        fixture.write(junk).await
    };
    // One is junk already, and one account has no folder for it.
    let outcome = junk(&[1, 2, 3, 4], &[], true).await;
    assert_eq!(outcome.impossible, 1);
    assert_eq!(outcome.accounts, BTreeSet::from([1]));
    let expected = Shown::from([(JUNK, 1), (JUNK, 2), (JUNK, 3), (OTHER_ACCOUNT, 4)]);
    assert_eq!(fixture.shown().await, expected);
    // Only what is there can come from there.
    junk(&[2, 3, 4], &[], false).await;
    let expected = Shown::from([(JUNK, 1), (INBOX, 2), (INBOX, 3), (OTHER_ACCOUNT, 4)]);
    assert_eq!(fixture.shown().await, expected);

    // At Gmail, junk has no other labels.
    for (folder, uid) in [(INBOX, 15), (WORK, 25), (ALL, 55)] {
        fixture.save(folder, gmail(5, uid)).await;
    }
    junk(&[5], &[INBOX], true).await;
    let of_gmail = async || {
        let mut shown = fixture.shown().await;
        shown.retain(|(_, id)| *id == 5);
        shown
    };
    assert_eq!(of_gmail().await, Shown::from([(JUNK, 5)]));
    junk(&[5], &[JUNK], false).await;
    assert_eq!(
        of_gmail().await,
        Shown::from([(INBOX, 5), (WORK, 5), (ALL, 5)])
    );
}

/// Copies on other servers are independent.
#[tokio::test]
async fn only_the_copy_that_the_user_sees_is_moved() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(WORK, message(1, 21)).await;
    fixture.delete(&[1], &[INBOX], false).await;
    assert_eq!(fixture.shown().await, Shown::from([(TRASH, 1), (WORK, 1)]));
    // A search does not show which one it is.
    fixture.move_to(&[1], &[], ARCHIVE).await;
    let copies = "SELECT count(*) FROM placements WHERE folder_id = 4";
    assert_eq!(fixture.count(copies).await, 2);
}

#[tokio::test]
async fn moves_survive_folders_that_are_reset() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    fixture.save(INBOX, message(2, 12)).await;
    fixture.move_to(&[1, 2], &[INBOX], WORK).await;
    for folder in [INBOX, WORK] {
        fixture
            .write(move |tx| {
                folders::open(tx, folder, 2)?;
                Ok(())
            })
            .await;
    }
    let expected = Shown::from([(WORK, 1), (WORK, 2)]);
    assert_eq!(fixture.shown().await, expected);
    assert!(fixture.next().await.is_none(), "the UIDs are unknown");
    fixture.save(INBOX, message(1, 61)).await;
    assert_eq!(fixture.shown().await, expected);
    // The other one is not there anymore.
    fixture.write(|tx| moves::tidy(tx, INBOX)).await;
    assert_eq!(fixture.shown().await, Shown::from([(WORK, 1)]));
    let batch = fixture.next().await.unwrap();
    assert_eq!(batch.messages, [(1, 61)]);
}

/// Flags that were changed before and after a move arrive as well.
#[tokio::test]
async fn flags_follow_a_moved_message() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    let set = |flag| move |tx: &Transaction<'_>| operations::set_flag(tx, &[1], flag, true, 0);
    fixture.write(set(Flag::Seen)).await;
    fixture.move_to(&[1], &[INBOX], WORK).await;
    fixture.write(set(Flag::Flagged)).await;
    let batch = fixture.next().await.unwrap();
    assert!(matches!(batch.change, Change::Move { .. }));
    fixture.complete(batch, &[(11, 21)]).await;
    for _ in 0..2 {
        let batch = fixture.next().await.unwrap();
        assert_eq!(
            (batch.folder_id, &batch.messages[..]),
            (WORK, &[(1, 21)][..])
        );
        fixture
            .write(move |tx| operations::complete(tx, &batch))
            .await;
    }
    fixture.is_clean().await;
    let both = "SELECT count(*) FROM placements WHERE seen AND flagged AND server_seen IS NULL";
    assert_eq!(fixture.count(both).await, 1);
}

#[tokio::test]
async fn conversations_follow_their_messages() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    let answer = NewMessage {
        in_reply_to: Some("1@example.com".to_owned()),
        ..message(2, 12)
    };
    fixture.save(INBOX, answer).await;
    let read = fixture
        .store
        .read(|tx| threads::in_folders(tx, &[1], &[INBOX]));
    let mut ids = read.await.unwrap();
    ids.sort_unstable();
    assert_eq!(ids, [1, 2]);
    // `shown` compares the counts as well.
    for (messages, expected) in [
        (&[2][..], [(INBOX, 1), (WORK, 2)]),
        (&[1], [(WORK, 1), (WORK, 2)]),
    ] {
        fixture.move_to(messages, &[INBOX], WORK).await;
        assert_eq!(fixture.shown().await, expected.into());
    }
    let latest = "SELECT count(*) FROM placements WHERE is_latest = 1";
    assert_eq!(fixture.count(latest).await, 1);
}

/// The server: UIDs with message numbers for each folder.
#[derive(Clone, Default)]
struct Server {
    folders: BTreeMap<i64, BTreeMap<u32, u32>>,
    next_uid: u32,
}

impl Server {
    fn add(&mut self, folder: i64, number: u32) -> u32 {
        self.next_uid += 1;
        self.folders
            .entry(folder)
            .or_default()
            .insert(self.next_uid, number);
        self.next_uid
    }

    /// Returns the new UIDs.
    fn relocate(&mut self, from: i64, uids: &[u32], to: Option<i64>) -> Vec<(u32, u32)> {
        let mut new = Vec::new();
        for uid in uids {
            if let Some(number) = self.folders.entry(from).or_default().remove(uid)
                && let Some(to) = to
            {
                new.push((*uid, self.add(to, number)));
            }
        }
        new
    }

    /// Brings a folder up to date as `mail-engine` does.
    async fn sync(&self, fixture: &Fixture, folder: i64) {
        let state = self.folders.get(&folder).cloned().unwrap_or_default();
        fixture
            .write(move |tx| {
                let known = messages::uids_up_to(tx, folder, u32::MAX, 1000)?;
                let new = state.iter().filter(|(uid, _)| !known.contains(uid));
                for (uid, number) in new {
                    messages::save(tx, 1, folder, &message(*number, *uid))?;
                }
                let gone: Vec<_> = known
                    .into_iter()
                    .filter(|uid| !state.contains_key(uid))
                    .collect();
                messages::remove(tx, folder, &gone)?;
                moves::tidy(tx, folder)
            })
            .await;
    }
}

/// The user moves messages around while answers get lost and sync comes in between. In the end, both
/// sides are the same, every message is there exactly once, and where the user put it last.
#[tokio::test(flavor = "multi_thread")]
async fn both_sides_agree_in_the_end() {
    let mut runs = JoinSet::new();
    for seed in 0..30 {
        runs.spawn(agree_in_the_end(seed));
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

async fn agree_in_the_end(seed: u64) {
    const FOLDERS: [i64; 4] = [INBOX, WORK, TRASH, ARCHIVE];
    let mut rng = Rng::with_seed(seed);
    let fixture = fixture().await;
    let mut server = Server::default();
    let mut wanted: BTreeMap<i64, Option<i64>> = BTreeMap::new();
    for number in 1..=5 {
        let uid = server.add(INBOX, number);
        fixture.save(INBOX, message(number, uid)).await;
        wanted.insert(number.into(), Some(INBOX));
    }
    for step in 0..150 {
        let is_ending = step >= 100;
        match rng.u8(if is_ending { 4..10 } else { 0..10 }) {
            0..=2 => {
                let id = rng.i64(1..=5);
                let Some(from) = wanted[&id] else { continue };
                let to = rng.choice(FOLDERS).unwrap();
                fixture.move_to(&[id], &[from], to).await;
                wanted.insert(id, Some(to));
            }
            3 => {
                let id = rng.i64(1..=5);
                if wanted[&id] == Some(TRASH) && rng.bool() {
                    fixture.delete(&[id], &[TRASH], true).await;
                    wanted.insert(id, None);
                }
            }
            4..=5 => server.sync(&fixture, rng.choice(FOLDERS).unwrap()).await,
            _ => {
                let Some(batch) = fixture.next().await else {
                    continue;
                };
                let uids: Vec<_> = batch.messages.iter().map(|(_, uid)| *uid).collect();
                let to = match batch.change {
                    Change::Move { to, .. } => Some(to),
                    Change::Delete { .. } => None,
                    Change::Flag { .. } => unreachable!(),
                };
                let fate = if is_ending {
                    rng.u8(0..2)
                } else {
                    rng.u8(0..4)
                };
                if fate == 3 {
                    // It did not even arrive.
                    continue;
                }
                let new_uids = server.relocate(batch.folder_id, &uids, to);
                if fate == 2 {
                    // The user goes on, and the answer never arrives.
                    let (id, _) = batch.messages[0];
                    if let Some(from) = wanted[&id] {
                        let to = rng.choice(FOLDERS).unwrap();
                        fixture.move_to(&[id], &[from], to).await;
                        wanted.insert(id, Some(to));
                    }
                    continue;
                }
                let known = if fate == 0 { &new_uids[..] } else { &[] };
                for folder in fixture.complete(batch, known).await {
                    server.sync(&fixture, folder).await;
                }
            }
        }
        // The user always sees what they did.
        let expected: Shown = wanted
            .iter()
            .filter_map(|(id, folder)| Some(((*folder)?, *id)))
            .collect();
        assert_eq!(fixture.shown().await, expected, "seed {seed}, step {step}");
    }
    for folder in FOLDERS {
        server.sync(&fixture, folder).await;
    }
    assert!(fixture.next().await.is_none(), "seed {seed}");
    fixture.is_clean().await;
    let mut on_server = Shown::new();
    for (folder, messages) in &server.folders {
        for number in messages.values() {
            assert!(on_server.insert((*folder, (*number).into())), "twice");
        }
    }
    assert_eq!(fixture.shown().await, on_server, "seed {seed}");
}

/// Not only the flags of the list, but also what the server is known to have.
#[tokio::test]
async fn a_moved_message_keeps_its_flags() {
    let fixture = fixture().await;
    let flagged = Flags {
        flagged: true,
        answered: true,
        ..Flags::default()
    };
    let new = NewMessage {
        flags: flagged,
        ..message(1, 11)
    };
    fixture.save(INBOX, new).await;
    fixture.move_to(&[1], &[INBOX], WORK).await;
    let list = |tx: &Transaction<'_>| messages::list(tx, &[WORK], Rows::Messages, 0, 10);
    assert_eq!(fixture.store.read(list).await.unwrap()[0].flags, flagged);
}
