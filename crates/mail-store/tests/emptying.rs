//! Emptying the trash and the junk folder. What is deleted cannot be brought back, so most of this is
//! about what must not be deleted.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction,
    emptying::{self, Contents, Refusal},
    folders,
    messages::{self, NewMessage},
    moves::{self, Origin},
    operations::{self, Batch, Change, Flag, Next},
};
use tempfile::TempDir;
use tokio::task::JoinSet;

const INBOX: i64 = 1;
const WORK: i64 = 2;
const TRASH: i64 = 3;
const JUNK: i64 = 4;
const ALL: i64 = 5;
const MAX_PAUSE: i64 = 300;
const PLANNED: &str = "SELECT count(*) FROM settings WHERE key LIKE 'empty.%'";

struct Fixture {
    store: Store,
    secrets: Arc<MemorySecretStore>,
    dir: TempDir,
}

fn message(number: u32, uid: u32, is_gmail: bool) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{number}@example.com")),
        subject: Some(number.to_string()),
        received_at: i64::from(number),
        gm_msgid: is_gmail.then(|| number.into()),
        ..NewMessage::default()
    }
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Store::open(dir.path(), &*secrets).unwrap();
        let fixture = Self {
            store,
            secrets,
            dir,
        };
        fixture
            .write(|tx| {
                Ok(tx.execute_batch(
                    "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                         imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                     VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
                     INSERT INTO folders (id, account_id, remote_name, display_name, role, found_role,
                         uidvalidity, backfill_uid_low, last_reconciled_at)
                     VALUES (1, 1, 'INBOX', 'Inbox', 'inbox', 'inbox', 1, 1, 0),
                            (2, 1, 'Work', 'Work', NULL, NULL, 1, 1, 0),
                            (3, 1, 'Trash', 'Trash', 'trash', 'trash', 1, 1, 0),
                            (4, 1, 'Spam', 'Spam', 'junk', 'junk', 1, 1, 0),
                            (5, 1, 'All', 'All', 'all', 'all', 1, 1, 0);",
                )?)
            })
            .await;
        fixture
    }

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

    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> T {
        self.store.write(work).await.unwrap()
    }

    async fn save(&self, folder: i64, message: NewMessage) {
        self.write(move |tx| messages::save(tx, 1, folder, &message))
            .await;
    }

    async fn ask(&self, folder: i64) -> std::result::Result<Contents, Refusal> {
        self.write(move |tx| emptying::contents(tx, folder)).await
    }

    async fn plan(&self, contents: &Contents) -> bool {
        let contents = contents.clone();
        self.write(move |tx| emptying::plan(tx, &contents)).await
    }

    /// Returns whether there was something left to do.
    async fn step(&self) -> bool {
        self.write(|tx| emptying::step(tx, 0)).await.is_some()
    }

    async fn empty(&self, folder: i64) -> Contents {
        let contents = self.ask(folder).await.unwrap();
        assert!(self.plan(&contents).await);
        while self.step().await {}
        contents
    }

    async fn move_to(&self, message: i64, from: i64, to: i64) -> Vec<Origin> {
        let work = move |tx: &Transaction<'_>| moves::move_to(tx, &[message], &[from], to, 0);
        self.write(work).await.origins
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
            operations::begin(tx, operation_id, folder.id, 2, 0)
        })
        .await
    }

    async fn complete(&self, batch: Batch, new_uids: &[(u32, u32)]) -> Vec<i64> {
        let new_uids = new_uids.to_vec();
        let folders = self.write(move |tx| moves::complete(tx, &batch, &new_uids));
        folders.await.into_iter().map(|folder| folder.id).collect()
    }

    /// The messages in a folder, as the user sees it.
    async fn shown(&self, folder: i64) -> Vec<i64> {
        self.write(move |tx| {
            let query =
                "SELECT message_id FROM placements WHERE folder_id = ?1 ORDER BY message_id";
            let mut statement = tx.prepare(query)?;
            let ids = statement.query_map([folder], |row| row.get(0))?;
            Ok(ids.collect::<std::result::Result<_, _>>()?)
        })
        .await
    }

    async fn execute(&self, sql: &'static str) {
        self.write(move |tx| Ok(tx.execute_batch(sql)?)).await;
    }

    async fn count(&self, sql: &'static str) -> u32 {
        self.write(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?))
            .await
    }
}

