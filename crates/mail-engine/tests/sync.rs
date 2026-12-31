//! First sync and backfill against the fake server, with the failures that can happen on the way.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;

use std::{collections::HashSet, sync::Arc, time::Duration};

use mail_engine::{
    AccountState, Accounts, Connector, Error, MemorySecretStore, OAuthClients, PasswordAccount,
    Provider, Result, Server, Store, Sync, TlsMode, secrecy::SecretString,
};
use mail_store::{
    arrivals, folders,
    messages::{self, Rows},
    operations::{self, Flag},
    rusqlite,
    sorting::Section,
};
use mail_test_server::{FakeServer, GREETING, Step};
use mailbox::{FakeFolder, Folders, Mail, contains, parse_set};
use tempfile::TempDir;

struct Fixture {
    server: FakeServer,
    folders: Folders,
    store: Arc<Store>,
    accounts: Accounts,
    account: i64,
    sync: Sync,
    _dir: TempDir,
}

impl Fixture {
    async fn new<const N: usize>(folders: [(&str, FakeFolder); N]) -> Self {
        let server = FakeServer::start().await;
        let folders = Folders::serve(&server, folders);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
        let address = |port| Server {
            host: "127.0.0.1".to_owned(),
            port,
            tls: TlsMode::Implicit,
        };
        let account = PasswordAccount::new(
            Provider::Other,
            "user@example.com",
            None,
            None,
            address(server.address().port()),
            address(465),
        );
        let password = SecretString::from("secret");
        let account = accounts.add_password(account.unwrap(), &password).await;
        let connector = Connector::trusting(server.authority())
            .unwrap()
            .answer_timeout(Duration::from_secs(5));
        Self {
            sync: Sync::new(store.clone(), accounts.clone(), connector).batch_size(10),
            account: account.unwrap().id,
            server,
            folders,
            store,
            accounts,
            _dir: dir,
        }
    }

    async fn run(&self) -> Result<Vec<i64>> {
        self.sync.run(self.account).await
    }

    async fn query<T: Send + 'static + rusqlite::types::FromSql>(
        &self,
        sql: &'static str,
    ) -> Vec<T> {
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(sql)?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        });
        read.await.unwrap()
    }

    async fn uids(&self, folder: &'static str) -> Vec<u32> {
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(
                "SELECT uid FROM placements JOIN folders ON folders.id = folder_id
                 WHERE remote_name = ?1 ORDER BY uid",
            )?;
            let rows = statement.query_map([folder], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        });
        read.await.unwrap()
    }

    /// The cursors of the inbox.
    async fn cursors(&self) -> (Option<u32>, u32) {
        let account = self.account;
        let folders = self.store.read(move |tx| folders::list(tx, account)).await;
        let folders = folders.unwrap();
        let inbox = folders.iter().find(|folder| folder.remote_name == "INBOX");
        let inbox = inbox.unwrap();
        (inbox.backfill_uid_low, inbox.synced_uid_high)
    }

    /// Changes the folders like another mail program would.
    fn change(&self, folder: &str, change: impl FnOnce(&mut FakeFolder)) {
        change(self.folders.all().get_mut(folder).unwrap());
    }

    /// The UIDs in the inbox that are marked as read.
    async fn seen(&self) -> Vec<u32> {
        let sql = "SELECT uid FROM placements JOIN folders ON folders.id = folder_id
                   WHERE remote_name = 'INBOX' AND seen ORDER BY uid";
        self.query(sql).await
    }

    /// Returns the commands that were sent since the last call and contain `text`.
    fn new_commands(&self, seen: &mut usize, text: &str) -> Vec<String> {
        let commands = self.server.commands();
        let new = commands[*seen..].iter().filter(|c| c.contains(text));
        let new = new.cloned().collect();
        *seen = commands.len();
        new
    }

    /// Checks that the inbox has exactly the messages of the server.
    async fn assert_complete(&self) {
        let expected: Vec<_> = self.folders.all()["INBOX"].mails.keys().copied().collect();
        assert_eq!(self.uids("INBOX").await, expected);
        assert_eq!(self.cursors().await.0, Some(1));
    }
}

#[tokio::test]
async fn messages_are_saved_with_their_content() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new([]))]).await;
    fixture.folders.add(
        "INBOX",
        Mail {
            headers: "Subject: =?utf-8?B?5Lit5paH?=\r\nFrom: A <a@example.com>\r\n\
                      To: b@example.com\r\nMessage-ID: <1@example.com>\r\n\
                      In-Reply-To: <0@example.com>\r\nReferences: <x@y> <0@example.com>\r\n\r\n"
                .to_owned(),
            body: String::new(),
            flags: r"\Seen \Answered".to_owned(),
            date: "01-Jan-1970 00:01:00 +0000",
            structure: r#"("APPLICATION" "PDF" NIL NIL NIL "BASE64" 1)"#,
            gmail_id: None,
        },
    );
    fixture.run().await.unwrap();
    let rows = fixture
        .query::<String>(
            "SELECT json_array(subject, from_json, to_json, cc_json, message_id_header, in_reply_to,
                 references_json, m.received_at, size, has_attachments, seen, flagged, answered)
             FROM messages m JOIN placements ON message_id = m.id",
        )
        .await;
    assert_eq!(
        rows,
        [
            r#"["中文","[{\"name\":\"A\",\"email\":\"a@example.com\"}]","[{\"email\":\"b@example.com\"}]",null,"1@example.com","0@example.com","[\"x@y\",\"0@example.com\"]",60,171,1,1,0,1]"#
        ]
    );
}

