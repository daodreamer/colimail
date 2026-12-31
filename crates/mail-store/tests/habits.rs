//! Whose messages the user deletes without looking at them, in what they do for days and months.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction, accounts, emptying, folders,
    habits::{self, Showing},
    messages::{self, Batch, Flags, NewMessage},
    moves::{self, Origin, Outcome},
    operations::{self, Flag},
    rusqlite,
    sorting::{self, Kind, Reason},
};
use tempfile::TempDir;

const DAY: i64 = 24 * 3600;
const INBOX: i64 = 1;
const WORK: i64 = 2;
const TRASH: i64 = 3;
const JUNK: i64 = 4;
const SENT: i64 = 5;
const LABEL_INBOX: i64 = 11;
const LABEL: i64 = 12;
const LABEL_TRASH: i64 = 13;
const LABEL_ALL: i64 = 14;
const NEWS: &str = "news@paper.example";

struct Fixture {
    store: Store,
    secrets: MemorySecretStore,
    dir: TempDir,
    uid: AtomicU32,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    let store = Store::open(dir.path(), &secrets).unwrap();
    let setup = store.write(|tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                 imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'me@own.example', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls',
                     'active', 0),
                    (2, 'me@gmail.example', 'gmail', 'oauth', 'h', 993, 'tls', 'h', 465, 'tls',
                     'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, delimiter, role,
                 found_role, uidvalidity, backfill_uid_low, last_reconciled_at)
             VALUES (1, 1, 'INBOX', 'Inbox', '/', 'inbox', 'inbox', 1, 1, 0),
                    (2, 1, 'Work', 'Work', '/', NULL, NULL, 1, 1, 0),
                    (3, 1, 'Trash', 'Trash', '/', 'trash', 'trash', 1, 1, 0),
                    (4, 1, 'Junk', 'Junk', '/', 'junk', 'junk', 1, 1, 0),
                    (5, 1, 'Sent', 'Sent', '/', 'sent', 'sent', 1, 1, 0),
                    (6, 1, 'Archive', 'Archive', '/', 'archive', 'archive', 1, 1, 0),
                    (11, 2, 'INBOX', 'Inbox', '/', 'inbox', 'inbox', 1, 1, 0),
                    (12, 2, 'Label', 'Label', '/', NULL, NULL, 1, 1, 0),
                    (13, 2, 'Trash', 'Trash', '/', 'trash', 'trash', 1, 1, 0),
                    (14, 2, 'All', 'All', '/', 'all', 'all', 1, 1, 0);",
        )?;
        Ok(())
    });
    setup.await.unwrap();
    Fixture {
        store,
        secrets,
        dir,
        uid: AtomicU32::new(0),
    }
}

/// What else a new message is.
#[derive(Clone, Copy)]
struct New {
    folder: i64,
    sender: &'static str,
    kind: Option<Kind>,
    is_bulk: bool,
    seen: bool,
    answers: Option<u32>,
}

const NEW: New = New {
    folder: INBOX,
    sender: NEWS,
    kind: Some(Kind::Offer),
    is_bulk: true,
    seen: false,
    answers: None,
};

fn account_of(folder: i64) -> i64 {
    if folder < LABEL_INBOX { 1 } else { 2 }
}