fn uids(batch: &Batch) -> Vec<u32> {
    batch.messages.iter().map(|(_, uid)| *uid).collect()
}

#[tokio::test]
async fn only_what_was_asked_about_is_deleted() {
    let fixture = Fixture::new().await;
    for number in 1..=5 {
        fixture.save(TRASH, message(number, number, false)).await;
    }
    // The same message is also somewhere else.
    fixture.save(WORK, message(2, 9, false)).await;
    let contents = fixture.ask(TRASH).await.unwrap();
    assert_eq!(contents.placements.len(), 5);
    assert_eq!((contents.kept, contents.has_older), (0, false));
    // Too late for the question.
    fixture.save(TRASH, message(6, 6, false)).await;
    // The user moves one out, and another one out and back.
    fixture.move_to(4, TRASH, INBOX).await;
    assert!(fixture.plan(&contents).await);
    fixture.move_to(5, TRASH, INBOX).await;
    fixture.move_to(5, INBOX, TRASH).await;
    // And another program takes one away.
    fixture.write(|tx| messages::remove(tx, TRASH, &[1])).await;
    while fixture.step().await {}
    assert_eq!(fixture.shown(TRASH).await, [5, 6]);
    assert_eq!(fixture.shown(WORK).await, [2]);
    assert_eq!(fixture.shown(INBOX).await, [4]);
    // What the user has done comes first.
    let first = fixture.next().await.unwrap();
    assert_eq!(
        first.change,
        Change::Move {
            from: TRASH,
            to: INBOX
        }
    );
    fixture.complete(first, &[(4, 40)]).await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(batch.change, Change::Delete { from: TRASH });
    assert_eq!(uids(&batch), [2, 3]);
    fixture.complete(batch, &[]).await;
    assert!(fixture.next().await.is_none());
    assert_eq!(fixture.count(PLANNED).await, 0);
}

#[tokio::test]
async fn only_the_trash_and_junk_can_be_emptied() {
    let fixture = Fixture::new().await;
    for folder in [INBOX, WORK, ALL, 99] {
        assert_eq!(fixture.ask(folder).await, Err(Refusal::NotABin));
    }
    for (folder, number) in [(TRASH, 1), (JUNK, 2)] {
        fixture.save(folder, message(number, 1, false)).await;
    }
    // The folder is used for something else when the user agrees.
    let contents = fixture.ask(JUNK).await.unwrap();
    fixture
        .execute("UPDATE folders SET role = NULL WHERE id = 4")
        .await;
    assert!(!fixture.plan(&contents).await);
    assert!(!fixture.step().await);
    // Or after that, before it is done.
    fixture
        .execute("UPDATE folders SET role = 'junk' WHERE id = 4")
        .await;
    assert!(fixture.plan(&contents).await);
    fixture
        .execute("UPDATE folders SET role = 'trash' WHERE id = 4")
        .await;
    while fixture.step().await {}
    assert_eq!(fixture.shown(JUNK).await, [2]);
    assert_eq!(fixture.count("SELECT count(*) FROM operations").await, 0);
    // A plan that is damaged deletes nothing.
    fixture
        .execute(
            "UPDATE folders SET role = 'junk' WHERE id = 4;
             INSERT INTO settings VALUES ('empty.1', '4 junk 2,x'), ('empty.2', '4 inbox 2'),
                 ('empty.3', '4 junk 2 2'), ('empty.4', '')",
        )
        .await;
    while fixture.step().await {}
    assert_eq!(fixture.shown(JUNK).await, [2]);
    assert_eq!(fixture.count(PLANNED).await, 0);
}

#[tokio::test]
async fn an_incomplete_history_is_reported() {
    let fixture = Fixture::new().await;
    fixture.save(TRASH, message(1, 90, false)).await;
    for low in ["NULL", "80"] {
        let sql = format!("UPDATE folders SET backfill_uid_low = {low} WHERE id = 3");
        fixture.execute(sql.leak()).await;
        assert!(fixture.ask(TRASH).await.unwrap().has_older);
    }
    fixture.empty(TRASH).await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(uids(&batch), [90]);
    fixture.complete(batch, &[]).await;
    // The history goes on, and is not touched.
    fixture.save(TRASH, message(2, 70, false)).await;
    assert_eq!(fixture.shown(TRASH).await, [2]);
    assert!(fixture.next().await.is_none());
}

