//! Messages that are moved and deleted before the server knows, next to a sync that keeps reporting
//! where it has them.

use std::ops::Range;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction, bodies, folder_changes, folders,
    messages::{self, Flags, NewMessage, Rows},
    moves::{self, Origin, Outcome},
    operations::{self, Batch, Change, Flag, Next},
    sorting::Section,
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
    secrets: Arc<MemorySecretStore>,
    dir: TempDir,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let store = Store::open(dir.path(), &*secrets).unwrap();
    let fixture = Fixture {
        store,
        secrets,
        dir,
    };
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
                let rows =
                    messages::list(tx, &[folder], Section::Everything, Rows::Messages, 0, 1000)?;
                assert_eq!(
                    messages::count(tx, folder, Section::Everything, Rows::Messages)? as usize,
                    rows.len()
                );
                let conversations = messages::list(
                    tx,
                    &[folder],
                    Section::Everything,
                    Rows::Conversations,
                    0,
                    1000,
                )?;
                assert_eq!(
                    messages::count(tx, folder, Section::Everything, Rows::Conversations)? as usize,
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
    // The other one is gone.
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

/// The user moves messages around while answers get lost and sync comes in between. In the end,
/// both sides are the same, every message is there exactly once, and where the user put it last.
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
                    Change::Flag { .. } | Change::Copy { .. } => unreachable!(),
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
    let list = |tx: &Transaction<'_>| {
        messages::list(tx, &[WORK], Section::Everything, Rows::Messages, 0, 10)
    };
    assert_eq!(fixture.store.read(list).await.unwrap()[0].flags, flagged);
}

impl Fixture {
    async fn undo(&self, origins: &[Origin]) -> moves::Undone {
        let origins = origins.to_vec();
        self.write(move |tx| moves::undo(tx, &origins, 0)).await
    }

    async fn junk(&self, messages: &[i64], within: &[i64], is_junk: bool) -> Outcome {
        let (messages, within) = (messages.to_vec(), within.to_vec());
        self.write(move |tx| moves::junk(tx, &messages, &within, is_junk, 0))
            .await
    }

    /// Where a message is, as the user sees it.
    async fn folders_of(&self, id: i64) -> Vec<i64> {
        let shown = self.shown().await.into_iter();
        let shown: Vec<_> = shown.filter(|(_, m)| *m == id).map(|(f, _)| f).collect();
        // What the results of a search say.
        let folders = self.write(move |tx| messages::folders(tx, id)).await;
        assert_eq!(folders, shown);
        shown
    }
}

/// Whether the server has not heard of it, has just been told, or has done it.
#[tokio::test]
async fn a_move_can_be_undone_at_any_time() {
    let fixture = fixture().await;
    for number in 1..=3 {
        fixture.save(INBOX, message(number, 10 + number)).await;
    }
    // Not sent yet: nothing is left to do.
    let origins = fixture.delete(&[1, 2, 3], &[INBOX], false).await.origins;
    let undone = fixture.undo(&origins).await;
    assert_eq!((undone.messages.len(), undone.left), (3, 0));
    assert_eq!(undone.accounts, BTreeSet::from([1]));
    let all = Shown::from([(INBOX, 1), (INBOX, 2), (INBOX, 3)]);
    assert_eq!(fixture.shown().await, all);
    fixture.is_clean().await;

    // On its way: the other direction waits for the answer.
    let origins = fixture.move_to(&[1], &[INBOX], WORK).await.origins;
    let batch = fixture.next().await.unwrap();
    fixture.undo(&origins).await;
    assert_eq!(fixture.shown().await, all);
    let again = fixture.next().await.unwrap();
    assert_eq!(again, batch, "the first one again");
    fixture.complete(batch, &[(11, 21)]).await;
    let back = fixture.next().await.unwrap();
    let change = Change::Move {
        from: WORK,
        to: INBOX,
    };
    assert_eq!((back.change, &back.messages[..]), (change, &[(1, 21)][..]));
    fixture.complete(back, &[(21, 14)]).await;
    assert_eq!(fixture.shown().await, all);
    fixture.is_clean().await;

    // Done, and one of the messages was moved on by the user.
    let origins = fixture.move_to(&[1, 2], &[INBOX], WORK).await.origins;
    let batch = fixture.next().await.unwrap();
    fixture.complete(batch, &[(14, 22), (12, 23)]).await;
    fixture.move_to(&[2], &[WORK], ARCHIVE).await;
    let undone = fixture.undo(&origins).await;
    assert_eq!((&undone.messages[..], undone.left), (&[1][..], 1));
    let expected = Shown::from([(INBOX, 1), (ARCHIVE, 2), (INBOX, 3)]);
    assert_eq!(fixture.shown().await, expected);

    // What is gone for good stays gone.
    fixture.save(TRASH, message(4, 34)).await;
    let outcome = fixture.delete(&[4], &[TRASH], true).await;
    assert!(outcome.origins.is_empty());
}