fn message(uid: u32, new: New) -> NewMessage {
    NewMessage {
        uid,
        gm_msgid: (account_of(new.folder) == 2).then_some(uid.into()),
        message_id_header: Some(format!("{uid}@mail.example")),
        in_reply_to: new.answers.map(|to| format!("{to}@mail.example")),
        from_json: Some(format!(r#"[{{"name":null,"email":"{}"}}]"#, new.sender)),
        received_at: uid.into(),
        size: uid,
        is_bulk: Some(new.is_bulk),
        flags: Flags {
            seen: new.seen,
            ..Flags::default()
        },
        ..NewMessage::default()
    }
}

fn answer(tx: &Transaction<'_>, sql: &str) -> i64 {
    tx.query_row(sql, [], |row| row.get(0)).unwrap()
}

impl Fixture {
    /// Does this on a day, and then what the program does in the background.
    async fn on<T: Send + 'static>(
        &self,
        day: i64,
        work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> T {
        let work = move |tx: &Transaction<'_>| {
            let result = work(tx)?;
            habits::settle(tx, day * DAY)?;
            Ok(result)
        };
        let result = self.store.write(work).await.unwrap();
        self.learn().await;
        result
    }

    async fn learn(&self) {
        while self.store.write(sorting::step).await.unwrap() {}
    }

    fn uid(&self) -> u32 {
        self.uid.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Returns the ID of the message and its UID.
    async fn add(&self, day: i64, new: New) -> (i64, u32) {
        let uid = self.uid();
        let id = self.on(day, move |tx| {
            messages::save(tx, account_of(new.folder), new.folder, &message(uid, new))?;
            let id = answer(tx, "SELECT max(id) FROM messages");
            if let Some(kind) = new.kind {
                sorting::set_kind(tx, id, kind, 1)?;
            }
            Ok(id)
        });
        (id.await, uid)
    }

    async fn delete(&self, day: i64, id: i64, folder: i64) -> Vec<Origin> {
        let delete = move |tx: &Transaction<'_>| moves::delete(tx, &[id], &[folder], false, 0);
        self.on(day, delete).await.origins
    }

    /// Deletes something new unread on each of these days.
    async fn ignore(&self, days: std::ops::Range<i64>, sender: &'static str) {
        for day in days {
            let (id, _) = self.add(day, New { sender, ..NEW }).await;
            self.delete(day, id, INBOX).await;
        }
    }

    async fn show(&self, day: i64, id: i64, showing: Showing) {
        self.on(day, move |tx| {
            if showing.was_unread && showing.milliseconds >= 1000 {
                operations::set_flag(tx, &[id], Flag::Seen, true, 0)?;
            }
            habits::shown(tx, id, showing)
        })
        .await;
    }

    async fn all(&self, sql: &'static str) -> Vec<String> {
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(sql)?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        });
        read.await.unwrap()
    }

    /// What was recorded: `-` for deleted without a look, and `+` for a look.
    async fn recorded(&self) -> String {
        let verdicts = "SELECT iif(is_look, '+', '-') FROM dealings WHERE address IS NOT NULL
            ORDER BY at, message_id";
        self.all(verdicts).await.concat()
    }

    async fn learned(&self) -> Vec<String> {
        self.all("SELECT address FROM learned_senders").await
    }

    /// Also checks that it is where this says.
    async fn reason(&self, id: i64) -> Option<Reason> {
        let read = move |tx: &Transaction<'_>| {
            Ok((sorting::reason(tx, id)?, sorting::is_promotion(tx, id)?))
        };
        let (reason, is_promotion) = self.store.read(read).await.unwrap();
        assert_eq!(reason.is_some(), is_promotion, "message {id}");
        reason
    }

    /// The server has moved a message, as somebody has told it to from another computer. Each sync
    /// of a folder is a transaction.
    async fn sync(&self, day: i64, folder: i64, gone: Option<u32>, came: Option<NewMessage>) {
        self.on(day, move |tx| {
            if let Some(uid) = gone {
                messages::remove(tx, folder, &[uid])?;
            }
            let came: Vec<_> = came.into_iter().collect();
            let account = account_of(folder);
            messages::save_all(tx, account, folder, &came, Batch::Arrived, day * DAY)
        })
        .await;
    }

    async fn end_sync(&self, day: i64) {
        self.on(day, |tx| {
            messages::remove_orphans(tx, 1, 1000)?;
            messages::remove_orphans(tx, 2, 1000)
        })
        .await;
    }
}

const GLANCE: Showing = Showing {
    milliseconds: 1500,
    is_next: true,
    was_unread: true,
};