/// Drafts in the trash that are not finished yet: another program has moved them there.
#[tokio::test]
async fn drafts_in_use_stay() {
    let fixture = Fixture::new().await;
    for number in 1..=4 {
        fixture.save(TRASH, message(number, number, false)).await;
    }
    fixture
        .execute(
            "INSERT INTO drafts (id, account_id, message_id, message_id_header, version,
                 uploaded_version, is_open, created_at, updated_at)
             VALUES (1, 1, 1, 'a', 1, 1, 1, 0, 0), (2, 1, 2, 'b', 2, 1, 0, 0, 0),
                    (3, 1, 3, 'c', 1, 1, 0, 0, 0)",
        )
        .await;
    let contents = fixture.ask(TRASH).await.unwrap();
    assert_eq!((contents.placements.len(), contents.kept), (2, 2));
    assert!(fixture.plan(&contents).await);
    // The user opens the third one before its turn.
    fixture
        .execute("UPDATE drafts SET is_open = 1 WHERE id = 3")
        .await;
    while fixture.step().await {}
    assert_eq!(fixture.shown(TRASH).await, [1, 2, 3]);
    assert_eq!(fixture.count("SELECT count(*) FROM drafts").await, 3);
}

/// At Gmail, only what is in the trash can be deleted.
#[tokio::test]
async fn junk_at_gmail_goes_through_the_trash() {
    let mut fixture = Fixture::new().await;
    fixture.save(TRASH, message(1, 1, true)).await;
    for number in 2..=4 {
        fixture.save(JUNK, message(number, number, true)).await;
    }
    // Somebody has just taken this one out of the junk folder.
    fixture.save(INBOX, message(4, 40, true)).await;
    let contents = fixture.empty(JUNK).await;
    assert_eq!((contents.placements.len(), contents.kept), (2, 1));
    assert_eq!(fixture.shown(JUNK).await, [4]);
    assert_eq!(fixture.shown(TRASH).await, [1]);
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        batch.change,
        Change::Move {
            from: JUNK,
            to: TRASH
        }
    );
    assert_eq!(uids(&batch), [2, 3]);
    // The answer only tells one of the new UIDs, and then the process ends.
    fixture.complete(batch, &[(2, 21)]).await;
    fixture = fixture.restarted().await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        (batch.change, uids(&batch)),
        (Change::Delete { from: TRASH }, vec![21])
    );
    fixture.complete(batch, &[]).await;
    assert!(fixture.next().await.is_none());
    // Sync finds the other one. Until then, nothing of the trash is touched.
    fixture.save(TRASH, message(3, 22, true)).await;
    assert_eq!(fixture.shown(TRASH).await, [1]);
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        (batch.change, uids(&batch)),
        (Change::Delete { from: TRASH }, vec![22])
    );
    fixture.complete(batch, &[]).await;
    assert!(fixture.next().await.is_none());
}

#[tokio::test]
async fn gmail_needs_a_trash() {
    let fixture = Fixture::new().await;
    fixture.save(JUNK, message(1, 1, true)).await;
    let contents = fixture.ask(JUNK).await.unwrap();
    fixture
        .execute("UPDATE folders SET role = NULL WHERE id = 3")
        .await;
    assert_eq!(fixture.ask(JUNK).await, Err(Refusal::NoTrash));
    // It has disappeared since the question.
    assert!(fixture.plan(&contents).await);
    while fixture.step().await {}
    assert_eq!(fixture.shown(JUNK).await, [1]);
    assert_eq!(fixture.count("SELECT count(*) FROM operations").await, 0);
}

/// Deleting it in the inbox would only archive it.
#[tokio::test]
async fn gmail_deletes_a_message_in_the_trash_that_was_not_moved_there_yet() {
    let fixture = Fixture::new().await;
    fixture.save(INBOX, message(1, 7, true)).await;
    fixture.move_to(1, INBOX, TRASH).await;
    let work = |tx: &Transaction<'_>| moves::delete(tx, &[1], &[TRASH], true, 0);
    fixture.write(work).await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        batch.change,
        Change::Move {
            from: INBOX,
            to: TRASH
        }
    );
    fixture.complete(batch, &[(7, 70)]).await;
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        (batch.change, uids(&batch)),
        (Change::Delete { from: TRASH }, vec![70])
    );
}

