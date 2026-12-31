//! Sorts messages into conversations, and checks that lists of them follow every change.

use std::collections::{BTreeMap, BTreeSet};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction,
    bodies::{self, Headers, NewBody},
    folders,
    messages::{self, Listed, NewMessage, Rows},
    operations::{self, Flag},
    sorting::Section,
    threads,
};
use tempfile::TempDir;

const INBOX: i64 = 1;
const SENT: i64 = 2;
const TRASH: i64 = 3;
const OTHER_ACCOUNT: i64 = 4;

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
                 INSERT INTO folders (id, account_id, remote_name, display_name, role)
                 VALUES (1, 1, 'INBOX', 'Inbox', 'inbox'), (2, 1, 'Sent', 'Sent', 'sent'),
                        (3, 1, 'Trash', 'Trash', 'trash'), (4, 2, 'INBOX', 'Inbox', 'inbox');",
            )?;
            Ok(())
        })
        .await;
    fixture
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

    async fn conversations(&self, folder: i64) -> Vec<Listed> {
        let read = self.store.read(move |tx| {
            let rows = messages::list(
                tx,
                &[folder],
                Section::Everything,
                Rows::Conversations,
                0,
                1000,
            )?;
            assert_eq!(
                messages::count(tx, folder, Section::Everything, Rows::Conversations)? as usize,
                rows.len()
            );
            let ids = messages::ids(
                tx,
                &[folder],
                Section::Everything,
                Rows::Conversations,
                0,
                1000,
            )?;
            assert_eq!(
                ids,
                rows.iter().map(|row| row.thread_id).collect::<Vec<_>>()
            );
            Ok(rows)
        });
        read.await.unwrap()
    }

    /// The subjects and sizes of the conversations in a folder.
    async fn listed(&self, folder: i64) -> Vec<(String, u32)> {
        let rows = self.conversations(folder).await.into_iter();
        rows.map(|row| (row.subject.unwrap(), row.thread_size))
            .collect()
    }

    /// The subjects of the messages in the conversation of the message with this subject.
    async fn conversation(&self, subject: &str) -> Vec<String> {
        let subject = subject.to_owned();
        let read = self.store.read(move |tx| {
            let id = "SELECT id FROM messages WHERE subject = ?1";
            let id = tx.query_row(id, [subject], |row| row.get(0))?;
            let rows = messages::rows(tx, &threads::messages(tx, id)?)?;
            Ok(rows.into_iter().map(|row| row.subject.unwrap()).collect())
        });
        read.await.unwrap()
    }

    /// The database is consistent, however it came about.
    async fn check(&self) {
        let read = self.store.read(|tx| {
            for (name, sql) in [
                (
                    "wrong copy of the thread",
                    "SELECT count(*) FROM placements p JOIN messages m ON m.id = message_id
                     WHERE p.thread_id IS NOT m.thread_id",
                ),
                (
                    "wrong newest message",
                    "SELECT count(*) FROM (SELECT is_latest, row_number() OVER (
                         PARTITION BY folder_id, thread_id ORDER BY received_at DESC, id DESC) n
                     FROM placements) WHERE is_latest <> (n = 1)",
                ),
                (
                    "wrong count",
                    "SELECT count(*) FROM folders WHERE thread_count <> (
                         SELECT count(DISTINCT thread_id) FROM placements
                         WHERE folder_id = folders.id)",
                ),
                (
                    "links of nothing",
                    "SELECT count(*) FROM thread_links l WHERE NOT EXISTS (
                         SELECT 1 FROM messages m
                         WHERE m.thread_id = l.thread_id AND m.account_id = l.account_id)",
                ),
            ] {
                let wrong: u32 = tx.query_row(sql, [], |row| row.get(0))?;
                assert_eq!(wrong, 0, "{name}");
            }
            Ok(())
        });
        read.await.unwrap();
    }
}

