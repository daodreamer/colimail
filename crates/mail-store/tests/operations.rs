//! Local changes that wait for the server, next to a sync that keeps reporting what it has.

use std::collections::{BTreeMap, BTreeSet};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction, folders,
    messages::{self, Flags, NewMessage, Rows},
    moves,
    operations::{self, Batch, Change, Flag, Next},
    read_all::{self, STEP},
    sorting::Section,
};
use tempfile::TempDir;
use tokio::task::JoinSet;

const INBOX: i64 = 1;
const WORK: i64 = 2;
const OTHER_ACCOUNT: i64 = 3;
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
                 INSERT INTO folders (id, account_id, remote_name, display_name, uidvalidity)
                 VALUES (1, 1, 'INBOX', 'Inbox', 1), (2, 1, 'Work', 'Work', 1),
                        (3, 2, 'INBOX', 'Inbox', 1);",
            )?;
            Ok(())
        })
        .await;
    fixture
}

fn message(number: u32, uid: u32, flags: Flags) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{number}@example.com")),
        flags,
        ..NewMessage::default()
    }
}

fn seen(seen: bool) -> Flags {
    Flags {
        seen,
        ..Flags::default()
    }
}

fn change(batch: &Batch) -> (Flag, bool) {
    match batch.change {
        Change::Flag { flag, value } => (flag, value),
        other => panic!("{other:?}"),
    }
}

/// Starts what comes next, which must exist.
fn begin(tx: &Transaction<'_>, account: i64, now: i64) -> Result<Batch> {
    match operations::next(tx, account, now, MAX_PAUSE)? {
        Next::Now {
            operation_id,
            folder,
            ..
        } => Ok(operations::begin(tx, operation_id, folder.id, 100, now + 10)?.unwrap()),
        other => panic!("{other:?}"),
    }
}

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

    async fn set(&self, messages: &[i64], flag: Flag, value: bool) -> BTreeSet<i64> {
        let messages = messages.to_vec();
        self.write(move |tx| operations::set_flag(tx, &messages, flag, value, 0))
            .await
    }

    async fn begin(&self, now: i64) -> Batch {
        self.write(move |tx| begin(tx, 1, now)).await
    }

    async fn is_idle(&self) -> bool {
        let next = |tx: &Transaction<'_>| operations::next(tx, 1, 0, MAX_PAUSE);
        matches!(self.write(next).await, Next::Nothing)
    }

    /// The flags of the messages in a folder as the user sees them, by message ID.
    async fn shown(&self, folder: i64) -> BTreeMap<i64, Flags> {
        let list = move |tx: &Transaction<'_>| {
            messages::list(tx, &[folder], Section::Everything, Rows::Messages, 0, 1000)
        };
        let rows = self.store.read(list).await.unwrap().into_iter();
        rows.map(|row| (row.message_id, row.flags)).collect()
    }

    async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }

    /// No waiting change means that nothing is hidden from the user either.
    async fn is_clean(&self) {
        for sql in [
            "SELECT count(*) FROM operations",
            "SELECT count(*) FROM operation_targets",
            "SELECT count(*) FROM placements
             WHERE server_seen IS NOT NULL OR server_flagged IS NOT NULL",
        ] {
            assert_eq!(self.count(sql).await, 0, "{sql}");
        }
    }
}

#[tokio::test]
async fn changes_are_shown_at_once_and_kept_until_the_server_has_them() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    fixture.save(INBOX, message(2, 12, seen(false))).await;
    fixture
        .save(OTHER_ACCOUNT, message(3, 13, seen(false)))
        .await;

    let accounts = fixture.set(&[1, 2, 3, 99], Flag::Seen, true).await;
    assert_eq!(accounts, BTreeSet::from([1, 2]));
    assert_eq!(fixture.shown(INBOX).await[&1], seen(true));
    assert_eq!(fixture.shown(OTHER_ACCOUNT).await[&3], seen(true));
    let unread = fixture
        .store
        .read(|tx| folders::unread(tx, 1, Section::Everything));
    assert_eq!(unread.await.unwrap(), [(INBOX, 0), (WORK, 0)]);

    // Sync still finds the old state, but also another change.
    let flags = Flags {
        flagged: true,
        ..Flags::default()
    };
    fixture
        .write(move |tx| messages::set_flags(tx, INBOX, 11, flags))
        .await;
    let both = Flags {
        seen: true,
        ..flags
    };
    assert_eq!(fixture.shown(INBOX).await[&1], both);

    let batch = fixture.begin(0).await;
    assert_eq!(change(&batch), (Flag::Seen, true));
    assert_eq!(batch.messages, [(1, 11), (2, 12)]);
    fixture
        .write(move |tx| operations::complete(tx, &batch))
        .await;
    assert!(fixture.is_idle().await);
    assert_eq!(fixture.shown(INBOX).await[&1], both);
    // The other account has its own queue.
    let batch = fixture.write(|tx| begin(tx, 2, 0)).await;
    fixture
        .write(move |tx| operations::complete(tx, &batch))
        .await;
    fixture.is_clean().await;

    // The server decides again after this.
    fixture
        .write(|tx| messages::set_flags(tx, INBOX, 11, seen(false)))
        .await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(false));
}