#[tokio::test]
async fn whole_history_is_fetched_from_new_to_old() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=35))]).await;
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
    assert_eq!(fixture.cursors().await, (Some(1), 35));
    let fetched: Vec<_> = fixture
        .server
        .commands()
        .iter()
        .filter(|command| command.contains("HEADER.FIELDS"))
        .map(|command| command.split(' ').nth(2).unwrap().to_owned())
        .collect();
    assert_eq!(fetched, ["26:35", "16:25", "6:15", "1:5"]);

    // A second run has nothing left to fetch.
    fixture.run().await.unwrap();
    let fetches = |c: &String| c.contains("HEADER.FIELDS");
    let commands = fixture.server.commands();
    assert_eq!(commands.iter().filter(|c| fetches(c)).count(), 4);
}

#[tokio::test]
async fn large_gaps_between_uids_are_crossed() {
    let uids = (1..=5)
        .chain(1_000_000..1_000_025)
        .chain([3_000_000_000, 4_294_967_290]);
    let fixture = Fixture::new([("INBOX", FakeFolder::new(uids))]).await;
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
    let searches = |c: &&String| c.starts_with("UID SEARCH");
    let commands = fixture.server.commands();
    assert!(commands.iter().filter(searches).count() < 60);
}

/// A folder that is empty at first must receive messages later.
#[tokio::test]
async fn folder_that_was_empty_receives_new_messages() {
    let mut had_messages = FakeFolder::new([]);
    had_messages.uid_next = Some(8);
    let mut without_uid_next = FakeFolder::new([]);
    without_uid_next.uid_next = None;
    for folder in [FakeFolder::new([]), had_messages, without_uid_next] {
        let fixture = Fixture::new([("INBOX", folder)]).await;
        fixture.run().await.unwrap();
        fixture.run().await.unwrap();
        assert!(fixture.uids("INBOX").await.is_empty());

        let next = fixture.folders.all()["INBOX"].uid_next.unwrap_or(1);
        fixture.folders.all().get_mut("INBOX").unwrap().uid_next = Some(next);
        fixture.folders.add("INBOX", Mail::new(1));
        fixture.folders.add("INBOX", Mail::new(2));
        fixture.run().await.unwrap();
        assert_eq!(fixture.uids("INBOX").await, [next, next + 1]);
    }
}

#[tokio::test]
async fn new_messages_are_added_even_if_there_are_many() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=3))]).await;
    fixture.run().await.unwrap();
    for number in 4..=40 {
        fixture.folders.add("INBOX", Mail::new(number));
    }
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
    assert_eq!(fixture.cursors().await, (Some(1), 40));
}

/// Breaks the connection after a different number of commands in every run. Each run continues
/// where the last one ended, and the cursors never cover a message that is not saved.
#[tokio::test]
async fn interrupted_sync_continues_without_losing_anything() {
    let inbox = FakeFolder::new((1..=120).step_by(2));
    let fixture = Fixture::new([("INBOX", inbox)]).await;
    let mut interruptions = 0;
    loop {
        *fixture.folders.fuse.lock().unwrap() = Some(interruptions % 8);
        let result = fixture.run().await;

        if let (Some(low), high) = fixture.cursors().await {
            let mut covered: Vec<_> = {
                let folders = fixture.folders.all();
                folders["INBOX"].mails.keys().copied().collect()
            };
            covered.retain(|uid| (low..=high).contains(uid));
            assert_eq!(fixture.uids("INBOX").await, covered);
        }
        match result {
            Ok(_) => break,
            Err(error) => assert_eq!(error.code(), "server_unreachable"),
        }
        interruptions += 1;
        // New messages keep arriving.
        fixture.folders.add("INBOX", Mail::new(1000));
        assert!(interruptions < 100, "no progress");
    }
    assert!(interruptions > 5);
    fixture.assert_complete().await;
}

/// One message that breaks the answer must neither stop the sync nor get lost.
#[tokio::test]
async fn message_that_cannot_be_parsed_does_not_affect_others() {
    for item in ["HEADER.FIELDS", "BODYSTRUCTURE"] {
        let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=30))]).await;
        let original = fixture.folders.clone();
        fixture.server.always_with("UID FETCH", move |command| {
            let set = parse_set(command.split(' ').nth(2).unwrap());
            if contains(&set, 13) && command.contains(item) {
                return vec![Step::line("* 13 FETCH ((( nonsense")];
            }
            original.fetch(command)
        });
        fixture.run().await.unwrap();
        fixture.assert_complete().await;
        assert!(fixture.server.connections() < 12);

        let sql = if item == "HEADER.FIELDS" {
            "SELECT uid FROM placements JOIN messages m ON m.id = message_id WHERE subject IS NULL"
        } else {
            "SELECT uid FROM placements JOIN messages m ON m.id = message_id
             WHERE has_attachments IS NULL"
        };
        assert_eq!(fixture.query::<u32>(sql).await, [13], "{item}");
    }
}