/// The other messages of a learned sender follow, those that were there and those that come, but
/// nothing that the user may need.
#[tokio::test]
async fn a_learned_sender_goes_to_the_promotions() {
    let fixture = fixture().await;
    let (there, _) = fixture.add(0, NEW).await;
    let mut stay = Vec::new();
    for kind in [
        Kind::Transaction,
        Kind::Doubtful,
        Kind::Discussion,
        // The rules do not know what it is.
        Kind::Other,
    ] {
        let kind = Some(kind);
        stay.push(fixture.add(0, New { kind, ..NEW }).await.0);
    }
    stay.push(fixture.add(0, New { kind: None, ..NEW }).await.0);
    // Written to one person.
    let personal = New {
        is_bulk: false,
        ..NEW
    };
    stay.push(fixture.add(0, personal).await.0);
    // The user has written in this conversation.
    let (asked, uid) = fixture.add(0, NEW).await;
    let own = New {
        folder: SENT,
        sender: "me@own.example",
        answers: Some(uid),
        ..NEW
    };
    fixture.add(0, own).await;
    stay.push(asked);

    fixture.ignore(0..3, NEWS).await;
    assert!(fixture.learned().await.is_empty());
    assert_eq!(fixture.reason(there).await, None);
    fixture.ignore(3..4, "News@Paper.example").await;
    assert_eq!(fixture.learned().await, [NEWS]);
    assert_eq!(fixture.reason(there).await, Some(Reason::Learned));
    let (new, _) = fixture.add(4, NEW).await;
    assert_eq!(fixture.reason(new).await, Some(Reason::Learned));
    let gmail = New {
        folder: LABEL_INBOX,
        ..NEW
    };
    let (elsewhere, _) = fixture.add(4, gmail).await;
    assert_eq!(fixture.reason(elsewhere).await, Some(Reason::Learned));
    for id in stay {
        assert_eq!(fixture.reason(id).await, None, "message {id}");
    }

    // One that is only known to be for many people after its text was read.
    let uid = fixture.uid();
    let save = move |tx: &Transaction<'_>| {
        let new = NewMessage {
            is_bulk: None,
            ..message(uid, NEW)
        };
        messages::save(tx, 1, INBOX, &new)?;
        let id = answer(tx, "SELECT max(id) FROM messages");
        sorting::set_kind(tx, id, Kind::Offer, 1)?;
        Ok(id)
    };
    let id = fixture.on(4, save).await;
    assert_eq!(fixture.reason(id).await, None);
    let set_bulk = move |tx: &Transaction<'_>| sorting::set_bulk(tx, id, true);
    fixture.on(4, set_bulk).await;
    assert_eq!(fixture.reason(id).await, Some(Reason::Learned));

    // Writing to them brings everything back, in the account where that was.
    fixture
        .on(5, |tx| {
            let sent = NewMessage {
                to_json: Some(format!(r#"[{{"name":null,"email":"{NEWS}"}}]"#)),
                ..message(
                    900,
                    New {
                        folder: SENT,
                        sender: "me@own.example",
                        ..NEW
                    },
                )
            };
            messages::save(tx, 1, SENT, &sent)
        })
        .await;
    assert_eq!(fixture.reason(there).await, None);
    assert_eq!(fixture.reason(elsewhere).await, Some(Reason::Learned));
}

#[tokio::test]
async fn only_deleting_from_the_inbox_without_a_look_counts() {
    let fixture = fixture().await;
    let count = async |work: fn(&Transaction<'_>, &[i64]) -> Result<Outcome>, after: &str| {
        let (id, _) = fixture.add(0, NEW).await;
        let origins = fixture.on(0, move |tx| work(tx, &[id])).await.origins;
        assert_eq!(fixture.recorded().await, after);
        let undo = move |tx: &Transaction<'_>| moves::undo(tx, &origins, 0);
        fixture.on(0, undo).await;
        assert_eq!(fixture.recorded().await, "", "after it was undone");
        id
    };
    count(|tx, id| moves::archive(tx, id, &[INBOX], 0), "").await;
    count(|tx, id| moves::junk(tx, id, &[INBOX], true, 0), "").await;
    count(|tx, id| moves::move_to(tx, id, &[INBOX], WORK, 0), "").await;
    count(|tx, id| moves::move_to(tx, id, &[INBOX], TRASH, 0), "-").await;
    let id = count(|tx, id| moves::delete(tx, id, &[INBOX], false, 0), "-").await;

    // From elsewhere, and what the user has rescued from the trash.
    let archive = move |tx: &Transaction<'_>| moves::move_to(tx, &[id], &[INBOX], WORK, 0);
    fixture.on(0, archive).await;
    fixture.delete(0, id, WORK).await;
    assert_eq!(fixture.recorded().await, "");
    let (id, _) = fixture.add(0, NEW).await;
    fixture.delete(0, id, INBOX).await;
    assert_eq!(fixture.recorded().await, "-");
    let rescue = move |tx: &Transaction<'_>| moves::move_to(tx, &[id], &[TRASH], WORK, 0);
    fixture.on(0, rescue).await;
    assert_eq!(fixture.recorded().await, "");
}

#[tokio::test]
async fn undoing_takes_back_what_was_learned() {
    let fixture = fixture().await;
    let (there, _) = fixture.add(0, NEW).await;
    fixture.ignore(0..3, NEWS).await;
    let (id, _) = fixture.add(3, NEW).await;
    let origins = fixture.delete(3, id, INBOX).await;
    assert_eq!(fixture.reason(there).await, Some(Reason::Learned));
    let undo = move |tx: &Transaction<'_>| moves::undo(tx, &origins, 0);
    fixture.on(3, undo).await;
    assert_eq!(fixture.reason(there).await, None);
    assert!(fixture.learned().await.is_empty());
}

/// Colimail opens the next message by itself and soon marks it as read.
#[tokio::test]
async fn a_glance_is_not_a_look() {
    let shown = |milliseconds, is_next, was_unread| Showing {
        milliseconds,
        is_next,
        was_unread,
    };
    for (showings, expected) in [
        (vec![], "-"),
        (vec![shown(1500, true, true)], "-"),
        (vec![shown(4900, true, true)], "-"),
        (vec![shown(5000, true, true)], "+"),
        (vec![shown(1500, false, true)], "-"),
        (vec![shown(2000, false, true)], "+"),
        // It was read before, by whomever.
        (vec![shown(1500, true, false)], "-"),
        (
            vec![shown(1500, true, true), shown(1500, false, false)],
            "-",
        ),
        (
            vec![shown(1500, true, true), shown(9000, false, false)],
            "+",
        ),
    ] {
        let fixture = fixture().await;
        let (id, _) = fixture.add(0, NEW).await;
        for showing in &showings {
            fixture.show(0, id, *showing).await;
        }
        fixture.delete(0, id, INBOX).await;
        assert_eq!(fixture.recorded().await, expected, "{showings:?}");
    }

    let fixture = fixture().await;
    let seen = New { seen: true, ..NEW };
    let (id, _) = fixture.add(0, seen).await;
    fixture.show(0, id, shown(1500, true, false)).await;
    let origins = fixture.delete(0, id, INBOX).await;
    assert_eq!(fixture.recorded().await, "+", "read before");
    // Nobody knows when, so without the deletion it says nothing.
    let undo = move |tx: &Transaction<'_>| moves::undo(tx, &origins, 0);
    fixture.on(0, undo).await;
    assert_eq!(fixture.recorded().await, "");

    // The report can come after the deletion.
    let (id, _) = fixture.add(0, NEW).await;
    let read = move |tx: &Transaction<'_>| operations::set_flag(tx, &[id], Flag::Seen, true, 0);
    fixture.on(0, read).await;
    fixture.delete(0, id, INBOX).await;
    assert_eq!(fixture.recorded().await, "+");
    fixture.on(0, move |tx| habits::shown(tx, id, GLANCE)).await;
    assert_eq!(fixture.recorded().await, "-");
}

#[tokio::test]
async fn what_another_program_does_counts_when_sync_finds_it() {
    let fixture = fixture().await;
    let moved = |uid, folder| NewMessage {
        uid: 1000 + uid,
        ..message(uid, New { folder, ..NEW })
    };
    // In both orders of the folders.
    let (_, uid) = fixture.add(0, NEW).await;
    fixture.sync(0, INBOX, Some(uid), None).await;
    assert_eq!(fixture.recorded().await, "");
    let deleted = moved(uid, TRASH);
    fixture.sync(0, TRASH, None, Some(deleted)).await;
    assert_eq!(fixture.recorded().await, "-");
    let (_, uid) = fixture.add(0, NEW).await;
    let deleted = moved(uid, TRASH);
    fixture.sync(0, TRASH, None, Some(deleted)).await;
    assert_eq!(fixture.recorded().await, "-");
    fixture.sync(0, INBOX, Some(uid), None).await;
    assert_eq!(fixture.recorded().await, "--");
    // For good, which is only certain at the end.
    let (_, uid) = fixture.add(0, NEW).await;
    fixture.sync(0, INBOX, Some(uid), None).await;
    assert_eq!(fixture.recorded().await, "--");
    fixture.end_sync(0).await;
    assert_eq!(fixture.recorded().await, "---");
    // It was never seen here before, and is only known after its text was read.
    let new = New {
        folder: TRASH,
        ..NEW
    };
    let new = message(fixture.uid(), new);
    fixture.sync(0, TRASH, None, Some(new)).await;
    assert_eq!(fixture.recorded().await, "---");
    let sort = |tx: &Transaction<'_>| {
        let id = answer(tx, "SELECT max(id) FROM messages");
        sorting::set_kind(tx, id, Kind::Offer, 1)
    };
    fixture.on(0, sort).await;
    assert_eq!(fixture.recorded().await, "----");

    // Read there first.
    let (_, uid) = fixture.add(0, NEW).await;
    let read = Flags {
        seen: true,
        ..Flags::default()
    };
    let set_flags = move |tx: &Transaction<'_>| messages::set_flags(tx, INBOX, uid, read);
    fixture.on(1, set_flags).await;
    assert_eq!(fixture.recorded().await, "----+");
    let deleted = NewMessage {
        flags: read,
        ..moved(uid, TRASH)
    };
    fixture.sync(1, INBOX, Some(uid), None).await;
    fixture.sync(1, TRASH, None, Some(deleted)).await;
    assert_eq!(fixture.recorded().await, "----+");
}