/// `name` is the subject, and the Message-ID is made of it.
fn message(uid: u32, name: &str, references: &[&str]) -> NewMessage {
    let references: Vec<_> = references
        .iter()
        .map(|name| format!("\"{name}@x\""))
        .collect();
    NewMessage {
        uid,
        message_id_header: Some(format!("{name}@x")),
        references_json: Some(format!("[{}]", references.join(","))),
        subject: Some(name.to_owned()),
        received_at: i64::from(uid),
        ..NewMessage::default()
    }
}

fn answer(uid: u32, name: &str, parent: &str) -> NewMessage {
    NewMessage {
        in_reply_to: Some(format!("{parent}@x")),
        ..message(uid, name, &[])
    }
}

#[tokio::test]
async fn messages_are_grouped_in_whatever_order_they_arrive() {
    let all = || {
        vec![
            message(1, "a", &[]),
            answer(2, "b", "a"),
            message(3, "c", &["a", "b"]),
            // These two only have a message in common that never arrived.
            message(4, "d", &["missing"]),
            answer(5, "e", "missing"),
            message(6, "f", &[]),
        ]
    };
    let mut rng = Rng::with_seed(1);
    for _ in 0..20 {
        let mut order = all();
        rng.shuffle(&mut order);
        let fixture = fixture().await;
        for message in order {
            fixture.save(INBOX, message).await;
        }
        let expected = [("f", 1), ("e", 2), ("c", 3)];
        let expected = expected.map(|(name, size)| (name.to_owned(), size));
        assert_eq!(fixture.listed(INBOX).await, expected);
        assert_eq!(fixture.conversation("b").await, ["c", "b", "a"]);
        fixture.check().await;
    }
}

#[tokio::test]
async fn a_conversation_has_the_state_of_all_its_messages() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, "question", &[])).await;
    let mut sent = answer(2, "answer", "question");
    sent.flags.seen = true;
    fixture.save(SENT, sent).await;
    let mut thanks = answer(3, "thanks", "answer");
    thanks.flags.seen = true;
    fixture.save(INBOX, thanks).await;
    fixture
        .save(OTHER_ACCOUNT, answer(1, "same", "question"))
        .await;

    let state = |rows: Vec<Listed>| {
        assert_eq!(rows.len(), 1);
        (
            rows[0].flags.seen,
            rows[0].flags.flagged,
            rows[0].thread_size,
        )
    };
    // The first one is unread. The one in the other account is another conversation.
    assert_eq!(state(fixture.conversations(INBOX).await), (false, false, 3));
    assert_eq!(state(fixture.conversations(SENT).await), (true, false, 3));
    assert_eq!(state(fixture.conversations(OTHER_ACCOUNT).await).2, 1);
    assert_eq!(
        fixture.conversation("question").await,
        ["thanks", "answer", "question"]
    );

    let read = messages::Flags {
        seen: true,
        flagged: true,
        ..messages::Flags::default()
    };
    fixture
        .write(move |tx| messages::set_flags(tx, INBOX, 1, read))
        .await;
    assert_eq!(state(fixture.conversations(INBOX).await), (true, true, 3));
}

#[tokio::test]
async fn deleted_messages_leave_the_conversation() {
    let fixture = fixture().await;
    for uid in 1..=3 {
        fixture
            .save(INBOX, message(uid, &uid.to_string(), &["start"]))
            .await;
    }
    // Moved to the trash.
    fixture.save(TRASH, message(3, "3", &["start"])).await;
    fixture.write(|tx| messages::remove(tx, INBOX, &[3])).await;
    fixture.check().await;
    assert_eq!(fixture.listed(INBOX).await, [("2".to_owned(), 2)]);
    assert_eq!(fixture.conversation("1").await, ["2", "1"]);
    // Whoever looks at it there wants to know what it was about.
    assert_eq!(fixture.listed(TRASH).await, [("3".to_owned(), 3)]);
    assert_eq!(fixture.conversation("3").await, ["3", "2", "1"]);

    fixture.write(|tx| folders::reset(tx, INBOX)).await;
    assert_eq!(fixture.listed(INBOX).await, []);
    fixture.write(|tx| folders::remove(tx, TRASH)).await;
    fixture
        .write(|tx| messages::remove_orphans(tx, 1, 10))
        .await;
    fixture.check().await;
    let links = fixture.store.read(|tx| {
        let count = "SELECT count(*) FROM thread_links";
        Ok(tx.query_row(count, [], |row| row.get::<_, u32>(0))?)
    });
    assert_eq!(links.await.unwrap(), 0);
}