/// The answer to a move is lost, the user undoes it, and the server gives the old folder new UIDs.
/// The first move must not be sent again for the message that came back: that is the only copy.
#[tokio::test]
async fn undoing_waits_until_it_is_known_what_came_of_the_move() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11)).await;
    let origins = fixture.move_to(&[1], &[INBOX], WORK).await.origins;
    // The server does it, but its answer never arrives.
    fixture.next().await.unwrap();
    fixture.undo(&origins).await;
    fixture
        .write(|tx| {
            folders::open(tx, INBOX, 2)?;
            Ok(())
        })
        .await;
    fixture.save(WORK, message(1, 21)).await;
    assert!(fixture.next().await.is_none(), "it can be in both");
    assert_eq!(fixture.folders_of(1).await, [INBOX]);
    // This makes it certain that it has left the inbox.
    fixture.write(|tx| moves::tidy(tx, INBOX)).await;
    let back = fixture.next().await.unwrap();
    assert_eq!((back.folder_id, &back.messages[..]), (WORK, &[(1, 21)][..]));
    fixture.complete(back, &[(21, 12)]).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX]);
    fixture.is_clean().await;
}

#[tokio::test]
async fn undoing_needs_the_old_folder() {
    let fixture = fixture().await;
    fixture.save(WORK, message(1, 21)).await;
    let origins = fixture.move_to(&[1], &[WORK], ARCHIVE).await.origins;
    let delete = |tx: &Transaction<'_>| folder_changes::delete(tx, WORK, false, 0);
    fixture.write(delete).await.unwrap();
    let undone = fixture.undo(&origins).await;
    assert_eq!((undone.messages.len(), undone.left), (0, 1));
    assert_eq!(fixture.folders_of(1).await, [ARCHIVE]);
}

/// Deleting a message at Gmail takes all labels from it. They come back one by one.
#[tokio::test]
async fn undoing_gives_labels_back() {
    for is_junk in [false, true] {
        let fixture = fixture().await;
        let bin = if is_junk { JUNK } else { TRASH };
        let remove = async || {
            let outcome = if is_junk {
                fixture.junk(&[1], &[INBOX], true).await
            } else {
                fixture.delete(&[1], &[INBOX], false).await
            };
            outcome.origins
        };
        let labels = [INBOX, WORK, ALL];
        for (folder, uid) in [(INBOX, 11), (WORK, 21), (ALL, 51)] {
            fixture.save(folder, gmail(1, uid)).await;
        }
        let origins = remove().await;
        fixture.undo(&origins).await;
        assert_eq!(fixture.folders_of(1).await, labels);
        fixture.is_clean().await;

        let origins = remove().await;
        let batch = fixture.next().await.unwrap();
        fixture.undo(&origins).await;
        assert_eq!(fixture.folders_of(1).await, labels);
        fixture.complete(batch, &[(11, 31)]).await;
        let back = fixture.next().await.unwrap();
        let change = Change::Move {
            from: bin,
            to: INBOX,
        };
        assert_eq!((back.change, &back.messages[..]), (change, &[(1, 31)][..]));
        fixture.complete(back, &[(31, 12)]).await;
        // Sync does not take away what is still to come.
        fixture.write(|tx| moves::tidy(tx, WORK)).await;
        let label = fixture.next().await.unwrap();
        assert_eq!(label.change, Change::Copy { to: WORK });
        assert_eq!(
            (label.folder_id, &label.messages[..]),
            (INBOX, &[(1, 12)][..])
        );
        // The answer is lost. First, all folders are compared.
        assert!(fixture.next().await.is_none());
        fixture.write(|tx| compared(tx, INBOX)).await;
        assert!(fixture.next().await.is_none());
        for folder in [WORK, TRASH, ARCHIVE, ALL, JUNK] {
            fixture.write(move |tx| compared(tx, folder)).await;
        }
        // It was copied after all, but nobody has noticed. Once more does no harm.
        let label = fixture.next().await.unwrap();
        fixture.complete(label, &[(12, 22)]).await;
        // Gmail has it in the folder with all mail by itself.
        fixture.save(ALL, gmail(1, 52)).await;
        assert!(fixture.next().await.is_none());
        assert_eq!(fixture.folders_of(1).await, labels);
        fixture.is_clean().await;
    }
}