#[tokio::test]
async fn what_another_program_moves_was_not_deleted() {
    let fixture = fixture().await;
    for folder in [WORK, JUNK] {
        let (_, uid) = fixture.add(0, NEW).await;
        let moved = NewMessage {
            uid: 1000 + uid,
            ..message(uid, New { folder, ..NEW })
        };
        fixture.sync(0, INBOX, Some(uid), None).await;
        fixture.sync(0, folder, None, Some(moved.clone())).await;
        fixture.end_sync(0).await;
        // And later deleted from there.
        fixture.sync(1, folder, Some(moved.uid), None).await;
        fixture.sync(1, TRASH, None, Some(moved)).await;
        fixture.end_sync(1).await;
    }
    // The server says that it was received when it was moved, so it looks like another one.
    let (_, uid) = fixture.add(0, NEW).await;
    let moved = NewMessage {
        received_at: 5000,
        ..message(
            uid,
            New {
                folder: WORK,
                ..NEW
            },
        )
    };
    fixture.sync(0, INBOX, Some(uid), None).await;
    fixture.sync(0, WORK, None, Some(moved)).await;
    fixture.end_sync(0).await;
    assert_eq!(fixture.recorded().await, "");

    // The server has started to count from the beginning.
    let (_, uid) = fixture.add(0, NEW).await;
    let reset = |tx: &Transaction<'_>| folders::open(tx, INBOX, 2).map(|_| ());
    fixture.on(0, reset).await;
    fixture.end_sync(0).await;
    assert_eq!(fixture.recorded().await, "", "{uid} was not found again");
}