#[tokio::test]
async fn message_that_the_server_never_describes_is_not_lost() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=12))]).await;
    let original = fixture.folders.clone();
    fixture.server.always_with("UID FETCH", move |command| {
        let mut steps = original.fetch(command);
        steps.retain(|step| !matches!(step, Step::Line(line) if line.contains("UID 7 ")));
        steps
    });
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
}

#[tokio::test]
async fn message_deleted_between_search_and_fetch_is_skipped() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=5))]).await;
    fixture.server.once(
        "UID SEARCH",
        [Step::line("* SEARCH 1 2 3 4 5 6"), Step::finish("OK")],
    );
    fixture.folders.all().get_mut("INBOX").unwrap().uid_next = Some(7);
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
    assert_eq!(fixture.cursors().await, (Some(1), 6));
}

/// If nothing can be fetched, the problem is not a single message. The cursor must stay.
#[tokio::test]
async fn general_failure_does_not_move_the_cursor() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=30))]).await;
    fixture
        .server
        .always("UID FETCH", [Step::finish("NO [INUSE] try later")]);
    let error = fixture.run().await.unwrap_err();
    assert_eq!(error.code(), "server_error");
    assert_eq!(fixture.cursors().await, (None, 0));

    fixture
        .server
        .always("UID FETCH", [Step::finish("NO something is wrong")]);
    assert_eq!(fixture.run().await.unwrap().len(), 1, "skipped");
    assert_eq!(fixture.cursors().await, (None, 0));
    assert!(fixture.uids("INBOX").await.is_empty());

    let original = fixture.folders.clone();
    fixture
        .server
        .always_with("UID FETCH", move |command| original.fetch(command));
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
}

#[tokio::test]
async fn folders_are_synced_by_importance_and_refused_ones_are_skipped() {
    let folder = |attributes, uids| FakeFolder {
        attributes,
        ..FakeFolder::new(uids)
    };
    let fixture = Fixture::new([
        ("A", folder("", 1..=15)),
        ("All", folder(r"\All", 1..=2)),
        ("Drafts", folder(r"\Drafts", 1..=2)),
        ("INBOX", folder("", 1..=15)),
        ("Parent", folder(r"\Noselect", 1..=2)),
        ("&ZeVnLIqe-", folder("", 1..=2)),
    ])
    .await;
    fixture
        .server
        .once("SELECT \"Drafts\"", [Step::finish("NO no access")]);
    fixture.run().await.unwrap();
    let selected: Vec<_> = fixture
        .server
        .commands()
        .into_iter()
        .filter_map(|c| Some(c.strip_prefix("SELECT ")?.trim_matches('"').to_owned()))
        .collect();
    let order = ["INBOX", "Drafts", "&ZeVnLIqe-", "A", "All"];
    // First the recent messages of every folder, then the history of those that have more.
    let history = ["INBOX", "A"];
    assert_eq!(selected, [&order[..], &history].concat());
    for (name, count) in [
        ("INBOX", 15),
        ("A", 15),
        ("All", 2),
        ("&ZeVnLIqe-", 2),
        ("Parent", 0),
    ] {
        assert_eq!(fixture.uids(name).await.len(), count, "{name}");
    }
    let names = fixture
        .query::<String>("SELECT display_name FROM folders")
        .await;
    assert!(names.contains(&"日本語".to_owned()), "{names:?}");
}

#[tokio::test]
async fn message_in_several_gmail_folders_is_stored_once() {
    let gmail = |id, flags: &str| Mail {
        gmail_id: Some(id),
        flags: flags.to_owned(),
        ..Mail::new(1)
    };
    let mut inbox = FakeFolder::new([]);
    inbox.add(gmail(u64::MAX, ""));
    let mut all = FakeFolder::new([]);
    all.add(gmail(5, ""));
    all.add(gmail(u64::MAX, r"\Seen"));
    let fixture = Fixture::new([("INBOX", inbox), ("All", all)]).await;
    fixture.server.set_capabilities("IMAP4rev1 X-GM-EXT-1");
    fixture.run().await.unwrap();
    let count = fixture.query::<u32>("SELECT count(*) FROM messages").await;
    assert_eq!(count, [2]);
    // Gmail has one state for all folders, and the latest answer counts.
    let seen = "SELECT seen FROM placements JOIN messages m ON m.id = message_id
                WHERE gm_msgid = -1";
    assert_eq!(fixture.query::<bool>(seen).await, [true, true]);
}

const GMAIL: &str = "IMAP4rev1 CONDSTORE X-GM-EXT-1";