#[tokio::test]
async fn nothing_is_sent_for_changes_without_effect() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(true))).await;
    assert!(fixture.set(&[1], Flag::Seen, true).await.is_empty());
    assert!(!fixture.set(&[1], Flag::Seen, false).await.is_empty());
    assert!(fixture.set(&[1], Flag::Seen, true).await.is_empty());
    fixture.is_clean().await;

    // Somebody else has done the same.
    fixture.set(&[1], Flag::Flagged, true).await;
    let flags = Flags {
        flagged: true,
        ..seen(true)
    };
    fixture
        .write(move |tx| messages::set_flags(tx, INBOX, 11, flags))
        .await;
    assert!(fixture.is_idle().await);
    fixture.is_clean().await;
}

/// The server may have the first change although nobody has confirmed it. The second one has to be
/// sent even if it only restores what the server had before.
#[tokio::test]
async fn a_change_that_was_sent_is_not_forgotten() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    fixture.set(&[1], Flag::Seen, true).await;
    let first = fixture.begin(0).await;
    fixture.set(&[1], Flag::Seen, false).await;
    fixture
        .write(move |tx| operations::complete(tx, &first))
        .await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(false));

    let second = fixture.begin(0).await;
    assert!(!change(&second).1);
    fixture
        .write(move |tx| operations::complete(tx, &second))
        .await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(false));
    fixture.is_clean().await;
}

/// After the settings of the account have changed, nothing can be sent until sync has opened the
/// folder again. The second change seems to be done, but the first one is still to come.
#[tokio::test]
async fn a_later_change_waits_for_an_earlier_one() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    fixture.set(&[1], Flag::Seen, true).await;
    fixture.begin(0).await;
    fixture.set(&[1], Flag::Seen, false).await;
    fixture.write(|tx| folders::distrust(tx, 1)).await;
    assert!(fixture.is_idle().await);

    fixture
        .write(|tx| {
            folders::open(tx, INBOX, 2)?;
            Ok(())
        })
        .await;
    // The server had received the first one.
    fixture.save(INBOX, message(1, 51, seen(true))).await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(false));
    let batch = fixture.begin(1000).await;
    assert!(!change(&batch).1);
    fixture
        .write(move |tx| operations::complete(tx, &batch))
        .await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(false));
    fixture.is_clean().await;
}

/// Changes wait for the ones before them.
#[tokio::test]
async fn attempts_are_repeated_in_order_after_a_pause() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    fixture.set(&[1], Flag::Seen, true).await;
    fixture.set(&[1], Flag::Flagged, true).await;
    let first = fixture.begin(100).await;
    assert_eq!(change(&first).0, Flag::Seen);
    let next = |now| fixture.write(move |tx| operations::next(tx, 1, now, MAX_PAUSE));
    assert!(matches!(next(100).await, Next::Later(110)));
    let id = first.operation_id;
    fixture
        .write(move |tx| operations::set_error(tx, id, "busy"))
        .await;
    match next(110).await {
        Next::Now {
            operation_id,
            attempts,
            last_error,
            ..
        } => {
            assert_eq!((operation_id, attempts), (id, 1));
            assert_eq!(last_error.as_deref(), Some("busy"));
        }
        other => panic!("{other:?}"),
    }
    // The clock was set back by a lot.
    assert!(matches!(next(-5000).await, Next::Now { .. }));
}