#[tokio::test]
async fn headers_that_arrive_late_connect_conversations() {
    let fixture = fixture().await;
    let unknown = |uid| NewMessage {
        uid,
        gm_msgid: Some(u64::from(uid)),
        received_at: i64::from(uid),
        ..NewMessage::default()
    };
    fixture.save(INBOX, message(1, "first", &[])).await;
    fixture.save(INBOX, unknown(2)).await;
    fixture.save(INBOX, unknown(3)).await;
    assert_eq!(fixture.conversations(INBOX).await.len(), 3);

    // Found in another folder, and downloaded.
    let known = NewMessage {
        gm_msgid: Some(2),
        ..answer(2, "second", "first")
    };
    fixture.save(SENT, known).await;
    let body = NewBody {
        blob_key: "file".to_owned(),
        headers: Headers {
            subject: Some("third".to_owned()),
            in_reply_to: Some("second@x".to_owned()),
            ..Headers::default()
        },
        ..NewBody::default()
    };
    fixture.write(move |tx| bodies::save(tx, 3, &body, 0)).await;
    assert_eq!(fixture.listed(INBOX).await, [("third".to_owned(), 3)]);
    fixture.check().await;
}

/// Compares with the obvious way to find out what belongs together.
#[tokio::test]
async fn random_changes_keep_everything_consistent() {
    for seed in 0..15 {
        let mut rng = Rng::with_seed(seed);
        let fixture = fixture().await;
        let mut links: Vec<BTreeSet<String>> = Vec::new();
        for uid in 1..=60 {
            let folder = rng.i64(INBOX..=TRASH);
            let name = |rng: &mut Rng| format!("{}", rng.u32(0..80));
            // Several messages can have the same Message-ID.
            let own = name(&mut rng);
            let references: Vec<_> = (0..rng.usize(0..3)).map(|_| name(&mut rng)).collect();
            let references: Vec<_> = references.iter().map(String::as_str).collect();
            let message = NewMessage {
                received_at: rng.i64(0..30),
                size: uid,
                ..message(uid, &own, &references)
            };
            let ids = references.iter().copied().chain([own.as_str()]);
            links.push(ids.map(str::to_owned).collect());
            fixture.save(folder, message).await;
            if rng.u32(..4) == 0 {
                let uids: Vec<_> = (0..3).map(|_| rng.u32(1..=uid)).collect();
                fixture
                    .write(move |tx| messages::remove(tx, folder, &uids))
                    .await;
            }
            if uid % 10 == 0 {
                fixture.check().await;
            }
        }
        // Every message stays, only not in a folder.
        let mut groups: Vec<(BTreeSet<String>, BTreeSet<i64>)> = Vec::new();
        for (ids, message) in links.into_iter().zip(1..) {
            let mut joined = (ids, BTreeSet::from([message]));
            groups.retain(|group| {
                let is_separate = group.0.is_disjoint(&joined.0);
                if !is_separate {
                    joined.0.extend(group.0.iter().cloned());
                    joined.1.extend(&group.1);
                }
                is_separate
            });
            groups.push(joined);
        }
        let expected: BTreeSet<_> = groups.into_iter().map(|(_, messages)| messages).collect();
        let found = fixture.store.read(|tx| {
            let mut threads = BTreeMap::<i64, BTreeSet<i64>>::new();
            let mut statement = tx.prepare("SELECT thread_id, id FROM messages")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                threads.entry(row.get(0)?).or_default().insert(row.get(1)?);
            }
            Ok(threads.into_values().collect::<BTreeSet<_>>())
        });
        assert_eq!(found.await.unwrap(), expected, "seed {seed}");
        fixture
            .write(|tx| {
                messages::remove_orphans(tx, 1, 1000)?;
                folders::remove(tx, SENT)?;
                messages::remove_orphans(tx, 1, 1000)
            })
            .await;
        fixture.check().await;
        fixture
            .write(|tx| mail_store::accounts::delete(tx, 1))
            .await;
        fixture.check().await;
    }
}