/// Before the server has heard of it, nothing is left to do for the first message, and still
/// something may be for the next one.
#[tokio::test]
async fn several_messages_of_gmail_can_be_undone_at_once() {
    let labels = [INBOX, WORK, ALL];
    for way in ["delete", "junk", "archive", "move"] {
        for sent in 0..=3 {
            let fixture = fixture().await;
            for number in 1..=3 {
                for (folder, uid) in [(INBOX, 10), (WORK, 20), (ALL, 50)] {
                    fixture.save(folder, gmail(number, uid + number)).await;
                }
            }
            let act = async |ids: &'static [i64]| match way {
                "delete" => fixture.delete(ids, &[INBOX], false).await,
                "junk" => fixture.junk(ids, &[INBOX], true).await,
                "archive" => {
                    let archive = |tx: &Transaction<'_>| moves::archive(tx, ids, &[INBOX], 0);
                    fixture.write(archive).await
                }
                _ => fixture.move_to(ids, &[INBOX], ARCHIVE).await,
            };
            // The first ones are on their way already.
            let ids: &[i64] = &[1, 2, 3];
            let (first, rest) = ids.split_at(sent);
            let mut origins = Vec::new();
            if !first.is_empty() {
                origins.extend(act(first).await.origins);
                fixture.next().await.unwrap();
            }
            if !rest.is_empty() {
                origins.extend(act(rest).await.origins);
            }
            let undone = fixture.undo(&origins).await;
            let case = format!("{way}, {sent} sent");
            assert_eq!((undone.messages.len(), undone.left), (3, 0), "{case}");
            for id in 1..=3 {
                assert_eq!(fixture.folders_of(id).await, labels, "{case}");
            }
            if sent == 0 {
                fixture.is_clean().await;
            }
        }
    }
}

/// Taking an unsent deletion back restores the labels, also one whose adding is not confirmed yet.
#[tokio::test]
async fn a_move_that_has_no_answer_yet_survives_a_deletion_that_is_taken_back() {
    let fixture = fixture().await;
    for (folder, uid) in [(INBOX, 11), (WORK, 21), (ALL, 51)] {
        fixture.save(folder, gmail(1, uid)).await;
    }
    fixture.move_to(&[1], &[WORK], ARCHIVE).await;
    let batch = fixture.next().await.unwrap();
    fixture.delete(&[1], &[INBOX], false).await;
    fixture.move_to(&[1], &[TRASH], INBOX).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ARCHIVE, ALL]);
    assert_eq!(fixture.next().await.unwrap(), batch, "it is sent again");
    fixture.complete(batch, &[(21, 41)]).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ARCHIVE, ALL]);
    fixture.is_clean().await;
}