/// At Gmail, the same message is in several folders.
#[tokio::test]
async fn labels_count_once() {
    let fixture = fixture().await;
    let add = async |day| {
        let new = New {
            folder: LABEL_INBOX,
            ..NEW
        };
        let (id, uid) = fixture.add(day, new).await;
        for folder in [LABEL, LABEL_ALL] {
            let again = message(uid, new);
            fixture
                .on(day, move |tx| messages::save(tx, 2, folder, &again))
                .await;
        }
        (id, uid, message(uid, new))
    };
    let (id, ..) = add(0).await;
    let origins = fixture.delete(0, id, LABEL_INBOX).await;
    assert_eq!(fixture.recorded().await, "-");
    let undo = move |tx: &Transaction<'_>| moves::undo(tx, &origins, 0);
    fixture.on(0, undo).await;
    assert_eq!(fixture.recorded().await, "");

    // Archived here, and later deleted.
    let archive = move |tx: &Transaction<'_>| moves::archive(tx, &[id], &[LABEL_INBOX], 0);
    fixture.on(0, archive).await;
    fixture.delete(0, id, LABEL).await;
    assert_eq!(fixture.recorded().await, "");

    // Deleted on the phone. One folder after the other is synced.
    let (_, uid, copy) = add(1).await;
    fixture.sync(1, LABEL_INBOX, Some(uid), None).await;
    fixture.sync(1, LABEL, Some(uid), None).await;
    fixture.sync(1, LABEL_TRASH, None, Some(copy)).await;
    assert_eq!(fixture.recorded().await, "", "it is still among all mail");
    fixture.sync(1, LABEL_ALL, Some(uid), None).await;
    assert_eq!(fixture.recorded().await, "-");

    // Archived on the phone, and later deleted.
    let (_, uid, copy) = add(2).await;
    fixture.sync(2, LABEL_INBOX, Some(uid), None).await;
    fixture.sync(2, LABEL, Some(uid), None).await;
    fixture.end_sync(2).await;
    fixture.sync(3, LABEL_ALL, Some(uid), None).await;
    fixture.sync(3, LABEL_TRASH, None, Some(copy)).await;
    fixture.end_sync(3).await;
    assert_eq!(fixture.recorded().await, "-");
}

/// Cleaning up says little about each sender.
#[tokio::test]
async fn many_at_once_are_one_day() {
    let fixture = fixture().await;
    let mut ids = Vec::new();
    for number in 0..20 {
        let folder = if number % 2 == 0 { INBOX } else { LABEL_INBOX };
        ids.push(fixture.add(0, New { folder, ..NEW }).await.0);
    }
    let clean = move |tx: &Transaction<'_>| {
        // In parts, around midnight.
        for (part, ids) in ids.chunks(5).enumerate() {
            moves::delete(tx, ids, &[INBOX, LABEL_INBOX], false, 0)?;
            habits::settle(tx, DAY + 600 * (part as i64 - 2))?;
        }
        Ok(())
    };
    fixture.on(1, clean).await;
    assert_eq!(fixture.recorded().await.len(), 20);
    assert!(fixture.learned().await.is_empty());
    // The same message in both accounts on each of the next days.
    for day in 2..4 {
        assert!(fixture.learned().await.is_empty(), "day {day}");
        fixture.ignore(day..day + 1, NEWS).await;
        let new = New {
            folder: LABEL_INBOX,
            ..NEW
        };
        let (id, _) = fixture.add(day, new).await;
        fixture.delete(day, id, LABEL_INBOX).await;
    }
    assert!(fixture.learned().await.is_empty());
    fixture.ignore(4..5, NEWS).await;
    assert_eq!(fixture.learned().await, [NEWS]);
}