/// Nobody has a conversation like this, but anybody can send a header like this.
#[tokio::test]
async fn huge_reference_lists_are_limited() {
    let fixture = fixture().await;
    let names: Vec<_> = (0..5000).map(|number| number.to_string()).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    fixture.save(INBOX, message(1, "long", &names)).await;
    fixture.save(INBOX, message(2, "0", &[])).await;
    fixture.save(INBOX, message(3, "4999", &[])).await;
    fixture.save(INBOX, message(4, "2500", &[])).await;
    assert_eq!(
        fixture.listed(INBOX).await,
        [("2500".to_owned(), 1), ("4999".to_owned(), 3)]
    );
}

/// Whatever is chosen for a row is what the row shows afterwards, and other folders stay as they
/// are.
#[tokio::test]
async fn conversations_are_marked_as_their_rows_show_them() {
    let fixture = fixture().await;
    fixture.save(INBOX, message(1, "a", &[])).await;
    fixture.save(INBOX, answer(2, "b", "a")).await;
    fixture.save(TRASH, answer(3, "c", "a")).await;
    fixture.save(INBOX, message(4, "other", &[])).await;
    let thread = fixture.conversations(INBOX).await[1].thread_id;
    let mark = async |flag, value| {
        let write = fixture.write(move |tx| {
            let ids = threads::to_change(tx, &[thread, 999], &[INBOX, SENT], flag, value)?;
            operations::set_flag(tx, &ids, flag, value, 0)?;
            Ok(ids.len())
        });
        let changed = write.await;
        let rows = fixture.conversations(INBOX).await;
        let shown = match flag {
            Flag::Seen => rows[1].flags.seen,
            Flag::Flagged => rows[1].flags.flagged,
        };
        assert_eq!(shown, value, "{flag:?}");
        assert!(!rows[0].flags.seen && !rows[0].flags.flagged);
        let trash = fixture.conversations(TRASH).await;
        assert!(!trash[0].flags.seen && !trash[0].flags.flagged);
        changed
    };
    assert_eq!(mark(Flag::Seen, true).await, 2);
    assert_eq!(mark(Flag::Seen, true).await, 0);
    assert_eq!(mark(Flag::Seen, false).await, 1, "only the newest");
    assert_eq!(mark(Flag::Flagged, true).await, 1);
    // The older one was starred alone.
    fixture
        .write(|tx| operations::set_flag(tx, &[1], Flag::Flagged, true, 0))
        .await;
    assert_eq!(mark(Flag::Flagged, false).await, 2);
}