/// Archiving at Gmail only takes the message out of the inbox.
#[tokio::test]
async fn undoing_puts_messages_of_gmail_back_into_the_inbox() {
    let fixture = fixture().await;
    for (folder, uid) in [(INBOX, 11), (ALL, 51)] {
        fixture.save(folder, gmail(1, uid)).await;
    }
    let archive = async || {
        let archive = |tx: &Transaction<'_>| moves::archive(tx, &[1], &[INBOX], 0);
        fixture.write(archive).await.origins
    };
    let origins = archive().await;
    assert_eq!(fixture.folders_of(1).await, [ALL]);
    fixture.undo(&origins).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ALL]);
    fixture.is_clean().await;

    let origins = archive().await;
    let batch = fixture.next().await.unwrap();
    fixture.undo(&origins).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ALL]);
    assert_eq!(fixture.next().await.unwrap(), batch, "that comes first");
    fixture.complete(batch, &[(11, 51)]).await;
    let label = fixture.next().await.unwrap();
    assert_eq!(
        (label.change, label.folder_id),
        (Change::Copy { to: INBOX }, ALL)
    );
    // The server refuses it. The message is where the server has it.
    let id = label.operation_id;
    fixture
        .write(move |tx| operations::fail(tx, &label, "server_error"))
        .await;
    assert_eq!(fixture.folders_of(1).await, [ALL]);
    let failures = fixture.store.read(operations::failures).await.unwrap();
    assert_eq!(failures.len(), 1);
    assert_ne!(failures[0].id, id);
    let id = failures[0].id;
    fixture.write(move |tx| operations::retry(tx, id, 0)).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ALL]);
    // The user changes their mind before the server has heard of it.
    let origins = archive().await;
    assert_eq!(fixture.folders_of(1).await, [ALL]);
    fixture.undo(&origins).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ALL]);
    let label = fixture.next().await.unwrap();
    fixture.complete(label, &[(51, 13)]).await;
    assert_eq!(fixture.folders_of(1).await, [INBOX, ALL]);
    assert!(fixture.next().await.is_none());
    fixture.is_clean().await;
}

/// The seeds of the random runs. More of them take minutes, for example `COLIMAIL_SEEDS=0..500`.
fn seeds() -> Range<u64> {
    let Ok(wanted) = std::env::var("COLIMAIL_SEEDS") else {
        return 0..12;
    };
    let (from, to) = wanted.split_once("..").unwrap();
    from.parse().unwrap()..to.parse().unwrap()
}