/// An inbox with the last of the messages 1 to 30, and a folder with all of them.
async fn gmail() -> Fixture {
    let folder = |numbers: std::ops::RangeInclusive<u32>| {
        let mut folder = FakeFolder::new([]);
        for number in numbers {
            folder.add(Mail {
                gmail_id: Some(number.into()),
                ..Mail::new(number)
            });
        }
        folder
    };
    let mut all = folder(1..=30);
    all.attributes = r"\All";
    let fixture = Fixture::new([("INBOX", folder(21..=30)), ("All", all)]).await;
    fixture.server.set_capabilities(GMAIL);
    fixture
}

const CONTENTS: &str = "SELECT count(*) FROM messages";
const PLACEMENTS: &str = "SELECT count(*) FROM placements";

#[tokio::test]
async fn gmail_headers_are_fetched_once() {
    let fixture = gmail().await;
    fixture.run().await.unwrap();
    assert_eq!(fixture.query::<u32>(CONTENTS).await, [30]);
    assert_eq!(fixture.query::<u32>(PLACEMENTS).await, [40]);
    let complete = "SELECT count(*) FROM messages
                    WHERE subject IS NOT NULL AND has_attachments = 0";
    assert_eq!(fixture.query::<u32>(complete).await, [30]);

    for item in ["HEADER.FIELDS", "BODYSTRUCTURE"] {
        let commands = fixture.server.commands();
        let fetches = commands.iter().filter(|c| c.contains(item));
        let uids: Vec<_> = fetches.map(|c| c.split(' ').nth(2).unwrap()).collect();
        // The inbox, and then only what is not in it.
        assert_eq!(uids, ["1:10", "11:20", "1:10"], "{item}");
    }
}

/// The server reports changes for each folder, but the user should see them everywhere at once.
#[tokio::test]
async fn gmail_flags_are_the_same_in_all_folders() {
    let fixture = gmail().await;
    fixture.run().await.unwrap();
    let state = "SELECT remote_name || ' ' || seen || flagged FROM placements
                 JOIN folders ON folders.id = folder_id JOIN messages m ON m.id = message_id
                 WHERE gm_msgid = 25 ORDER BY remote_name";
    for (folder, uid, flags, expected) in [
        ("INBOX", 5, r"\Seen", "10"),
        ("All", 25, r"\Seen \Flagged", "11"),
        ("INBOX", 5, "", "00"),
    ] {
        fixture.change(folder, |folder| folder.set_flags(uid, flags));
        fixture.run().await.unwrap();
        let expected = [format!("All {expected}"), format!("INBOX {expected}")];
        assert_eq!(fixture.query::<String>(state).await, expected, "{folder}");
        let others = "SELECT count(*) FROM placements JOIN messages m ON m.id = message_id
                      WHERE gm_msgid <> 25 AND (seen OR flagged)";
        assert_eq!(fixture.query::<u32>(others).await, [0]);
    }
}

/// Changes by the user are sent first, once for all folders, and sync does not undo them.
#[tokio::test]
async fn gmail_gets_local_changes_once() {
    let fixture = gmail().await;
    fixture.run().await.unwrap();
    let change = fixture.store.write(|tx| {
        let id = "SELECT id FROM messages WHERE gm_msgid = 25";
        let id = tx.query_row(id, [], |row| row.get(0))?;
        operations::set_flag(tx, &[id], Flag::Flagged, true, 0)
    });
    change.await.unwrap();
    let mut seen = fixture.server.commands().len();
    fixture.run().await.unwrap();
    assert_eq!(fixture.new_commands(&mut seen, "UID STORE").len(), 1);
    for (folder, uid) in [("INBOX", 5), ("All", 25)] {
        assert_eq!(fixture.folders.flags(folder, uid), r"\Flagged");
    }
    let flagged = "SELECT count(*) FROM placements WHERE flagged AND server_flagged IS NULL";
    assert_eq!(fixture.query::<u32>(flagged).await, [2]);
}

/// Elsewhere, copies of a message are independent.
#[tokio::test]
async fn flags_of_copies_on_other_servers_are_independent() {
    let folder = || {
        let mut folder = FakeFolder::new([]);
        folder.add(Mail::new(1));
        folder
    };
    let fixture = Fixture::new([("INBOX", folder()), ("Copy", folder())]).await;
    fixture.run().await.unwrap();
    assert_eq!(fixture.query::<u32>(CONTENTS).await, [1]);
    fixture.change("Copy", |folder| folder.set_flags(1, r"\Seen"));
    fixture.run().await.unwrap();
    let seen = "SELECT count(*) FROM placements WHERE seen";
    assert_eq!(fixture.query::<u32>(seen).await, [1]);
}

#[tokio::test]
async fn archived_gmail_message_keeps_its_content() {
    let fixture = gmail().await;
    fixture.run().await.unwrap();
    let id = "SELECT id FROM messages WHERE gm_msgid = 25";
    let before = fixture.query::<i64>(id).await;
    fixture.change("INBOX", |inbox| drop(inbox.mails.remove(&5)));
    fixture.run().await.unwrap();
    assert_eq!(fixture.query::<u32>(PLACEMENTS).await, [39]);
    assert_eq!(fixture.query::<i64>(id).await, before);

    // Deleted for good.
    fixture.change("All", |all| drop(all.mails.remove(&25)));
    fixture.run().await.unwrap();
    assert!(fixture.query::<i64>(id).await.is_empty());
    assert_eq!(fixture.query::<u32>(CONTENTS).await, [29]);
}