#[tokio::test]
async fn failures_show_what_the_server_has() {
    let fixture = fixture().await;
    for number in 1..=3 {
        fixture
            .save(INBOX, message(number, 10 + number, seen(false)))
            .await;
    }
    fixture.set(&[1, 2, 3], Flag::Seen, true).await;
    let batch = fixture.begin(0).await;
    // It worked for one of them, which was found out by asking.
    fixture
        .write(move |tx| {
            messages::set_flags(tx, INBOX, 12, seen(true))?;
            operations::fail(tx, &batch, "server_error")
        })
        .await;
    let shown = fixture.shown(INBOX).await;
    assert_eq!([1, 2, 3].map(|id| shown[&id].seen), [false, true, false]);
    assert!(fixture.is_idle().await);

    let failures = async || fixture.store.read(operations::failures).await.unwrap();
    let failure = failures().await.pop().unwrap();
    assert_eq!(
        failure.change,
        Change::Flag {
            flag: Flag::Seen,
            value: true
        }
    );
    assert_eq!((failure.account_id, failure.messages), (1, 2));
    assert_eq!(failure.error.as_deref(), Some("server_error"));

    // Trying again replaces the failure, and failing again does not add another row.
    fixture.set(&[1], Flag::Seen, true).await;
    assert_eq!(failures().await[0].messages, 1);
    let batch = fixture.begin(0).await;
    fixture
        .write(move |tx| operations::fail(tx, &batch, "server_error"))
        .await;
    assert_eq!(failures().await, std::slice::from_ref(&failure));

    fixture
        .write(move |tx| operations::dismiss(tx, failure.id))
        .await;
    fixture.is_clean().await;
}

#[tokio::test]
async fn failures_can_be_tried_again_and_are_reported() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    fixture.save(INBOX, message(2, 12, seen(false))).await;
    fixture.set(&[1, 2], Flag::Seen, true).await;
    let batch = fixture.begin(0).await;
    let changes = fixture.store.subscribe();
    fixture
        .write(move |tx| operations::fail(tx, &batch, "server_error"))
        .await;
    assert_eq!(changes.next().await.accounts, BTreeSet::from([1]));
    let failures = async || fixture.store.read(operations::failures).await.unwrap();
    let id = failures().await[0].id;

    // One of them was changed elsewhere in the meantime.
    fixture
        .write(|tx| messages::set_flags(tx, INBOX, 12, seen(true)))
        .await;
    changes.next().await;
    let accounts = fixture.write(move |tx| operations::retry(tx, id, 0)).await;
    assert_eq!(accounts, BTreeSet::from([1]));
    assert_eq!(changes.next().await.accounts, BTreeSet::from([1]));
    assert!(failures().await.is_empty());
    let batch = fixture.begin(0).await;
    assert_eq!(batch.messages, [(1, 11)]);
    fixture
        .write(move |tx| operations::complete(tx, &batch))
        .await;
    fixture.is_clean().await;
    let again = fixture.write(move |tx| operations::retry(tx, id, 0)).await;
    assert!(again.is_empty());
}

/// If a later change of the same message is waiting, a failure does not undo that one.
#[tokio::test]
async fn failures_do_not_undo_later_changes() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(true))).await;
    fixture.set(&[1], Flag::Seen, false).await;
    let first = fixture.begin(0).await;
    fixture.set(&[1], Flag::Seen, true).await;
    fixture
        .write(move |tx| operations::fail(tx, &first, "server_error"))
        .await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(true));
    assert!(fixture.is_idle().await, "the server has it already");
    assert_eq!(fixture.shown(INBOX).await[&1], seen(true));
}

#[tokio::test]
async fn copies_are_changed_in_every_folder() {
    let fixture = fixture().await;
    for (folder, uid) in [(INBOX, 11), (WORK, 21)] {
        fixture.save(folder, message(1, uid, seen(false))).await;
        let gmail = NewMessage {
            gm_msgid: Some(7),
            ..message(2, uid + 1, seen(false))
        };
        fixture.save(folder, gmail).await;
    }
    fixture.set(&[1, 2], Flag::Seen, true).await;
    let mut sent = Vec::new();
    while !fixture.is_idle().await {
        let batch = fixture.begin(0).await;
        sent.extend(batch.messages.iter().map(|(id, _)| *id));
        fixture
            .write(move |tx| operations::complete(tx, &batch))
            .await;
    }
    sent.sort_unstable();
    assert_eq!(sent, [1, 1, 2], "Gmail needs it only once");
    for folder in [INBOX, WORK] {
        assert!(fixture.shown(folder).await.values().all(|flags| flags.seen));
    }
    fixture.is_clean().await;
}