/// The user moves messages around and undoes that at any moment, while the connection is lost at
/// every step, folders get new UIDs, and the server refuses something. When the application
/// restarts, nothing can be undone.
///
/// In the end, both sides are the same, every message is there exactly once, and where the user has
/// wanted it last.
#[tokio::test(flavor = "multi_thread")]
async fn undoing_at_any_moment_loses_and_doubles_nothing() {
    let mut runs = JoinSet::new();
    for seed in seeds() {
        runs.spawn(undo_at_any_moment(seed));
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

/// One thing that was done, with the message and where it went.
type Step = (Vec<Origin>, i64, i64, i64);

async fn undo_at_any_moment(seed: u64) {
    const FOLDERS: [i64; 4] = [INBOX, WORK, TRASH, ARCHIVE];
    let mut rng = Rng::with_seed(seed);
    // Servers without MOVE copy and then delete.
    let copies = seed.is_multiple_of(2);
    let mut fixture = fixture().await;
    let mut server = Server::default();
    let mut wanted: BTreeMap<i64, i64> = BTreeMap::new();
    let mut steps: Vec<Step> = Vec::new();
    let mut validity: BTreeMap<i64, u32> = FOLDERS.map(|folder| (folder, 1)).into();
    for number in 1..=4 {
        let uid = server.add(INBOX, number);
        fixture.save(INBOX, message(number, uid)).await;
        wanted.insert(number.into(), INBOX);
    }
    for step in 0..250 {
        let is_ending = step >= 180;
        match rng.u8(if is_ending { 8..20 } else { 0..20 }) {
            0..=2 => {
                let id = rng.i64(1..=4);
                let (from, to) = (wanted[&id], rng.choice(FOLDERS).unwrap());
                let origins = fixture.move_to(&[id], &[from], to).await.origins;
                if from != to {
                    steps.push((origins, id, from, to));
                }
                wanted.insert(id, to);
            }
            3..=6 => {
                // Mostly the last one, but the button is for the one that it was shown for.
                let index = steps.len().saturating_sub(1 + rng.usize(0..2));
                if index < steps.len() {
                    let (origins, id, from, to) = steps.remove(index);
                    let undone = fixture.undo(&origins).await;
                    let is_there = wanted[&id] == to;
                    assert_eq!(undone.left == 0, is_there, "seed {seed}, step {step}");
                    if is_there {
                        wanted.insert(id, from);
                    }
                }
            }
            7 => {
                // The application is started again.
                steps.clear();
                fixture = fixture.restarted().await;
            }
            8 if !is_ending => {
                let folder = rng.choice(FOLDERS).unwrap();
                let new = validity[&folder] + 1;
                validity.insert(folder, new);
                let messages = server.folders.remove(&folder).unwrap_or_default();
                for number in messages.into_values() {
                    server.add(folder, number);
                }
                fixture
                    .write(move |tx| {
                        folders::open(tx, folder, new)?;
                        tx.execute("UPDATE folders SET backfill_uid_low = 1", [])?;
                        Ok(())
                    })
                    .await;
                server.sync(&fixture, folder).await;
            }
            8..=10 => server.sync(&fixture, rng.choice(FOLDERS).unwrap()).await,
            _ => {
                let Some(batch) = fixture.next_after_a_look(&server, copies).await else {
                    continue;
                };
                let Change::Move { to, .. } = batch.change else {
                    unreachable!()
                };
                let uids: Vec<_> = batch.messages.iter().map(|(_, uid)| *uid).collect();
                // At which moment the connection is lost, if it is.
                let cut = if is_ending { 9 } else { rng.u8(0..9) };
                if cut == 0 {
                    continue;
                }
                if cut == 1 && !batch.is_copied {
                    // The server refuses. The messages are where it has them. After a copy, they
                    // would be in both folders.
                    fixture
                        .write(move |tx| operations::fail(tx, &batch, "server_error"))
                        .await;
                    for folder in FOLDERS {
                        server.sync(&fixture, folder).await;
                    }
                    for (folder, id) in fixture.shown().await {
                        wanted.insert(id, folder);
                    }
                    continue;
                }
                let mut known = Vec::new();
                if copies {
                    if !batch.is_copied {
                        for uid in &uids {
                            if let Some(&number) = server.folders[&batch.folder_id].get(uid) {
                                known.push((*uid, server.add(to, number)));
                            }
                        }
                        if cut == 2 {
                            continue;
                        }
                        if rng.bool() {
                            known.clear();
                        }
                        let (batch, known) = (batch.clone(), known.clone());
                        fixture
                            .write(move |tx| moves::copied(tx, &batch, &known))
                            .await;
                        if cut == 3 {
                            continue;
                        }
                    }
                    server.relocate(batch.folder_id, &uids, None);
                } else {
                    known = server.relocate(batch.folder_id, &uids, Some(to));
                }
                if cut == 4 {
                    continue;
                }
                if rng.bool() {
                    known.clear();
                }
                for folder in fixture.complete(batch, &known).await {
                    server.sync(&fixture, folder).await;
                }
            }
        }
        let expected: Shown = wanted.iter().map(|(id, folder)| (*folder, *id)).collect();
        assert_eq!(fixture.shown().await, expected, "seed {seed}, step {step}");
    }
    for _ in 0..3 {
        for folder in FOLDERS {
            server.sync(&fixture, folder).await;
        }
        while let Some(batch) = fixture.next_after_a_look(&server, copies).await {
            let uids: Vec<_> = batch.messages.iter().map(|(_, uid)| *uid).collect();
            let Change::Move { to, .. } = batch.change else {
                unreachable!()
            };
            let to = (!batch.is_copied).then_some(to);
            let known = server.relocate(batch.folder_id, &uids, to);
            fixture.complete(batch, &known).await;
        }
    }
    fixture.is_clean_but_failures().await;
    let mut on_server = Shown::new();
    for (folder, messages) in &server.folders {
        for number in messages.values() {
            let is_new = on_server.insert((*folder, (*number).into()));
            assert!(is_new, "twice, seed {seed}");
        }
    }
    assert_eq!(on_server.len(), 4, "seed {seed}");
    assert_eq!(fixture.shown().await, on_server, "seed {seed}");
}

impl Fixture {
    /// Opens the same data again, as after the end of the process.
    async fn restarted(self) -> Self {
        let Self {
            store,
            secrets,
            dir,
        } = self;
        store.close();
        let store = Store::open(dir.path(), &*secrets).unwrap();
        Self {
            store,
            secrets,
            dir,
        }
    }

    /// What to send next, after the engine has looked for a copy whose answer was lost.
    async fn next_after_a_look(&self, server: &Server, copies: bool) -> Option<Batch> {
        let next = self.write(|tx| operations::next(tx, 1, 0, MAX_PAUSE)).await;
        let Next::Now {
            change, attempts, ..
        } = next
        else {
            return None;
        };
        if let Change::Move { to, .. } = change
            && copies
            && attempts > 0
        {
            server.sync(self, to).await;
        }
        self.next().await
    }

    /// Failures stay until the user has seen them.
    async fn is_clean_but_failures(&self) {
        for sql in [
            "SELECT count(*) FROM operations WHERE state <> 'failed'",
            "SELECT count(*) FROM departures",
            "SELECT count(*) FROM placements WHERE uid < 0",
        ] {
            assert_eq!(self.count(sql).await, 0, "{sql}");
        }
    }
}

/// The same at Gmail, where the folders are labels and a message is only there once.
#[tokio::test(flavor = "multi_thread")]
async fn undoing_at_any_moment_restores_the_labels() {
    let mut runs = JoinSet::new();
    for seed in seeds() {
        runs.spawn(undo_labels(seed));
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

/// Gmail: the UIDs of each message in the folders that it is in.
#[derive(Default)]
struct Gmail {
    labels: BTreeMap<u32, BTreeMap<i64, u32>>,
    next_uid: u32,
}

impl Gmail {
    fn add(&mut self, number: u32, folder: i64) -> u32 {
        let labels = self.labels.entry(number).or_default();
        *labels.entry(folder).or_insert_with(|| {
            self.next_uid += 1;
            self.next_uid
        })
    }

    fn at(&self, folder: i64, uid: u32) -> Option<u32> {
        let mut all = self.labels.iter();
        all.find(|(_, labels)| labels.get(&folder) == Some(&uid))
            .map(|(number, _)| *number)
    }

    fn relocate(&mut self, from: i64, uid: u32, to: i64, is_copy: bool) -> Option<(u32, u32)> {
        let number = self.at(from, uid)?;
        if [TRASH, JUNK].contains(&to) {
            self.labels.get_mut(&number)?.clear();
        } else {
            let labels = self.labels.get_mut(&number)?;
            if !is_copy && from != ALL {
                labels.remove(&from);
            }
            self.add(number, ALL);
        }
        Some((uid, self.add(number, to)))
    }

    async fn sync(&self, fixture: &Fixture, folder: i64) {
        let state: BTreeMap<u32, u32> = self
            .labels
            .iter()
            .filter_map(|(number, labels)| Some((*labels.get(&folder)?, *number)))
            .collect();
        fixture
            .write(move |tx| {
                let known = messages::uids_up_to(tx, folder, u32::MAX, 1000)?;
                for (uid, number) in state.iter().filter(|(uid, _)| !known.contains(uid)) {
                    messages::save(tx, 1, folder, &gmail(*number, *uid))?;
                }
                let gone = known.into_iter().filter(|uid| !state.contains_key(uid));
                messages::remove(tx, folder, &gone.collect::<Vec<_>>())?;
                moves::tidy(tx, folder)?;
                compared(tx, folder)
            })
            .await;
    }
}

/// Records that everything in a folder is known.
fn compared(tx: &Transaction<'_>, folder: i64) -> Result<()> {
    let update = "UPDATE folders SET last_reconciled_at = 1 WHERE id = ?1";
    tx.execute(update, [folder])?;
    Ok(())
}

/// What was done with a message, and which labels it had before and after it.
type LabelStep = (Vec<Origin>, i64, BTreeSet<i64>, BTreeSet<i64>);

async fn undo_labels(seed: u64) {
    const LABELS: [i64; 3] = [INBOX, WORK, ARCHIVE];
    const FOLDERS: [i64; 6] = [INBOX, WORK, ARCHIVE, TRASH, JUNK, ALL];
    let mut rng = Rng::with_seed(seed);
    let mut fixture = fixture().await;
    fixture
        .write(|tx| {
            // Gmail has no such folder, so it is one more label here.
            tx.execute("UPDATE folders SET role = NULL WHERE id = ?1", [ARCHIVE])?;
            Ok(())
        })
        .await;
    let mut server = Gmail::default();
    let mut wanted: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    let mut steps: Vec<LabelStep> = Vec::new();
    for number in 1..=3 {
        let id = i64::from(number);
        let labels = BTreeSet::from([INBOX, if number == 1 { WORK } else { ARCHIVE }]);
        for &folder in labels.iter().chain([&ALL]) {
            let uid = server.add(number, folder);
            fixture.save(folder, gmail(number, uid)).await;
        }
        wanted.insert(id, labels);
    }
    for step in 0..200 {
        let is_ending = step >= 150;
        let id = rng.i64(1..=3);
        let before = wanted[&id].clone();
        match rng.u8(if is_ending { 8..20 } else { 0..20 }) {
            0..=2 => {
                let Some(&from) = rng.choice(&before) else {
                    continue;
                };
                let (origins, after) = match rng.u8(0..4) {
                    0 => (
                        fixture.delete(&[id], &[from], false).await.origins,
                        BTreeSet::from([TRASH]),
                    ),
                    1 => (
                        fixture.junk(&[id], &[from], true).await.origins,
                        BTreeSet::from([JUNK]),
                    ),
                    2 => {
                        let archive =
                            move |tx: &Transaction<'_>| moves::archive(tx, &[id], &[from], 0);
                        let mut after = before.clone();
                        after.remove(&INBOX);
                        (fixture.write(archive).await.origins, after)
                    }
                    _ => {
                        let to = rng.choice(LABELS).unwrap();
                        let mut after = before.clone();
                        after.remove(&from);
                        after.insert(to);
                        let origins = fixture.move_to(&[id], &[from], to).await.origins;
                        if [TRASH, JUNK].contains(&from) {
                            // Taking a deletion back like this restores all labels.
                            after.extend(fixture.folders_of(id).await);
                            after.remove(&ALL);
                        }
                        (origins, after)
                    }
                };
                if after == before {
                    continue;
                }
                wanted.insert(id, after.clone());
                steps.push((origins, id, before, after));
            }
            3..=6 => {
                let Some((origins, id, before, after)) = steps.pop() else {
                    continue;
                };
                // Everything after it was undone before, so all is as it was then.
                assert_eq!(wanted[&id], after);
                assert_eq!(fixture.undo(&origins).await.left, 0, "seed {seed}");
                wanted.insert(id, before);
            }
            7 => {
                steps.clear();
                fixture = fixture.restarted().await;
            }
            8..=10 => server.sync(&fixture, rng.choice(FOLDERS).unwrap()).await,
            _ => {
                let Some(batch) = fixture.next().await else {
                    continue;
                };
                let cut = if is_ending { 9 } else { rng.u8(0..6) };
                if cut == 0 {
                    continue;
                }
                let (to, is_copy) = match batch.change {
                    Change::Move { to, .. } => (to, false),
                    Change::Copy { to } => (to, true),
                    _ => unreachable!(),
                };
                let uids = batch.messages.iter().map(|(_, uid)| *uid);
                let known: Vec<_> = uids
                    .filter_map(|uid| server.relocate(batch.folder_id, uid, to, is_copy))
                    .collect();
                if cut == 1 {
                    continue;
                }
                let known = if rng.bool() { known } else { Vec::new() };
                for folder in fixture.complete(batch, &known).await {
                    server.sync(&fixture, folder).await;
                }
            }
        }
        for (id, labels) in &wanted {
            let mut shown: BTreeSet<_> = fixture.folders_of(*id).await.into_iter().collect();
            shown.remove(&ALL);
            assert_eq!(&shown, labels, "message {id}, seed {seed}, step {step}");
        }
    }
    for _ in 0..12 {
        for folder in FOLDERS {
            server.sync(&fixture, folder).await;
        }
        while let Some(batch) = fixture.next().await {
            let (to, is_copy) = match batch.change {
                Change::Move { to, .. } => (to, false),
                Change::Copy { to } => (to, true),
                _ => unreachable!(),
            };
            let uids = batch.messages.iter().map(|(_, uid)| *uid);
            let known: Vec<_> = uids
                .filter_map(|uid| server.relocate(batch.folder_id, uid, to, is_copy))
                .collect();
            fixture.complete(batch, &known).await;
        }
    }
    fixture.is_clean().await;
    for (id, labels) in &wanted {
        let number = u32::try_from(*id).unwrap();
        let mut on_server: BTreeSet<_> = server.labels[&number].keys().copied().collect();
        let shown: BTreeSet<_> = fixture.folders_of(*id).await.into_iter().collect();
        assert_eq!(shown, on_server, "seed {seed}");
        on_server.remove(&ALL);
        assert_eq!(&on_server, labels, "message {id}, seed {seed}");
    }
}