/// Another program removes the label of the inbox. The chosen message has left the inbox, but is
/// still in the folder with all messages and in the search results.
#[tokio::test]
async fn messages_that_lose_a_gmail_label_are_only_missing_there() {
    let fixture = gmail().await;
    // The messages 24 and 25 are a conversation. In the inbox, their UIDs are 4 and 5.
    for (folder, uids) in [("INBOX", [4, 5]), ("All", [24, 25])] {
        fixture.change(folder, |folder| {
            for (uid, headers) in uids.into_iter().zip([
                "Message-ID: <24@example.com>",
                "Message-ID: <25@example.com>\r\nIn-Reply-To: <24@example.com>",
            ]) {
                let mail = folder.mails.get_mut(&uid).unwrap();
                mail.headers = format!("Subject: Trip\r\n{headers}\r\n\r\n");
            }
        });
    }
    fixture.run().await.unwrap();
    let chosen = "SELECT id FROM messages WHERE gm_msgid IN (24, 25, 26) ORDER BY gm_msgid";
    let messages = fixture.query::<i64>(chosen).await;
    let threads = "SELECT DISTINCT thread_id FROM messages WHERE gm_msgid IN (24, 25)";
    let threads = fixture.query::<i64>(threads).await;
    assert_eq!((messages.len(), threads.len()), (3, 1));
    let all = fixture
        .query::<i64>("SELECT id FROM folders WHERE role = 'all'")
        .await;
    let inbox = fixture
        .query::<i64>("SELECT id FROM folders WHERE role = 'inbox'")
        .await;

    let missing = async |folders: Option<Vec<i64>>, kind, ids: &[i64]| {
        let ids = ids.to_vec();
        let find = move |tx: &rusqlite::Transaction<'_>| {
            messages::missing(tx, folders.as_deref(), Section::Everything, kind, &ids)
        };
        fixture.store.read(find).await.unwrap()
    };
    let inboxes = fixture.store.read(folders::inboxes).await.unwrap();
    // Message 25 leaves the inbox first, and then the rest of its conversation.
    for (uid, gone, gone_threads) in [(5, &messages[1..2], &[][..]), (4, &messages[..2], &threads)]
    {
        fixture.change("INBOX", |inbox| drop(inbox.mails.remove(&uid)));
        fixture.run().await.unwrap();
        for folders in [&inbox, &inboxes] {
            let found = missing(Some(folders.clone()), Rows::Messages, &messages).await;
            assert_eq!(found, gone);
            let found = missing(Some(folders.clone()), Rows::Conversations, &threads).await;
            assert_eq!(found, gone_threads);
        }
        for folders in [Some(all.clone()), None] {
            let found = missing(folders.clone(), Rows::Messages, &messages).await;
            assert!(found.is_empty(), "{folders:?}");
            let found = missing(folders.clone(), Rows::Conversations, &threads).await;
            assert!(found.is_empty(), "{folders:?}");
        }
    }
}

/// The headers of a message cannot be read in one folder. It must still be recognized in another.
#[tokio::test]
async fn gmail_message_without_headers_is_not_stored_twice() {
    let fixture = gmail().await;
    let original = fixture.folders.clone();
    let remaining = std::sync::atomic::AtomicU32::new(1);
    fixture.server.always_with("UID FETCH", move |command| {
        let mut steps = original.fetch(command);
        let is_first = command.contains("HEADER.FIELDS")
            && remaining.swap(0, std::sync::atomic::Ordering::Relaxed) == 1;
        if is_first {
            steps.retain(|step| !matches!(step, Step::Line(line) if line.contains("UID 5 ")));
        }
        steps
    });
    fixture.run().await.unwrap();
    assert_eq!(fixture.query::<u32>(CONTENTS).await, [30]);
    assert_eq!(fixture.query::<u32>(PLACEMENTS).await, [40]);
    let subject = "SELECT subject FROM messages WHERE gm_msgid = 25";
    assert_eq!(fixture.query::<String>(subject).await, ["Message 25"]);
}

/// Old content must not stay with UIDs that mean something else after a UIDVALIDITY change.
#[tokio::test]
async fn new_uid_validity_starts_the_folder_over() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=25))]).await;
    fixture.run().await.unwrap();
    {
        let mut folders = fixture.folders.all();
        let inbox = folders.get_mut("INBOX").unwrap();
        *inbox = FakeFolder::new([]);
        inbox.uid_validity = 2;
        inbox.add(Mail::new(77));
    }
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
    assert_eq!(fixture.cursors().await, (Some(1), 1));
    let subject = "SELECT subject FROM messages m JOIN placements ON message_id = m.id";
    assert_eq!(fixture.query::<String>(subject).await, ["Message 77"]);
    let messages = "SELECT count(*) FROM messages";
    assert_eq!(fixture.query::<u32>(messages).await, [1], "old content");
}