/// What was chosen in a list is asked about after every change.
#[tokio::test]
async fn only_what_is_certainly_gone_is_missing() {
    let fixture = fixture().await;
    for (folder, uid, name) in [
        (INBOX, 1, "one"),
        (INBOX, 2, "two"),
        (SENT, 1, "sent"),
        (OTHER_ACCOUNT, 1, "other"),
    ] {
        fixture.save(folder, message(uid, name, &[])).await;
    }
    fixture.save(INBOX, answer(3, "answer", "one")).await;
    fixture.save(SENT, answer(2, "mine", "two")).await;
    let id = async |subject: &'static str, column: &'static str| {
        let sql = format!("SELECT {column} FROM messages WHERE subject = ?1");
        let read = fixture
            .store
            .read(move |tx| Ok(tx.query_row(&sql, [subject], |row| row.get::<_, i64>(0))?));
        read.await.unwrap()
    };
    let missing = async |folders: Option<&'static [i64]>, kind, ids: &[i64]| {
        let ids = ids.to_vec();
        let read = fixture
            .store
            .read(move |tx| messages::missing(tx, folders, Section::Everything, kind, &ids));
        read.await.unwrap()
    };
    let inboxes: Option<&[i64]> = Some(&[INBOX, OTHER_ACCOUNT]);
    let inbox: Option<&[i64]> = Some(&[INBOX]);
    let (one, two, sent, other, answer) = (
        id("one", "id").await,
        id("two", "id").await,
        id("sent", "id").await,
        id("other", "id").await,
        id("answer", "id").await,
    );
    let threads = [
        id("one", "thread_id").await,
        id("two", "thread_id").await,
        id("other", "thread_id").await,
    ];
    let all = [one, two, sent, other, answer, 999];

    assert_eq!(missing(None, Rows::Messages, &all).await, [999]);
    assert_eq!(missing(inboxes, Rows::Messages, &all).await, [sent, 999]);
    let expected = [sent, other, 999];
    assert_eq!(missing(inbox, Rows::Messages, &all).await, expected);
    let expected: [i64; 0] = [];
    assert_eq!(
        missing(inboxes, Rows::Conversations, &threads).await,
        expected
    );
    assert_eq!(missing(Some(&[]), Rows::Messages, &[one]).await, [one]);

    // One message of the first conversation, and all that the folder has of the second.
    let gone = |tx: &Transaction<'_>| messages::remove(tx, INBOX, &[1, 2]);
    fixture.write(gone).await;
    assert_eq!(
        missing(inbox, Rows::Messages, &[one, two, answer]).await,
        [one, two]
    );
    assert_eq!(
        missing(None, Rows::Messages, &[one, two, answer]).await,
        [one, two]
    );
    let expected = [threads[1]];
    assert_eq!(
        missing(inboxes, Rows::Conversations, &threads).await,
        expected
    );

    // The server has given the inbox new UIDs. Until everything was fetched again, nobody knows
    // what is gone there. That says nothing about other accounts.
    fixture.save(OTHER_ACCOUNT, message(2, "short", &[])).await;
    let (short, its_thread) = (id("short", "id").await, id("short", "thread_id").await);
    let gone = |tx: &Transaction<'_>| messages::remove(tx, OTHER_ACCOUNT, &[2]);
    fixture.write(gone).await;
    fixture.write(|tx| folders::open(tx, INBOX, 5)).await;
    for step in 0..3 {
        let asked = [one, answer, short];
        assert_eq!(
            missing(inboxes, Rows::Messages, &asked).await,
            [short],
            "{step}"
        );
        assert_eq!(
            missing(None, Rows::Messages, &asked).await,
            [short],
            "{step}"
        );
        let asked = [threads[0], threads[1], its_thread, 999];
        let expected = [its_thread];
        assert_eq!(
            missing(inboxes, Rows::Conversations, &asked).await,
            expected,
            "{step}"
        );
        // Other folders are complete.
        assert_eq!(missing(Some(&[SENT]), Rows::Messages, &[one]).await, [one]);
        match step {
            0 => {
                fixture
                    .write(|tx| folders::start_sync(tx, INBOX, 50, 60, None, 0))
                    .await
            }
            _ => {
                fixture
                    .write(|tx| folders::extend_down(tx, INBOX, 20))
                    .await
            }
        }
    }
    let changes = fixture.store.subscribe();
    fixture.save(INBOX, answer_again()).await;
    fixture.write(|tx| folders::extend_down(tx, INBOX, 1)).await;
    assert!(changes.next().await.folders.contains(&INBOX));
    assert_eq!(missing(inbox, Rows::Messages, &[one, answer]).await, [one]);
    assert_eq!(
        missing(inboxes, Rows::Conversations, &threads).await,
        [threads[1]]
    );
}

/// The same message, as the server has it after it has started to count again.
fn answer_again() -> NewMessage {
    NewMessage {
        received_at: 3,
        ..answer(12, "answer", "one")
    }
}