/// Another program puts a copy into the trash that looks the same, before the move there is sent.
#[tokio::test]
async fn an_equal_message_is_not_taken_for_a_moved_one() {
    let fixture = Fixture::new().await;
    fixture.save(INBOX, message(1, 7, false)).await;
    fixture.move_to(1, INBOX, TRASH).await;
    fixture.empty(TRASH).await;
    fixture.save(TRASH, message(1, 30, false)).await;
    assert_eq!(fixture.shown(TRASH).await, [1]);
    let batch = fixture.next().await.unwrap();
    assert_eq!(
        (batch.change, uids(&batch)),
        (Change::Delete { from: INBOX }, vec![7])
    );
    fixture.complete(batch, &[]).await;
    assert!(fixture.next().await.is_none());

    // The same for a message that only is to be moved.
    fixture.save(INBOX, message(2, 8, false)).await;
    fixture.move_to(2, INBOX, TRASH).await;
    fixture.save(TRASH, message(2, 31, false)).await;
    assert_eq!(fixture.shown(TRASH).await, [1, 2, 2]);
    assert!(!fixture.next().await.unwrap().is_copied);
}

/// Other changes do not have to wait, also not for the pause after an error.
#[tokio::test]
async fn others_come_first() {
    let fixture = Fixture::new().await;
    for number in 1..=4 {
        fixture.save(JUNK, message(number, number, false)).await;
    }
    fixture.save(INBOX, message(9, 9, false)).await;
    fixture.empty(JUNK).await;
    let next = |tx: &Transaction<'_>| operations::next(tx, 1, 0, MAX_PAUSE);
    let Next::Now {
        operation_id,
        can_wait: true,
        ..
    } = fixture.write(next).await
    else {
        panic!("not sent, or urgent");
    };
    let begin = move |tx: &Transaction<'_>| operations::begin(tx, operation_id, JUNK, 2, 100);
    fixture.write(begin).await.unwrap();
    assert!(matches!(fixture.write(next).await, Next::Later(100)));
    let mark = |tx: &Transaction<'_>| operations::set_flag(tx, &[5], Flag::Flagged, true, 0);
    fixture.write(mark).await;
    let Next::Now {
        change: Change::Flag { .. },
        can_wait: false,
        ..
    } = fixture.write(next).await
    else {
        panic!("the change of the user has to wait");
    };
}

/// The seeds of the random runs. More of them take minutes, for example `COLIMAIL_SEEDS=0..500`.
fn seeds() -> Range<u64> {
    let Ok(wanted) = std::env::var("COLIMAIL_SEEDS") else {
        return 0..10;
    };
    let (from, to) = wanted.split_once("..").unwrap();
    from.parse().unwrap()..to.parse().unwrap()
}