#[tokio::test]
async fn what_was_learned_outlives_the_messages() {
    let fixture = fixture().await;
    fixture.ignore(0..3, NEWS).await;
    let empty = |tx: &Transaction<'_>| {
        let contents = emptying::contents(tx, TRASH)?.unwrap();
        emptying::plan(tx, &contents)?;
        while emptying::step(tx, 0)?.is_some() {}
        // The server has done it.
        tx.execute_batch("DELETE FROM departures; DELETE FROM operations")?;
        messages::remove_orphans(tx, 1, 1000)
    };
    assert_eq!(fixture.on(3, empty).await, 3);
    assert_eq!(fixture.recorded().await, "---");
    // The process ends before anything was made of the fourth.
    let (id, _) = fixture.add(3, NEW).await;
    let delete = move |tx: &Transaction<'_>| {
        moves::delete(tx, &[id], &[INBOX], false, 0)?;
        habits::settle(tx, 3 * DAY)
    };
    fixture.store.write(delete).await.unwrap();
    fixture.store.close();
    let store = Store::open(fixture.dir.path(), &fixture.secrets).unwrap();
    let fixture = Fixture { store, ..fixture };
    assert!(fixture.learned().await.is_empty());
    assert!(fixture.store.read(sorting::is_planned).await.unwrap());
    fixture.learn().await;
    assert_eq!(fixture.learned().await, [NEWS]);
    assert!(!fixture.store.read(sorting::is_planned).await.unwrap());

    // Months later, only what still matters is there.
    let forever = |tx: &Transaction<'_>| {
        for day in 4..200 {
            let mut new = message(2000 + day as u32, NEW);
            new.is_bulk = Some(true);
            messages::save(tx, 1, INBOX, &new)?;
            let id = answer(tx, "SELECT max(id) FROM messages");
            sorting::set_kind(tx, id, Kind::Offer, 1)?;
            moves::delete(tx, &[id], &[INBOX], false, 0)?;
            habits::settle(tx, day * DAY)?;
        }
        tx.execute_batch("DELETE FROM departures; DELETE FROM operations; DELETE FROM placements")?;
        messages::remove_orphans(tx, 1, 1000)
    };
    fixture.on(200, forever).await;
    assert_eq!(fixture.recorded().await.len(), 40);
    assert_eq!(fixture.learned().await, [NEWS]);
    fixture.on(200, |tx| accounts::delete(tx, 1)).await;
    assert_eq!(fixture.recorded().await, "");
    assert!(fixture.learned().await.is_empty());
}

#[tokio::test]
async fn looking_again_brings_a_sender_back() {
    for what in ["look", "star", "answer"] {
        let fixture = fixture().await;
        let (there, _) = fixture.add(0, NEW).await;
        fixture.ignore(0..6, NEWS).await;
        for day in 6..8 {
            assert_eq!(fixture.reason(there).await, Some(Reason::Learned), "{what}");
            let (id, uid) = fixture.add(day, NEW).await;
            let act = move |tx: &Transaction<'_>| match what {
                "look" => {
                    let showing = Showing {
                        milliseconds: 9000,
                        ..GLANCE
                    };
                    habits::shown(tx, id, showing)
                }
                "star" => operations::set_flag(tx, &[id], Flag::Flagged, true, 0).map(|_| ()),
                _ => {
                    let flags = Flags {
                        answered: true,
                        ..Flags::default()
                    };
                    messages::set_flags(tx, INBOX, uid, flags)
                }
            };
            fixture.on(day, act).await;
        }
        assert_eq!(fixture.reason(there).await, None, "{what}");
        // It takes much longer now.
        fixture.ignore(8..22, NEWS).await;
        assert_eq!(fixture.reason(there).await, None, "{what}");
        fixture.ignore(22..23, NEWS).await;
        assert_eq!(fixture.reason(there).await, Some(Reason::Learned), "{what}");
    }
}