/// The server gave the folder new UIDs before the change was sent.
#[tokio::test]
async fn changes_survive_a_folder_that_is_reset() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    fixture.save(INBOX, message(2, 12, seen(false))).await;
    fixture.set(&[1, 2], Flag::Seen, true).await;
    fixture
        .write(|tx| {
            folders::open(tx, INBOX, 2)?;
            Ok(())
        })
        .await;
    assert!(fixture.is_idle().await);
    let is_waiting = |tx: &Transaction<'_>| operations::is_waiting(tx, 1);
    assert!(fixture.store.read(is_waiting).await.unwrap());

    fixture.save(INBOX, message(1, 51, seen(false))).await;
    assert_eq!(fixture.shown(INBOX).await[&1], seen(true));
    assert_eq!(fixture.begin(0).await.messages, [(1, 51)]);

    // The other one is really gone, and so is what was waiting for it.
    fixture
        .write(|tx| messages::remove_orphans(tx, 1, 10))
        .await;
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM operation_targets")
            .await,
        1
    );
    fixture
        .write(|tx| {
            messages::remove(tx, INBOX, &[51])?;
            messages::remove_orphans(tx, 1, 10)
        })
        .await;
    fixture.is_clean().await;
}

/// The user, another mail program, sync, and a connection that breaks all the time, in random
/// order. In the end, both sides are the same, and what the user did last counts.
#[tokio::test(flavor = "multi_thread")]
async fn both_sides_agree_in_the_end() {
    let mut runs = JoinSet::new();
    for seed in 0..20 {
        runs.spawn(agree_in_the_end(seed));
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

async fn agree_in_the_end(seed: u64) {
    const FOLDERS: [i64; 2] = [INBOX, WORK];
    type Server = BTreeMap<(i64, u32), (i64, Flags)>;

    fn apply(flags: &mut Flags, flag: Flag, value: bool) {
        match flag {
            Flag::Seen => flags.seen = value,
            Flag::Flagged => flags.flagged = value,
        }
    }

    let mut rng = Rng::with_seed(seed);
    let fixture = fixture().await;
    let mut server = Server::new();
    for number in 1..=6 {
        for folder in FOLDERS {
            // Some have a copy in the other folder.
            if folder == INBOX || number % 3 == 0 {
                let uid = u32::try_from(number).unwrap();
                fixture
                    .save(folder, message(uid, uid, Flags::default()))
                    .await;
                server.insert((folder, uid), (number, Flags::default()));
            }
        }
    }
    let mut wanted = BTreeMap::new();
    let mut now = 0;
    for step in 0..150 {
        now += 1000;
        let is_ending = step >= 100;
        match rng.u8(if is_ending { 4..10 } else { 0..10 }) {
            0..=2 => {
                let flag = rng.choice([Flag::Seen, Flag::Flagged]).unwrap();
                let ids = rng.choose_multiple(1..=4_i64, 2);
                let value = rng.bool();
                fixture.set(&ids, flag, value).await;
                for id in ids {
                    wanted.insert((id, flag.as_str()), (flag, value));
                }
            }
            3 => {
                // Another program changes messages that the user leaves alone. If both changed the
                // same one, the result would depend on who was first.
                let others = server.values_mut().filter(|(id, _)| *id > 4);
                let (_, flags) = rng.choice(others.collect::<Vec<_>>()).unwrap();
                flags.flagged = rng.bool();
            }
            4..=5 => {
                let state = server.clone();
                fixture
                    .write(move |tx| {
                        for ((folder, uid), (_, flags)) in state {
                            messages::set_flags(tx, folder, uid, flags)?;
                        }
                        Ok(())
                    })
                    .await;
            }
            _ => {
                let next = fixture
                    .write(move |tx| operations::next(tx, 1, now, MAX_PAUSE))
                    .await;
                let Next::Now {
                    operation_id,
                    folder,
                    ..
                } = next
                else {
                    continue;
                };
                let limit = rng.usize(1..4);
                let batch = fixture
                    .write(move |tx| {
                        operations::begin(tx, operation_id, folder.id, limit, now + 10)
                    })
                    .await
                    .unwrap();
                let (flag, value) = change(&batch);
                let fate = if is_ending { 0 } else { rng.u8(0..4) };
                if fate != 1 {
                    for (_, uid) in &batch.messages {
                        let (_, flags) = server.get_mut(&(folder.id, *uid)).unwrap();
                        apply(flags, flag, value);
                    }
                }
                // The user goes on before the answer arrives.
                if fate == 3 {
                    let (id, _) = batch.messages[0];
                    fixture.set(&[id], flag, !value).await;
                    wanted.insert((id, flag.as_str()), (flag, !value));
                }
                if fate == 0 || fate == 3 {
                    fixture
                        .write(move |tx| operations::complete(tx, &batch))
                        .await;
                }
            }
        }
        // The user always sees what they did.
        for folder in FOLDERS {
            for (id, shown) in fixture.shown(folder).await {
                for flag in ["seen", "flagged"] {
                    if let Some((flag, value)) = wanted.get(&(id, flag)) {
                        let mut expected = shown;
                        apply(&mut expected, *flag, *value);
                        assert_eq!(shown, expected, "seed {seed}, step {step}, message {id}");
                    }
                }
            }
        }
    }
    assert!(fixture.is_idle().await, "seed {seed}");
    fixture.is_clean().await;
    let mut shown = Server::new();
    for folder in FOLDERS {
        for (id, flags) in fixture.shown(folder).await {
            shown.insert((folder, u32::try_from(id).unwrap()), (id, flags));
        }
    }
    // The last changes of the other program may not have been seen yet.
    for state in [&mut shown, &mut server] {
        state.retain(|_, (id, _)| *id <= 4);
    }
    assert_eq!(shown, server, "seed {seed}");
}

const ALL: &[i64] = &[INBOX, WORK, OTHER_ACCOUNT];

impl Fixture {
    async fn unread(&self, folders: &'static [i64]) -> read_all::Unread {
        let find = |tx: &Transaction<'_>| read_all::unread(tx, folders, Section::Everything);
        self.store.read(find).await.unwrap()
    }

    async fn plan(&self, messages: Vec<i64>) {
        self.write(move |tx| read_all::plan(tx, &messages)).await;
    }

    async fn step(&self) -> Option<BTreeSet<i64>> {
        self.write(|tx| read_all::step(tx, 0)).await
    }
}

/// Only what was unread when the user was asked, and only where they were asked about it.
#[tokio::test]
async fn everything_in_some_folders_is_read_but_nothing_that_came_later() {
    let fixture = fixture().await;
    let at = |number: u32, uid, is_seen, received_at| NewMessage {
        received_at,
        ..message(number, uid, seen(is_seen))
    };
    fixture.save(INBOX, at(1, 11, false, 100)).await;
    fixture.save(INBOX, at(2, 12, true, 300)).await;
    fixture.save(INBOX, at(3, 13, false, 200)).await;
    // The same conversation in another folder.
    let answer = NewMessage {
        in_reply_to: Some("1@example.com".to_owned()),
        ..at(4, 21, false, 400)
    };
    fixture.save(WORK, answer).await;
    fixture.save(OTHER_ACCOUNT, at(5, 31, false, 150)).await;

    let inboxes = fixture.unread(&[INBOX, OTHER_ACCOUNT]).await;
    assert_eq!((&*inboxes.messages, inboxes.count), (&[3, 5, 1][..], 3));
    fixture.save(INBOX, at(6, 14, false, 500)).await;
    fixture.plan(inboxes.messages).await;
    assert_eq!(fixture.unread(ALL).await.count, 5, "not yet");
    assert_eq!(fixture.step().await, Some(BTreeSet::from([1, 2])));
    assert_eq!(fixture.step().await, None);
    let left = fixture.unread(ALL).await;
    assert_eq!((left.messages, left.count), (vec![6, 4], 2));
    let batch = fixture.begin(0).await;
    assert_eq!(batch.folder_id, INBOX);
    assert_eq!(batch.messages, [(1, 11), (3, 13)]);
}

/// At Gmail, a message is read in all of its labels, because the server keeps that only once.
#[tokio::test]
async fn reading_a_label_changes_the_numbers_of_the_others() {
    let fixture = fixture().await;
    let label = |number: u32, uid| NewMessage {
        gm_msgid: Some(number.into()),
        ..message(number, uid, seen(false))
    };
    // 1 and 2 have both labels, 3 and 4 only one.
    for (folder, number, uid) in [
        (INBOX, 1, 11),
        (INBOX, 2, 12),
        (INBOX, 3, 13),
        (WORK, 1, 21),
        (WORK, 2, 22),
        (WORK, 4, 23),
    ] {
        fixture.save(folder, label(number, uid)).await;
    }
    fixture.plan(fixture.unread(&[WORK]).await.messages).await;
    fixture.step().await;
    assert_eq!(fixture.unread(&[WORK]).await.count, 0);
    assert_eq!(fixture.unread(&[INBOX]).await.messages, [3]);
    let batch = fixture.begin(0).await;
    assert_eq!(batch.messages.len(), 2, "not again in the other label");
    fixture
        .write(move |tx| operations::complete(tx, &batch))
        .await;
    let batch = fixture.begin(0).await;
    assert_eq!((batch.folder_id, &*batch.messages), (WORK, &[(4, 23)][..]));
}

/// Every part is finished or still planned, wherever the process ends.
#[tokio::test]
async fn reading_goes_on_after_the_process_has_ended() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    let messages = u32::try_from(2 * STEP + 10).unwrap();
    let count = async |store: &Store, sql: &'static str| {
        let read = store.read(move |tx| Ok(tx.query_row(sql, [], |row| row.get::<_, u32>(0))?));
        read.await.unwrap()
    };
    const UNREAD: &str = "SELECT count(*) FROM placements WHERE seen = 0";
    const PLANNED: &str = "SELECT count(*) FROM settings";
    let store = Store::open(dir.path(), &secrets).unwrap();
    let fill = store.write(move |tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                 imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, uidvalidity)
             VALUES (1, 1, 'INBOX', 'Inbox', 1);",
        )?;
        for number in 1..=messages {
            messages::save(tx, 1, INBOX, &message(number, number, seen(false)))?;
        }
        let unread = read_all::unread(tx, &[INBOX], Section::Everything)?;
        read_all::plan(tx, &unread.messages)?;
        // A second one is done after the first.
        read_all::plan(tx, &unread.messages[..5])
    });
    fill.await.unwrap();
    assert_eq!(count(&store, PLANNED).await, 4);
    // What fails halfway has done nothing.
    let fail = store.write(|tx| {
        read_all::step(tx, 0)?;
        Err::<(), _>(mail_store::Error::Closed)
    });
    fail.await.unwrap_err();
    assert_eq!(count(&store, UNREAD).await, messages);
    store.write(|tx| read_all::step(tx, 0)).await.unwrap();
    assert_eq!(count(&store, UNREAD).await, messages - STEP as u32);
    // The second plan was about some of these.
    assert_eq!(count(&store, PLANNED).await, 2);
    store.close();

    let store = Store::open(dir.path(), &secrets).unwrap();
    while store
        .write(|tx| read_all::step(tx, 0))
        .await
        .unwrap()
        .is_some()
    {}
    assert_eq!(count(&store, UNREAD).await, 0);
    assert_eq!(count(&store, PLANNED).await, 0);
    let targets = "SELECT count(*) FROM operation_targets";
    assert_eq!(count(&store, targets).await, messages, "each only once");
    store.close();
}