/// The messages that are still there keep their IDs and do not count as deleted in between, so the
/// user's choice stays.
#[tokio::test]
async fn messages_are_not_missing_while_a_folder_starts_over() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=25))]).await;
    fixture.run().await.unwrap();
    let ids = fixture
        .query::<i64>("SELECT id FROM messages ORDER BY subject")
        .await;
    let deleted = "SELECT id FROM messages WHERE subject = 'Message 7'";
    let deleted = fixture.query::<i64>(deleted).await;
    {
        let mut folders = fixture.folders.all();
        let inbox = folders.get_mut("INBOX").unwrap();
        *inbox = FakeFolder::new((1..=25).filter(|number| *number != 7));
        inbox.uid_validity = 2;
    }
    let missing = async || {
        let ids = ids.clone();
        let find = move |tx: &rusqlite::Transaction<'_>| {
            let inboxes = folders::inboxes(tx)?;
            messages::missing(
                tx,
                Some(&inboxes),
                Section::Everything,
                Rows::Messages,
                &ids,
            )
        };
        fixture.store.read(find).await.unwrap()
    };
    // The connection breaks again and again while the folder is read, so that it stays at every
    // step.
    let mut incomplete = 0;
    for commands in 0.. {
        *fixture.folders.fuse.lock().unwrap() = Some(commands % 8);
        let result = fixture.run().await;
        if result.is_ok() {
            break;
        }
        let known = fixture.uids("INBOX").await.len();
        if fixture.cursors().await.0 != Some(1) && known < 24 {
            assert!(missing().await.is_empty(), "{known} messages");
            incomplete += 1;
        }
        assert!(commands < 100, "no progress");
    }
    assert!(incomplete > 0);
    fixture.assert_complete().await;
    assert_eq!(missing().await, deleted);
}

#[tokio::test]
async fn refused_password_is_not_tried_again() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=2))]).await;
    fixture
        .server
        .once(GREETING, Step::bye("[UNAVAILABLE] too many connections"));
    let error = fixture.run().await.unwrap_err();
    assert_eq!(error.code(), "server_unavailable");
    let state = fixture.accounts.get(fixture.account).await.unwrap().state;
    assert_eq!(state, AccountState::Active);

    fixture
        .server
        .always("LOGIN", [Step::finish("NO [AUTHENTICATIONFAILED] no")]);
    for _ in 0..3 {
        let error = fixture.run().await.unwrap_err();
        assert!(matches!(error, Error::LoginRequired), "{error}");
    }
    assert_eq!(fixture.server.connections(), 2);
    let state = fixture.accounts.get(fixture.account).await.unwrap().state;
    assert_eq!(state, AccountState::LoginRefused);
}

const CONDSTORE: &str = "IMAP4rev1 CONDSTORE";

#[tokio::test]
async fn flag_changes_are_applied_with_condstore() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=45))]).await;
    fixture.server.set_capabilities(CONDSTORE);
    fixture.run().await.unwrap();
    let mut commands = 0;
    fixture.new_commands(&mut commands, "");

    // Nothing changed, so there is nothing to ask for.
    fixture.run().await.unwrap();
    let fetches = fixture.new_commands(&mut commands, "FETCH");
    assert!(fetches.is_empty(), "{fetches:?}");

    fixture.change("INBOX", |inbox| {
        inbox.set_flags(2, r"\Seen \Flagged");
        inbox.set_flags(44, r"\Seen");
    });
    fixture.folders.add("INBOX", Mail::new(46));
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [2, 44]);
    let changed = fixture.new_commands(&mut commands, "CHANGEDSINCE");
    assert_eq!(
        changed,
        ["UID FETCH 1:46 (UID FLAGS) (CHANGEDSINCE 1)"],
        "one request for everything"
    );

    fixture.change("INBOX", |inbox| inbox.set_flags(2, ""));
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [44]);
    let flagged = "SELECT count(*) FROM placements WHERE flagged";
    assert_eq!(fixture.query::<u32>(flagged).await, [0]);
}

/// The state of the server is only saved together with the changes that lead to it.
#[tokio::test]
async fn interrupted_flag_changes_are_fetched_again() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=5))]).await;
    fixture.server.set_capabilities(CONDSTORE);
    fixture.run().await.unwrap();
    fixture.change("INBOX", |inbox| inbox.set_flags(3, r"\Seen"));
    // The search for new messages still works.
    *fixture.folders.fuse.lock().unwrap() = Some(1);
    fixture.run().await.unwrap_err();
    assert!(fixture.seen().await.is_empty());
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [3]);
}