#[tokio::test]
async fn what_the_user_says_counts_for_ever() {
    let fixture = fixture().await;
    fixture.ignore(0..4, NEWS).await;
    let (id, _) = fixture.add(4, NEW).await;
    assert_eq!(fixture.reason(id).await, Some(Reason::Learned));
    let correct = |is_promotion| {
        fixture.on(4, move |tx| {
            let subject = sorting::of_messages(tx, &[id], is_promotion)?;
            sorting::correct(tx, &subject.messages, &subject.senders, is_promotion)
        })
    };
    let correction = correct(false).await;
    assert!(fixture.learned().await.is_empty());
    fixture.ignore(5..60, NEWS).await;
    let (other, _) = fixture.add(60, NEW).await;
    assert_eq!(fixture.reason(other).await, None);
    let undo = move |tx: &Transaction<'_>| sorting::take_back(tx, &correction);
    fixture.on(60, undo).await;
    assert_eq!(fixture.reason(other).await, Some(Reason::Learned));
    correct(true).await;
    assert_eq!(fixture.reason(other).await, Some(Reason::Sender));
}

#[tokio::test]
async fn the_trash_is_looked_at_once() {
    let fixture = fixture().await;
    let received = |day: i64, new: New| {
        let uid = fixture.uid();
        fixture.on(0, move |tx| {
            let new = NewMessage {
                received_at: day * DAY,
                ..message(uid, new)
            };
            messages::save_all(tx, 1, INBOX, &[], Batch::First, 0)?;
            Ok(new)
        })
    };
    let add = async |day, new: New| {
        let message = received(day, new).await;
        fixture
            .on(0, move |tx| {
                messages::save_all(tx, 1, new.folder, &[message], Batch::First, 0)?;
                let id = answer(tx, "SELECT max(id) FROM messages");
                sorting::set_kind(tx, id, new.kind.unwrap(), 1)?;
                Ok(id)
            })
            .await
    };
    let (shop, paper, bank) = ("a@shop.example", "b@paper.example", "c@bank.example");
    for day in 0..8 {
        let deleted = New {
            folder: TRASH,
            ..NEW
        };
        for sender in [NEWS, shop, paper] {
            add(day, New { sender, ..deleted }).await;
        }
        let kind = Some(Kind::Doubtful);
        add(
            day,
            New {
                sender: bank,
                kind,
                ..deleted
            },
        )
        .await;
    }
    // The user has kept something else of this one.
    let read = New { seen: true, ..NEW };
    add(
        8,
        New {
            sender: shop,
            ..read
        },
    )
    .await;
    // It may only have been shown for a moment.
    let read = New {
        folder: TRASH,
        ..read
    };
    add(
        8,
        New {
            sender: paper,
            ..read
        },
    )
    .await;
    let there = add(9, NEW).await;
    assert!(fixture.learned().await.is_empty());

    let begin = |tx: &Transaction<'_>| {
        let accounts = habits::to_begin(tx)?;
        for id in &accounts {
            habits::begin(tx, *id)?;
        }
        Ok(accounts)
    };
    assert_eq!(fixture.on(100, begin).await, [1, 2]);
    assert_eq!(fixture.learned().await, [paper, NEWS]);
    assert_eq!(fixture.reason(there).await, Some(Reason::Learned));
    assert!(fixture.on(100, begin).await.is_empty());
}

/// How somebody uses their mail.
struct Person {
    name: &'static str,
    /// How many times a week something comes from the sender.
    weekly: u32,
    /// After how many days they clean up.
    every: i64,
    /// Of a hundred messages, how many they open and read.
    reads: u32,
    /// They go from one message to the next, and see each for this many milliseconds.
    glances: Option<u32>,
    new: New,
    /// Whether the program knows that the sender is not wanted, after half a year.
    is_learned: bool,
}