/// The user goes on working while many messages are being marked.
#[tokio::test]
async fn what_the_user_decides_meanwhile_is_not_undone() {
    let fixture = fixture().await;
    for number in 1..=4 {
        fixture
            .save(INBOX, message(number, 10 + number, seen(false)))
            .await;
    }
    fixture.set(&[1], Flag::Seen, true).await;
    fixture.plan(vec![1, 2, 3, 4]).await;
    fixture.set(&[1, 2], Flag::Seen, false).await;
    // Another flag has nothing to do with it.
    fixture.set(&[3], Flag::Flagged, true).await;
    while fixture.step().await.is_some() {}
    assert_eq!(fixture.unread(&[INBOX]).await.messages, [2, 1]);

    // Nothing is left to do if all of them are.
    fixture.plan(vec![1, 2]).await;
    fixture.set(&[1, 2], Flag::Seen, true).await;
    assert_eq!(fixture.step().await, None);
}

/// It has no UID until the server has moved it.
#[tokio::test]
async fn messages_on_their_way_are_read_as_well() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, 11, seen(false))).await;
    let go = |tx: &Transaction<'_>| moves::move_to(tx, &[1], &[INBOX], WORK, 0);
    fixture.write(go).await;
    let unread = fixture.unread(&[WORK]).await;
    assert_eq!((&*unread.messages, unread.count), (&[1][..], 1));
    fixture.plan(unread.messages).await;
    fixture.step().await;
    assert_eq!(fixture.unread(ALL).await.count, 0);
    let batch = fixture.begin(0).await;
    assert!(matches!(batch.change, Change::Move { .. }), "{batch:?}");
    fixture
        .write(move |tx| moves::complete(tx, &batch, &[(11, 51)]))
        .await;
    let batch = fixture.begin(0).await;
    assert_eq!((batch.folder_id, &*batch.messages), (WORK, &[(1, 51)][..]));
}