/// All flags are compared if the changes are not available.
#[tokio::test]
async fn condstore_without_usable_state_compares_everything() {
    // The server did not count before.
    let mut inbox = FakeFolder::new(1..=45);
    inbox.highest_modseq = None;
    let fixture = Fixture::new([("INBOX", inbox)]).await;
    fixture.server.set_capabilities(CONDSTORE);
    fixture.run().await.unwrap();
    fixture.change("INBOX", |inbox| {
        inbox.set_flags(2, r"\Seen");
        inbox.highest_modseq = Some(10);
    });
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [2]);

    // The server lost its state.
    fixture.change("INBOX", |inbox| {
        inbox.set_flags(3, r"\Seen");
        inbox.highest_modseq = Some(5);
    });
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [2, 3]);

    // The server does not keep its promise.
    let original = fixture.folders.clone();
    fixture.server.always_with("UID FETCH", move |command| {
        if command.contains("CHANGEDSINCE") {
            return vec![Step::finish("BAD unknown parameter")];
        }
        original.fetch(command)
    });
    fixture.change("INBOX", |inbox| inbox.set_flags(4, r"\Seen"));
    assert!(fixture.run().await.unwrap().is_empty());
    assert_eq!(fixture.seen().await, [2, 3, 4]);

    let modseq = "SELECT highest_modseq FROM folders";
    assert_eq!(fixture.query::<i64>(modseq).await, [6]);
}

#[tokio::test]
async fn flag_changes_are_applied_without_condstore() {
    let mut fixture = Fixture::new([("INBOX", FakeFolder::new(1..=45))]).await;
    fixture.run().await.unwrap();
    fixture.change("INBOX", |inbox| {
        inbox.set_flags(2, r"\Seen");
        inbox.set_flags(40, r"\Seen");
    });
    let mut commands = 0;
    fixture.new_commands(&mut commands, "");
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [40], "only recent messages");
    let fetches = fixture.new_commands(&mut commands, "FETCH");
    assert_eq!(fetches, ["UID FETCH 36:45 (UID FLAGS)"]);

    fixture.sync = fixture.sync.reconcile_interval(Duration::ZERO);
    fixture.run().await.unwrap();
    assert_eq!(fixture.seen().await, [2, 40]);
}

#[tokio::test]
async fn deleted_messages_disappear() {
    for capabilities in ["IMAP4rev1", CONDSTORE] {
        let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=450))]).await;
        fixture.server.set_capabilities(capabilities);
        fixture.run().await.unwrap();
        let mut commands = 0;
        fixture.new_commands(&mut commands, "");
        fixture.run().await.unwrap();
        let searches = fixture.new_commands(&mut commands, "UID SEARCH");
        assert_eq!(searches.len(), 1, "only for new messages");

        fixture.change("INBOX", |inbox| {
            inbox
                .mails
                .retain(|uid, _| ![1, 250, 251, 449].contains(uid));
        });
        fixture.folders.add("INBOX", Mail::new(451));
        fixture.run().await.unwrap();
        fixture.assert_complete().await;
        let messages = "SELECT count(*) FROM messages";
        assert_eq!(fixture.query::<u32>(messages).await, [447]);

        fixture.change("INBOX", |inbox| inbox.mails.clear());
        fixture.run().await.unwrap();
        fixture.assert_complete().await;
        assert_eq!(fixture.query::<u32>(messages).await, [0]);
    }
}

/// The user has moved a message here, so its UID is known before the next sync. Until that, another
/// program deletes it.
#[tokio::test]
async fn message_that_was_moved_here_and_deleted_elsewhere_disappears() {
    for capabilities in ["IMAP4rev1", CONDSTORE] {
        let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=25))]).await;
        fixture.server.set_capabilities(capabilities);
        fixture.run().await.unwrap();
        let move_back = "UPDATE placements SET uid = 26 WHERE uid = 3";
        let moved = fixture
            .store
            .write(move |tx| Ok(tx.execute(move_back, [])?));
        assert_eq!(moved.await.unwrap(), 1);
        fixture.change("INBOX", |inbox| {
            inbox.mails.remove(&3);
            inbox.uid_next = Some(27);
        });
        fixture.run().await.unwrap();
        fixture.assert_complete().await;

        // What arrives later is still new.
        fixture.folders.add("INBOX", Mail::new(27));
        fixture.run().await.unwrap();
        fixture.assert_complete().await;
        let pending = fixture.store.read(|tx| arrivals::pending(tx, true)).await;
        assert_eq!(pending.unwrap().len(), 1);
    }
}

/// The numbers are the same here, so only the regular comparison can notice it.
#[tokio::test]
async fn regular_comparison_repairs_every_difference() {
    let mut fixture = Fixture::new([("INBOX", FakeFolder::new(1..=25))]).await;
    fixture.run().await.unwrap();
    fixture.change("INBOX", |inbox| {
        inbox.mails.remove(&3);
        inbox.mails.remove(&20);
        inbox.mails.insert(30, Mail::new(30));
        inbox.mails.insert(31, Mail::new(31));
        inbox.uid_next = Some(32);
    });
    fixture.run().await.unwrap();
    fixture.assert_complete().await;

    fixture.change("INBOX", |inbox| {
        inbox.mails.remove(&4);
        inbox.mails.insert(3, Mail::new(3));
    });
    fixture.run().await.unwrap();
    assert!(fixture.uids("INBOX").await.contains(&4), "not noticed yet");
    fixture.sync = fixture.sync.reconcile_interval(Duration::ZERO);
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
}