/// What half a year of different people teaches. `--nocapture` prints it.
#[tokio::test(flavor = "multi_thread")]
async fn half_a_year_of_different_people() {
    const DAYS: i64 = 182;
    let person = |name, weekly, every, reads, glances, is_learned| Person {
        name,
        weekly,
        every,
        reads,
        glances,
        new: NEW,
        is_learned,
    };
    let people = [
        person("reads everything", 5, 1, 100, None, false),
        person("reads every other one", 5, 1, 50, None, false),
        person("reads one in five, deletes the rest", 7, 1, 20, None, false),
        person("deletes by the subject, never opens", 5, 1, 0, None, true),
        person("the same, once a week", 5, 7, 0, None, true),
        person("the same, one letter a week", 1, 1, 0, None, true),
        person(
            "cleans up weekly and reads one in seven",
            7,
            7,
            15,
            None,
            false,
        ),
        person(
            "deletes one after the other, 1.5 s each",
            5,
            1,
            0,
            Some(1500),
            true,
        ),
        person("the same, 6 s each", 5, 1, 0, Some(6000), false),
        Person {
            new: New {
                is_bulk: false,
                ..NEW
            },
            ..person(
                "alarms of a program, only the subject",
                7,
                1,
                0,
                None,
                false,
            )
        },
        person("alarms to many, looks for 6 s", 7, 1, 0, Some(6000), false),
        person("alarms to many, only the subject", 7, 1, 0, None, true),
        Person {
            new: New {
                is_bulk: false,
                ..NEW
            },
            ..person(
                "weekly report of a colleague, only the subject",
                1,
                1,
                0,
                None,
                false,
            )
        },
        Person {
            new: New {
                kind: Some(Kind::Doubtful),
                ..NEW
            },
            ..person("notices of a bank, never looks", 3, 1, 0, None, false)
        },
        Person {
            new: New {
                kind: Some(Kind::Transaction),
                ..NEW
            },
            ..person("bills, never looks", 3, 1, 0, None, false)
        },
    ];
    let people = Arc::new(people);
    let mut tasks = tokio::task::JoinSet::new();
    for number in 0..people.len() {
        // In several versions, because chance decides what comes when.
        for seed in 0..RUNS {
            let people = Arc::clone(&people);
            tasks.spawn(async move { (number, half_a_year(&people[number], seed, DAYS).await) });
        }
    }
    let mut runs: BTreeMap<usize, Vec<Vec<i64>>> = BTreeMap::new();
    while let Some(result) = tasks.join_next().await {
        let (number, days) = result.unwrap();
        runs.entry(number).or_default().push(days);
    }
    let results = runs.into_iter().map(|(number, runs)| {
        let mut first: Vec<_> = runs
            .iter()
            .filter_map(|days| days.first().copied())
            .collect();
        first.sort_unstable();
        let share =
            100 * runs.iter().map(Vec::len).sum::<usize>() / (RUNS as usize * DAYS as usize);
        (&people[number], share, first)
    });
    let results: Vec<_> = results.collect();
    for (person, share, first) in &results {
        println!(
            "{}: learned in {} of {RUNS}, first on day {:?}, {share}% of the time",
            person.name,
            first.len(),
            first.get(first.len() / 2),
        );
    }
    for (person, share, first) in &results {
        if person.is_learned {
            assert_eq!(first.len() as u64, RUNS, "{}", person.name);
            assert!(*share > 70, "{}: {share}", person.name);
        } else {
            assert!(*share < 25, "{}: {share}", person.name);
        }
    }
}

const RUNS: u64 = 2;

/// Returns the days on which the sender was learned.
async fn half_a_year(person: &Person, seed: u64, days: i64) -> Vec<i64> {
    let fixture = fixture().await;
    let (weekly, every, reads) = (person.weekly, person.every, person.reads);
    let (glances, new) = (person.glances, person.new);
    let work = move |tx: &Transaction<'_>| {
        let mut rng = Rng::with_seed(seed);
        let mut learned = Vec::new();
        let mut waiting = Vec::new();
        for day in 0..days {
            // Not always at the same time.
            let now = day * DAY + 19 * 3600 + rng.i64(0..3 * 3600);
            if rng.u32(..7) < weekly {
                let uid = day as u32 + 1;
                messages::save(tx, 1, INBOX, &message(uid, new))?;
                let id = answer(tx, "SELECT max(id) FROM messages");
                sorting::set_kind(tx, id, new.kind.unwrap(), 1)?;
                waiting.push(id);
            }
            if day % every == every - 1 {
                // The server has done everything before that.
                tx.execute_batch("DELETE FROM departures; DELETE FROM operations")?;
                for id in waiting.drain(..) {
                    let is_read = rng.u32(..100) < reads;
                    let milliseconds = if is_read { Some(20_000) } else { glances };
                    if let Some(milliseconds) = milliseconds {
                        operations::set_flag(tx, &[id], Flag::Seen, true, now)?;
                        let showing = Showing {
                            milliseconds,
                            is_next: !is_read,
                            was_unread: true,
                        };
                        habits::shown(tx, id, showing)?;
                    }
                    moves::delete(tx, &[id], &[INBOX], false, now)?;
                }
            }
            habits::settle(tx, now)?;
            while sorting::step(tx)? {}
            if answer(tx, "SELECT count(*) FROM learned_senders") > 0 {
                learned.push(day);
            }
        }
        Ok(learned)
    };
    fixture.store.write(work).await.unwrap()
}