/// The user empties folders, moves messages and goes on, while another program moves messages too,
/// folders get new UIDs, the server refuses something, and the connection or the process ends at every
/// step. Nothing is ever deleted that the user has not agreed to, or that somebody has taken out of
/// the folder before its turn. In the end, everything is gone that should be, and both sides are the
/// same.
async fn nothing_else_is_ever_deleted(kind: Kind) {
    let mut runs = JoinSet::new();
    for seed in seeds() {
        runs.spawn(empty_at_any_moment(seed, kind));
    }
    let mut deleted = 0;
    while let Some(result) = runs.join_next().await {
        deleted += result.unwrap();
    }
    assert!(deleted > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_else_is_ever_deleted_with_move() {
    nothing_else_is_ever_deleted(Kind::Moves).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_else_is_ever_deleted_without_move() {
    nothing_else_is_ever_deleted(Kind::Copies).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_else_is_ever_deleted_at_gmail() {
    nothing_else_is_ever_deleted(Kind::Gmail).await;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Moves,
    /// Without MOVE, messages are copied and then deleted.
    Copies,
    Gmail,
}

/// Every copy of a message has an identity here, which no real server would tell. A copy that is
/// moved keeps it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Copy {
    number: u32,
    id: u32,
}

struct Server {
    kind: Kind,
    folders: BTreeMap<i64, BTreeMap<u32, Copy>>,
    next_uid: u32,
    next_id: u32,
    destroyed: Vec<Copy>,
}

const FOLDERS: [i64; 4] = [INBOX, WORK, TRASH, JUNK];

impl Server {
    fn put(&mut self, folder: i64, copy: Copy) -> u32 {
        self.next_uid += 1;
        let folder = self.folders.entry(folder).or_default();
        folder.insert(self.next_uid, copy);
        self.next_uid
    }

    fn create(&mut self, folder: i64, number: u32) -> Copy {
        self.next_id += 1;
        let copy = Copy {
            number,
            id: self.next_id,
        };
        self.put(folder, copy);
        copy
    }

    fn at(&self, folder: i64, uid: u32) -> Option<Copy> {
        self.folders.get(&folder)?.get(&uid).copied()
    }

    fn take(&mut self, folder: i64, uid: u32) -> Option<Copy> {
        self.folders.get_mut(&folder)?.remove(&uid)
    }

    fn all(&self) -> Vec<(i64, u32, Copy)> {
        let folders = self.folders.iter();
        folders
            .flat_map(|(folder, copies)| copies.iter().map(|(uid, copy)| (*folder, *uid, *copy)))
            .collect()
    }

    fn has(&self, folder: i64, number: u32) -> bool {
        let mut all = self.all().into_iter();
        all.any(|(at, _, copy)| at == folder && copy.number == number)
    }

    async fn sync(&self, fixture: &Fixture, folder: i64) {
        let state = self.folders.get(&folder).cloned().unwrap_or_default();
        let is_gmail = self.kind == Kind::Gmail;
        fixture
            .write(move |tx| {
                let known = messages::uids_up_to(tx, folder, u32::MAX, 1000)?;
                for (uid, copy) in state.iter().filter(|(uid, _)| !known.contains(uid)) {
                    messages::save(tx, 1, folder, &message(copy.number, *uid, is_gmail))?;
                }
                let gone = known.into_iter().filter(|uid| !state.contains_key(uid));
                messages::remove(tx, folder, &gone.collect::<Vec<_>>())?;
                moves::tidy(tx, folder)
            })
            .await;
    }
}

/// Which copies the user means by placements.
async fn meant(fixture: &Fixture, server: &Server, contents: &Contents) -> BTreeSet<Copy> {
    let mut copies = BTreeSet::new();
    for &id in &contents.placements {
        // The number, where it is shown, and where the server had it when that was last known.
        let places: (u32, Vec<(i64, i64)>) = fixture
            .write(move |tx| {
                let number = tx.query_row(
                    "SELECT m.subject FROM placements p JOIN messages m ON m.id = p.message_id
                     WHERE p.id = ?1",
                    [id],
                    |row| row.get::<_, String>(0),
                )?;
                let mut statement = tx.prepare(
                    "SELECT folder_id, uid FROM placements WHERE id = ?1
                     UNION ALL SELECT * FROM (SELECT folder_id, ifnull(uid, 0) FROM departures
                         WHERE placement_id = ?1 ORDER BY operation_id DESC)",
                )?;
                let places = statement.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
                let places = places.collect::<std::result::Result<_, _>>()?;
                Ok((number.parse().unwrap(), places))
            })
            .await;
        let (number, places) = places;
        let known = places.iter().find_map(|(folder, uid)| {
            u32::try_from(*uid)
                .ok()
                .and_then(|uid| server.at(*folder, uid))
        });
        let copy = known.or_else(|| {
            // The answer to a move was lost.
            let mut all = server.all().into_iter();
            all.find(|(folder, _, copy)| {
                copy.number == number && places.iter().any(|(at, _)| at == folder)
            })
            .map(|(_, _, copy)| copy)
        });
        copies.extend(copy);
    }
    copies
}

async fn empty_at_any_moment(seed: u64, kind: Kind) -> usize {
    let mut rng = Rng::with_seed(seed);
    let mut fixture = Fixture::new().await;
    let mut server = Server {
        kind,
        folders: BTreeMap::new(),
        next_uid: 0,
        next_id: 0,
        destroyed: Vec::new(),
    };
    let mut validity: BTreeMap<i64, u32> = FOLDERS.map(|folder| (folder, 1)).into();
    let mut last_number = 0;
    for folder in [INBOX, WORK, TRASH, TRASH, JUNK, JUNK] {
        last_number += 1;
        server.create(folder, last_number);
    }
    if kind != Kind::Gmail {
        // Copies of what is in the trash and in the junk folder.
        for number in [3, 5] {
            server.create(WORK, number);
        }
    }
    for folder in FOLDERS {
        server.sync(&fixture, folder).await;
    }
    // What the user has agreed to, and which of it was taken out before it was deleted.
    let mut agreed: BTreeSet<Copy> = BTreeSet::new();
    let mut rescued: BTreeSet<Copy> = BTreeSet::new();
    // Of these, it depends on the moment whether they are deleted.
    let mut open: BTreeSet<Copy> = BTreeSet::new();
    let mut created = server.all().len();

    for step in 0..260 {
        let is_ending = step >= 200;
        let context = format!("seed {seed}, step {step}, {kind:?}");
        match rng.u8(if is_ending { 14..30 } else { 0..30 }) {
            0..=2 => {
                let folder = rng.choice([TRASH, JUNK]).unwrap();
                let contents = fixture.ask(folder).await.unwrap();
                let copies = meant(&fixture, &server, &contents).await;
                if rng.bool() {
                    // Meanwhile, a message arrives.
                    last_number += 1;
                    created += 1;
                    server.create(folder, last_number);
                    server.sync(&fixture, folder).await;
                }
                assert!(fixture.plan(&contents).await);
                rescued.retain(|copy| !copies.contains(copy));
                open.retain(|copy| !copies.contains(copy));
                agreed.extend(copies);
            }
            3..=5 => {
                // The user moves a message.
                let from = rng.choice(FOLDERS).unwrap();
                let shown = fixture.shown(from).await;
                let Some(&id) = rng.choice(&shown) else {
                    continue;
                };
                let to = rng.choice(FOLDERS).unwrap();
                if from != to {
                    let contents = Contents {
                        folder_id: from,
                        role: folders::FolderRole::Trash,
                        placements: fixture
                            .write(move |tx| {
                                let query = "SELECT id FROM placements
                                    WHERE folder_id = ?1 AND message_id = ?2";
                                let mut statement = tx.prepare(query)?;
                                let ids = statement.query_map([from, id], |row| row.get(0))?;
                                Ok(ids.collect::<std::result::Result<_, _>>()?)
                            })
                            .await,
                        kept: 0,
                        has_older: false,
                    };
                    let copies = meant(&fixture, &server, &contents).await;
                    fixture.move_to(id, from, to).await;
                    rescued.extend(copies);
                }
            }
            6..=8 => {
                // Another program moves a message.
                let all = server.all();
                let Some(&(from, uid, copy)) = rng.choice(&all) else {
                    continue;
                };
                let to = rng.choice([INBOX, WORK, TRASH, JUNK]).unwrap();
                let is_agreed = agreed.contains(&copy);
                // It cannot be told whether somebody means it again who puts it back there.
                if from == to || server.has(to, copy.number) || (is_agreed && to >= TRASH) {
                    continue;
                }
                // After a lost answer, one that looks the same cannot be told from the moved one.
                let looks_moved = move |tx: &Transaction<'_>| {
                    let query = "SELECT 1 FROM placements p JOIN messages m ON m.id = p.message_id
                        JOIN departures d ON d.placement_id = p.id
                        JOIN operations o ON o.id = d.operation_id
                        WHERE m.subject = ?1 AND o.state = 'started'";
                    Ok(tx.prepare(query)?.exists([copy.number.to_string()])?)
                };
                if fixture.write(looks_moved).await {
                    continue;
                }
                server.take(from, uid);
                server.put(to, copy);
                rescued.insert(copy);
            }
            9 => {
                let folder = rng.choice([TRASH, JUNK, INBOX]).unwrap();
                last_number += 1;
                created += 1;
                server.create(folder, last_number);
            }
            10 => {
                let folder = rng.choice(FOLDERS).unwrap();
                let new = validity[&folder] + 1;
                validity.insert(folder, new);
                let copies = server.folders.remove(&folder).unwrap_or_default();
                for copy in copies.into_values() {
                    server.put(folder, copy);
                }
                fixture
                    .write(move |tx| {
                        folders::open(tx, folder, new)?;
                        tx.execute("UPDATE folders SET backfill_uid_low = 1", [])?;
                        Ok(())
                    })
                    .await;
                server.sync(&fixture, folder).await;
                open.extend(&agreed);
            }
            11..=13 => fixture = fixture.restarted().await,
            14..=17 => server.sync(&fixture, rng.choice(FOLDERS).unwrap()).await,
            18..=20 => {
                fixture.step().await;
            }
            _ => {
                let next = |tx: &Transaction<'_>| operations::next(tx, 1, 0, MAX_PAUSE);
                if let Next::Now {
                    change: Change::Move { to, .. },
                    attempts: 1..,
                    ..
                } = fixture.write(next).await
                    && kind == Kind::Copies
                {
                    server.sync(&fixture, to).await;
                }
                let Some(batch) = fixture.next().await else {
                    continue;
                };
                let cut = if is_ending { 9 } else { rng.u8(0..9) };
                if cut == 0 {
                    continue;
                }
                if cut == 1 && !batch.is_copied {
                    fixture
                        .write(move |tx| operations::fail(tx, &batch, "server_error"))
                        .await;
                    for folder in FOLDERS {
                        server.sync(&fixture, folder).await;
                    }
                    open.extend(&agreed);
                    continue;
                }
                let mut known = Vec::new();
                match batch.change {
                    Change::Delete { from } => {
                        for uid in uids(&batch) {
                            let Some(copy) = server.take(from, uid) else {
                                continue;
                            };
                            assert!(agreed.contains(&copy), "{copy:?} was not meant, {context}");
                            assert!(
                                !rescued.contains(&copy),
                                "{copy:?} was taken out, {context}"
                            );
                            assert!(
                                kind != Kind::Gmail || from == TRASH,
                                "only a label was removed, {context}"
                            );
                            server.destroyed.push(copy);
                        }
                    }
                    Change::Move { from, to } => {
                        for uid in uids(&batch) {
                            // Between the two halves, there are two of the same copy.
                            if !batch.is_copied
                                && let Some(copy) = server.at(from, uid)
                            {
                                known.push((uid, server.put(to, copy)));
                            }
                        }
                        if kind == Kind::Copies && !batch.is_copied {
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
                        for uid in uids(&batch) {
                            server.take(from, uid);
                        }
                    }
                    _ => unreachable!(),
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
    }

    // Everything that is left to do, without problems.
    while fixture.step().await {}
    for _ in 0..4 {
        for folder in FOLDERS {
            server.sync(&fixture, folder).await;
        }
        while let Some(batch) = fixture.next().await {
            let mut known = Vec::new();
            for uid in uids(&batch) {
                let Some(copy) = server.take(batch.folder_id, uid) else {
                    continue;
                };
                match batch.change {
                    Change::Delete { .. } => {
                        assert!(
                            agreed.contains(&copy),
                            "{copy:?} was not meant, seed {seed}"
                        );
                        assert!(
                            !rescued.contains(&copy),
                            "{copy:?} was taken out, seed {seed}"
                        );
                        server.destroyed.push(copy);
                    }
                    Change::Move { to, .. } if !batch.is_copied => {
                        known.push((uid, server.put(to, copy)));
                    }
                    _ => {}
                }
            }
            fixture.complete(batch, &known).await;
        }
    }
    let left: BTreeSet<Copy> = server.all().iter().map(|(_, _, copy)| *copy).collect();
    let destroyed: BTreeSet<Copy> = server.destroyed.iter().copied().collect();
    assert!(left.is_disjoint(&destroyed), "seed {seed}");
    assert_eq!(left.len() + destroyed.len(), created, "lost, seed {seed}");
    for copy in &agreed {
        if !rescued.contains(copy) && !open.contains(copy) {
            assert!(
                destroyed.contains(copy),
                "{copy:?} is still there, seed {seed}"
            );
        }
    }
    for folder in FOLDERS {
        let numbers = server.folders.get(&folder).cloned().unwrap_or_default();
        let shown = fixture.shown(folder).await.len();
        assert_eq!(shown, numbers.len(), "folder {folder}, seed {seed}");
    }
    let waiting = "SELECT (SELECT count(*) FROM operations WHERE state <> 'failed')
        + (SELECT count(*) FROM departures) + (SELECT count(*) FROM placements WHERE uid < 0)";
    assert_eq!(fixture.count(waiting).await, 0, "seed {seed}");
    destroyed.len()
}