/// They were there before, even if they look like new mail in every other way.
#[tokio::test]
async fn messages_that_a_comparison_finds_are_not_announced() {
    // With another one gone, the numbers are the same, and only the regular comparison finds it.
    for is_regular in [false, true] {
        let inbox = FakeFolder::new((1..=20).chain(22..=25));
        let mut fixture = Fixture::new([("INBOX", inbox)]).await;
        fixture.run().await.unwrap();
        fixture.change("INBOX", |inbox| {
            inbox.mails.insert(21, Mail::new(21));
            if is_regular {
                inbox.mails.remove(&4);
            }
        });
        if is_regular {
            fixture.run().await.unwrap();
            assert!(!fixture.uids("INBOX").await.contains(&21));
            fixture.sync = fixture.sync.reconcile_interval(Duration::ZERO);
        }
        fixture.run().await.unwrap();
        fixture.assert_complete().await;
        assert!(fixture.uids("INBOX").await.contains(&21));
        let is_pending = fixture.store.read(|tx| arrivals::pending(tx, true));
        assert!(
            is_pending.await.unwrap().is_empty(),
            "regular: {is_regular}"
        );

        // The same kind of message is announced if it arrives.
        fixture.folders.add("INBOX", Mail::new(26));
        fixture.run().await.unwrap();
        let taken = fixture
            .store
            .write(|tx| arrivals::take(tx, true, &HashSet::new()))
            .await
            .unwrap();
        let subjects = taken.into_iter().map(|arrival| arrival.subject.unwrap());
        assert_eq!(subjects.collect::<Vec<_>>(), ["Message 26"]);
    }
}

/// While the history is incomplete, the numbers say nothing about deletions.
#[tokio::test]
async fn messages_deleted_during_the_history_disappear() {
    let fixture = Fixture::new([("INBOX", FakeFolder::new(1..=60))]).await;
    *fixture.folders.fuse.lock().unwrap() = Some(7);
    fixture.run().await.unwrap_err();
    let known = fixture.uids("INBOX").await;
    assert!(known.contains(&55) && !known.contains(&5), "{known:?}");
    fixture.change("INBOX", |inbox| {
        inbox.mails.retain(|uid, _| ![5, 55].contains(uid));
        inbox.set_flags(54, r"\Seen");
    });
    fixture.run().await.unwrap();
    fixture.assert_complete().await;
    assert_eq!(fixture.seen().await, [54]);
}

/// A moved message must keep its row, because its body may already be downloaded.
#[tokio::test]
async fn moved_message_keeps_its_content() {
    let fixture = Fixture::new([
        ("INBOX", FakeFolder::new(1..=3)),
        ("Archive", FakeFolder::new([])),
    ])
    .await;
    fixture.run().await.unwrap();
    let ids = "SELECT id FROM messages ORDER BY id";
    let before = fixture.query::<i64>(ids).await;
    let mail = fixture
        .folders
        .all()
        .get_mut("INBOX")
        .unwrap()
        .mails
        .remove(&2);
    fixture.folders.add("Archive", mail.unwrap());
    fixture.run().await.unwrap();
    assert_eq!(fixture.uids("INBOX").await, [1, 3]);
    assert_eq!(fixture.uids("Archive").await, [1]);
    assert_eq!(fixture.query::<i64>(ids).await, before);
}

#[tokio::test]
async fn folders_deleted_on_the_server_disappear() {
    let folder = |first: u32| {
        let mut folder = FakeFolder::new([]);
        folder.add(Mail::new(first));
        folder.add(Mail::new(first + 1));
        folder
    };
    let fixture = Fixture::new([
        ("INBOX", folder(10)),
        ("Old", folder(20)),
        ("Parent", folder(30)),
    ])
    .await;
    fixture.run().await.unwrap();
    let subjects = "SELECT subject FROM messages ORDER BY subject";
    assert_eq!(fixture.query::<String>(subjects).await.len(), 6);

    // An incomplete list is not a reason to delete anything.
    fixture.server.once(
        "LIST",
        [
            Step::line(r#"* LIST () "/" "Parent""#),
            Step::finish("OK done"),
        ],
    );
    fixture.run().await.unwrap();
    assert_eq!(fixture.query::<String>(subjects).await.len(), 6);

    let renamed = {
        let mut folders = fixture.folders.all();
        // It still has other folders inside.
        folders.get_mut("Parent").unwrap().attributes = r"\Noselect";
        folders.remove("Old").unwrap()
    };
    let ids = "SELECT id FROM messages WHERE subject = 'Message 20'";
    let before = fixture.query::<i64>(ids).await;
    fixture.folders.all().insert("New".to_owned(), renamed);
    fixture.run().await.unwrap();
    let names = "SELECT remote_name FROM folders ORDER BY remote_name";
    let names = fixture.query::<String>(names).await;
    assert_eq!(names, ["INBOX", "New", "Parent"]);
    assert_eq!(
        fixture.query::<String>(subjects).await,
        ["Message 10", "Message 11", "Message 20", "Message 21"]
    );
    assert_eq!(fixture.query::<i64>(ids).await, before, "renamed");
}
