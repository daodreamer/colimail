//! Sync against a real server, in a process that gets killed.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use mail_engine::{
    Accounts, Bodies, Connector, Intervals, OAuthClients, PasswordAccount, Provider, SecretStore,
    Server, SmtpConnector, Status, Statuses, Store, Sync, TlsMode, WallClock, Web, api::Api,
    arrivals::Pace, proxies::NoProxies, secrecy::SecretString,
};
use mail_store::{
    Secret, SecretError, Transaction,
    drafts::{self, Content, Import, Origin, OriginKind, Summary},
    emptying, folder_changes, folders, messages, moves,
    operations::{self, Flag},
    outbox::{self, NewEntry, State},
    read_all, rusqlite,
    sorting::Section,
};
use mail_test_server::{Dovecot, FakeSmtp, Fault, RawClient, SmtpStep};

const DIR_VARIABLE: &str = "COLIMAIL_TEST_SYNC_DIR";

/// Keeps secrets in files, so that another process can use them. Only for tests.
struct FileSecrets(PathBuf);

impl SecretStore for FileSecrets {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        Ok(fs::read(self.0.join(name)).ok().map(Secret::new))
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        fs::write(self.0.join(name), value).map_err(|e| SecretError::Failed(e.to_string()))
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        fs::remove_file(self.0.join(name)).map_err(|e| SecretError::Failed(e.to_string()))
    }
}

struct Engine {
    store: Arc<Store>,
    accounts: Accounts,
    sync: Sync,
}

fn open(dir: &Path, authority: &str) -> Engine {
    let secrets = Arc::new(FileSecrets(dir.to_owned()));
    let store = Arc::new(Store::open(dir, &*secrets).unwrap());
    let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
    let connector = Connector::trusting(authority).unwrap();
    Engine {
        sync: Sync::new(store.clone(), accounts.clone(), connector).batch_size(20),
        store,
        accounts,
    }
}

impl Engine {
    async fn add_account(&self, server: &Dovecot) -> i64 {
        let address = |port| Server {
            host: server.host.clone(),
            port,
            tls: TlsMode::Implicit,
        };
        let email = format!("{}@example.com", server.user);
        let account = PasswordAccount::new(
            Provider::Other,
            &email,
            Some(&server.user),
            None,
            address(server.tls_port),
            address(465),
        );
        let password = SecretString::from(server.password);
        let account = self
            .accounts
            .add_password(account.unwrap(), &password)
            .await;
        account.unwrap().id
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

    /// Changes a flag of messages in the inbox like the user would.
    async fn change(&self, condition: &str, flag: Flag, value: bool) {
        let sql = format!(
            "SELECT message_id FROM placements JOIN folders ON folders.id = folder_id
             WHERE role = 'inbox' AND {condition}"
        );
        let write = self.store.write(move |tx| {
            let mut statement = tx.prepare(&sql)?;
            let ids = statement.query_map([], |row| row.get(0))?;
            let ids = ids.collect::<rusqlite::Result<Vec<_>>>()?;
            operations::set_flag(tx, &ids, flag, value, 0)
        });
        write.await.unwrap();
    }

    /// Moves messages like the user would. The condition is about the inbox unless it has a role.
    async fn relocate(&self, condition: &str, folder: &'static str) {
        let (ids, within) = self.chosen(condition).await;
        let write = self.store.write(move |tx| {
            let id = "SELECT id FROM folders WHERE remote_name = ?1";
            let to = tx.query_row(id, [folder], |row| row.get(0))?;
            moves::move_to(tx, &ids, &within, to, 0)
        });
        assert_eq!(write.await.unwrap().impossible, 0);
    }

    /// Moves the whole inbox. Returns what it takes to undo that.
    async fn move_all(&self, folder: &'static str) -> Vec<moves::Origin> {
        let (ids, within) = self.chosen("TRUE").await;
        let write = self.store.write(move |tx| {
            let id = "SELECT id FROM folders WHERE remote_name = ?1";
            let to = tx.query_row(id, [folder], |row| row.get(0))?;
            moves::move_to(tx, &ids, &within, to, 0)
        });
        write.await.unwrap().origins
    }

    /// How many messages the user sees in a folder.
    async fn shown(&self, folder: &'static str) -> u32 {
        let read = self.store.read(move |tx| {
            let count = "SELECT message_count FROM folders WHERE remote_name = ?1";
            Ok(tx.query_row(count, [folder], |row| row.get(0))?)
        });
        read.await.unwrap()
    }

    async fn delete(&self, condition: &str) {
        let (ids, within) = self.chosen(condition).await;
        let write = self
            .store
            .write(move |tx| moves::delete(tx, &ids, &within, true, 0));
        assert_eq!(write.await.unwrap().impossible, 0);
    }

    async fn junk(&self, condition: &str, is_junk: bool) {
        let (ids, within) = self.chosen(condition).await;
        let write = self
            .store
            .write(move |tx| moves::junk(tx, &ids, &within, is_junk, 0));
        assert_eq!(write.await.unwrap().impossible, 0);
    }

    /// The only account, and the folder that has this name on the server.
    async fn folder(&self, name: &'static str) -> (i64, i64) {
        let read = self.store.read(move |tx| {
            let query = "SELECT account_id, id FROM folders WHERE remote_name = ?1";
            Ok(tx.query_row(query, [name], |row| Ok((row.get(0)?, row.get(1)?)))?)
        });
        read.await.unwrap()
    }

    async fn create_folder(&self, parent: Option<&'static str>, name: &'static str) {
        let (account, _) = self.folder("INBOX").await;
        let parent = match parent {
            Some(parent) => Some(self.folder(parent).await.1),
            None => None,
        };
        let create =
            move |tx: &Transaction<'_>| folder_changes::create(tx, account, parent, name, 0);
        self.store.write(create).await.unwrap().unwrap();
    }

    async fn rename_folder(&self, folder: &'static str, name: &'static str) {
        let (_, id) = self.folder(folder).await;
        let rename = move |tx: &Transaction<'_>| folder_changes::rename(tx, id, name, 0);
        self.store.write(rename).await.unwrap().unwrap();
    }

    async fn delete_folder(&self, folder: &'static str) {
        let (_, id) = self.folder(folder).await;
        let delete = move |tx: &Transaction<'_>| folder_changes::delete(tx, id, false, 0);
        self.store.write(delete).await.unwrap().unwrap();
    }

    async fn chosen(&self, condition: &str) -> (Vec<i64>, Vec<i64>) {
        let role = if condition.contains("role") {
            "TRUE"
        } else {
            "role = 'inbox'"
        };
        let sql = format!(
            "SELECT message_id, folder_id FROM placements JOIN folders ON folders.id = folder_id
             WHERE {role} AND {condition}"
        );
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(&sql)?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<(i64, i64)>>>()?)
        });
        let rows = read.await.unwrap();
        (
            rows.iter().map(|row| row.0).collect(),
            rows.first().map(|row| row.1).into_iter().collect(),
        )
    }

    /// The UIDs in the inbox that have a flag.
    async fn marked(&self, column: &str) -> Vec<u32> {
        let sql = format!(
            "SELECT uid FROM placements JOIN folders ON folders.id = folder_id
             WHERE role = 'inbox' AND {column} ORDER BY uid"
        );
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(&sql)?;
            let uids = statement.query_map([], |row| row.get(0))?;
            Ok(uids.collect::<rusqlite::Result<_>>()?)
        });
        read.await.unwrap()
    }

    async fn reaches(&self, sql: &'static str, expected: u32) {
        let start = Instant::now();
        while self.count(sql).await != expected {
            assert!(start.elapsed() < Duration::from_secs(30), "{sql}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }
}

fn message(number: u32) -> String {
    format!(
        "From: a@example.com\r\nSubject: Message {number}\r\n\
         Message-ID: <{number}@example.com>\r\n\r\nText\r\n"
    )
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn all_folders_are_synced() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        assert!(engine.sync.run(account).await.unwrap().is_empty());
        assert!(engine.uids("INBOX").await.is_empty());

        let mut other = server.raw_client().await;
        for number in 1..=50 {
            other.append("INBOX", "", &message(number)).await;
            other.append("Sent", r"\Seen", &message(100 + number)).await;
        }
        other.expect_ok("SELECT INBOX").await;
        other
            .expect_ok(r"UID STORE 5:20,44 +FLAGS (\Deleted)")
            .await;
        other.expect_ok("EXPUNGE").await;
        // The same message in another folder.
        other.expect_ok("UID COPY 50 Trash").await;

        assert!(engine.sync.run(account).await.unwrap().is_empty());
        let mut expected: Vec<u32> = (1..=50).collect();
        expected.retain(|uid| !(5..=20).contains(uid) && *uid != 44);
        assert_eq!(engine.uids("INBOX").await, expected);
        assert_eq!(engine.uids("Sent").await.len(), 50);
        assert_eq!(engine.uids("Trash").await.len(), 1);
        assert_eq!(engine.count("SELECT count(*) FROM messages").await, 33 + 50);
        let complete = "SELECT count(*) FROM messages
                        WHERE subject LIKE 'Message %' AND has_attachments = 0";
        assert_eq!(engine.count(complete).await, 33 + 50);
    }
}

/// Everything that another mail program can do to a mailbox, with and without CONDSTORE.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn changes_on_the_server_are_applied() {
    for (server, condstore) in [(Dovecot::full(), true), (Dovecot::limited(), false)] {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Work").await;
        other.expect_ok("CREATE Work/Sub").await;
        other.expect_ok("CREATE Old").await;
        for number in 1..=50 {
            other.append("INBOX", "", &message(number)).await;
        }
        for (folder, number) in [("Work", 60), ("Work/Sub", 61), ("Old", 62)] {
            other.append(folder, "", &message(number)).await;
        }
        assert!(engine.sync.run(account).await.unwrap().is_empty());
        let messages = "SELECT count(*) FROM messages";
        assert_eq!(engine.count(messages).await, 53);
        let counted = "SELECT count(*) FROM folders WHERE highest_modseq IS NOT NULL";
        assert_eq!(engine.count(counted).await > 0, condstore);

        // Flags, of recent and of old messages.
        let seen = "SELECT coalesce(sum(uid), 0) FROM placements WHERE seen";
        other.expect_ok("SELECT INBOX").await;
        other.expect_ok(r"UID STORE 2,45 +FLAGS (\Seen)").await;
        engine.sync.run(account).await.unwrap();
        if !condstore {
            assert_eq!(engine.count(seen).await, 45, "old messages take longer");
            engine.sync = engine.sync.reconcile_interval(Duration::ZERO);
            engine.sync.run(account).await.unwrap();
            engine.sync = engine.sync.reconcile_interval(Duration::from_hours(6));
        }
        assert_eq!(engine.count(seen).await, 47);
        other.expect_ok(r"UID STORE 45 -FLAGS (\Seen)").await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(engine.count(seen).await, 2);

        // A new message, a deleted one and a moved one, all at once.
        let moved = "SELECT id FROM messages WHERE subject = 'Message 30'";
        let id = engine.count(moved).await;
        other.append("INBOX", "", &message(51)).await;
        other.expect_ok("UID COPY 30 Trash").await;
        other.expect_ok(r"UID STORE 10,30 +FLAGS (\Deleted)").await;
        other.expect_ok("EXPUNGE").await;
        engine.sync.run(account).await.unwrap();
        let expected: Vec<u32> = (1..=51).filter(|uid| ![10, 30].contains(uid)).collect();
        assert_eq!(engine.uids("INBOX").await, expected);
        assert_eq!(engine.uids("Trash").await, [1]);
        assert_eq!(engine.count(moved).await, id);
        assert_eq!(engine.count(messages).await, 53);

        // Folders that are gone, one of them with another folder inside.
        other.expect_ok("DELETE Old").await;
        other.expect_ok("DELETE Work").await;
        engine.sync.run(account).await.unwrap();
        assert!(engine.uids("Old").await.is_empty());
        assert!(engine.uids("Work").await.is_empty());
        assert_eq!(engine.uids("Work/Sub").await, [1]);
        assert_eq!(engine.count(messages).await, 51);

        // A folder with the same name and the same UIDs, but other messages.
        let validity = "SELECT uidvalidity FROM folders WHERE remote_name = 'Work/Sub'";
        let before = engine.count(validity).await;
        other.expect_ok("DELETE Work/Sub").await;
        // Dovecot takes the time in seconds for the new number.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        other.expect_ok("CREATE Work/Sub").await;
        other.append("Work/Sub", "", &message(70)).await;
        engine.sync.run(account).await.unwrap();
        assert_ne!(engine.count(validity).await, before);
        assert_eq!(engine.uids("Work/Sub").await, [1]);
        let subjects = "SELECT count(*) FROM messages
                        WHERE subject IN ('Message 61', 'Message 70')";
        assert_eq!(engine.count(subjects).await, 1);

        // A mailbox that becomes empty.
        other.expect_ok(r"UID STORE 1:* +FLAGS (\Deleted)").await;
        other.expect_ok("EXPUNGE").await;
        engine.sync.run(account).await.unwrap();
        assert!(engine.uids("INBOX").await.is_empty());
        assert_eq!(engine.count(messages).await, 2);
    }
}

/// The whole way from another mail program to the database, with IDLE and without it.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn running_engine_follows_the_server() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let mut other = server.raw_client().await;
        other.append("INBOX", "", &message(1)).await;
        let account = engine.add_account(&server).await;
        let running = mail_engine::Engine::start(
            engine.accounts.clone(),
            engine.sync.clone(),
            Bodies::new(engine.store.clone()),
            Intervals {
                // Only used without IDLE.
                poll: Duration::from_millis(500),
                ..Intervals::default()
            },
        );
        let mut statuses = running.statuses();
        let is_done = |all: &Statuses| all.get(&account) == Some(&Status::UpToDate);
        let limit = Duration::from_secs(30);
        let done = tokio::time::timeout(limit, statuses.wait_for(is_done)).await;
        done.unwrap().unwrap();

        other.expect_ok("SELECT INBOX").await;
        for number in 2..=4 {
            other.append("INBOX", "", &message(number)).await;
            engine
                .reaches("SELECT count(*) FROM placements", number)
                .await;
        }
        other.expect_ok(r"UID STORE 2 +FLAGS (\Seen)").await;
        engine
            .reaches("SELECT count(*) FROM placements WHERE seen", 1)
            .await;
        other.expect_ok(r"UID STORE 3 +FLAGS (\Deleted)").await;
        other.expect_ok("EXPUNGE").await;
        engine.reaches("SELECT count(*) FROM placements", 3).await;
        assert_eq!(engine.uids("INBOX").await, [1, 2, 4]);
        running.stop().await;
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn large_messages_are_downloaded_completely() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let line = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcXJzdHV2\r\n";
        let large = format!(
            "Subject: Large\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=b\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nSee the file.\r\n\
             --b\r\nContent-Type: application/zip; name=big.zip\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}--b--\r\n",
            line.repeat(150_000)
        );
        server.raw_client().await.append("INBOX", "", &large).await;
        let account = engine.add_account(&server).await;
        let bodies = Bodies::new(engine.store.clone());
        let running = mail_engine::Engine::start(
            engine.accounts.clone(),
            engine.sync.clone(),
            bodies.clone(),
            Intervals::default(),
        );
        engine.reaches("SELECT count(*) FROM placements", 1).await;
        let id = i64::from(engine.count("SELECT id FROM messages").await);
        running.download(id).await.unwrap();
        let body = bodies.open(id).await.unwrap().unwrap();
        assert_eq!(body.text.trim(), "See the file.");
        let file = bodies.attachment(body.attachments[0].id).await.unwrap();
        assert_eq!(file.unwrap().data.len(), 150_000 * 48);
        running.stop().await;

        // It must still be unread.
        let mut other = server.raw_client().await;
        other.expect_ok("SELECT INBOX").await;
        let flags = other.expect_ok("UID FETCH 1 (FLAGS)").await;
        assert!(!flags.join("").contains("Seen"), "{flags:?}");
        assert!(engine.accounts.get(account).await.is_ok());
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn everything_is_downloaded_ahead_and_stays_unread() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Archive").await;
        for number in 1..=20 {
            let folder = if number % 2 == 0 { "INBOX" } else { "Archive" };
            other.append(folder, "", &message(number)).await;
        }
        engine.add_account(&server).await;
        let running = mail_engine::Engine::start(
            engine.accounts.clone(),
            engine.sync.clone(),
            Bodies::new(engine.store.clone()),
            Intervals::default(),
        );
        let downloaded = "SELECT count(*) FROM messages WHERE body_state = 'downloaded'";
        engine.reaches(downloaded, 20).await;
        running.stop().await;
        for folder in ["INBOX", "Archive"] {
            other.expect_ok(&format!("SELECT {folder}")).await;
            let seen = other.expect_ok("UID SEARCH SEEN").await.join("");
            assert!(!seen.contains(|c: char| c.is_ascii_digit()), "{seen}");
        }
    }
}

/// Changes from a time without a connection, while another mail program changes the same mailbox.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn local_changes_reach_the_server() {
    for (server, condstore) in [(Dovecot::full(), true), (Dovecot::limited(), false)] {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = open(dir.path(), &server.authority);
        if !condstore {
            // Otherwise the flags that others set on old messages take longer.
            engine.sync = engine.sync.reconcile_interval(Duration::ZERO);
        }
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        for number in 1..=50 {
            let flags = if number > 40 { r"\Seen" } else { "" };
            other.append("INBOX", flags, &message(number)).await;
        }
        other.expect_ok("SELECT INBOX").await;
        other.expect_ok("UID COPY 7 Trash").await;
        engine.sync.run(account).await.unwrap();

        engine.change("uid <= 30", Flag::Seen, true).await;
        engine.change("uid > 45", Flag::Seen, false).await;
        engine.change("uid = 7", Flag::Flagged, true).await;
        other.expect_ok(r"UID STORE 7,35 +FLAGS (\Answered)").await;
        other.expect_ok(r"UID STORE 20 +FLAGS (\Deleted)").await;
        other.expect_ok("EXPUNGE").await;
        engine.sync.run(account).await.unwrap();

        // Until then, this session does not see what others have done.
        other.expect_ok("SELECT INBOX").await;
        let seen: Vec<_> = (1..=30).chain(41..=45).filter(|uid| *uid != 20).collect();
        for (search, column, expected) in [
            ("SEEN", "seen", seen),
            ("FLAGGED", "flagged", vec![7]),
            ("ANSWERED", "answered", vec![7, 35]),
        ] {
            assert_eq!(found(&mut other, search).await, expected, "{search}");
            assert_eq!(engine.marked(column).await, expected, "{column}");
        }
        other.expect_ok("SELECT Trash").await;
        assert_eq!(found(&mut other, "FLAGGED SEEN").await, [1], "the copy");
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    }
}

/// Moves, archives and deletes with the extensions and without, next to another mail program.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn messages_are_moved_and_deleted() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Archive").await;
        other.expect_ok("CREATE \"&Zy1lhw- 'x'\"").await; // "Text" in Japanese, and `'x'`
        for number in 1..=50 {
            other.append("INBOX", "", &message(number)).await;
        }
        engine.sync.run(account).await.unwrap();

        engine.relocate("uid <= 25", "&Zy1lhw- 'x'").await;
        engine.change("uid = 30", Flag::Flagged, true).await;
        engine.relocate("uid BETWEEN 30 AND 34", "Archive").await;
        engine.delete("uid BETWEEN 40 AND 44").await;
        other.expect_ok("SELECT INBOX").await;
        other.expect_ok(r"UID STORE 31,50 +FLAGS (\Deleted)").await;
        engine.sync.run(account).await.unwrap();

        let mut inbox: Vec<u32> = (26..=50).collect();
        inbox.retain(|uid| !(30..=34).contains(uid) && !(40..=44).contains(uid));
        for (folder, count, flagged) in [("INBOX", 15, 0), ("Archive", 5, 1), ("Trash", 5, 0)] {
            other.expect_ok(&format!("SELECT {folder}")).await;
            assert_eq!(found(&mut other, "ALL").await.len(), count, "{folder}");
            assert_eq!(found(&mut other, "FLAGGED").await.len(), flagged);
            assert_eq!(engine.uids(folder).await, found(&mut other, "ALL").await);
        }
        assert_eq!(engine.uids("INBOX").await, inbox);
        assert_eq!(engine.uids("&Zy1lhw- 'x'").await.len(), 25);
        other.expect_ok("SELECT INBOX").await;
        assert_eq!(found(&mut other, "DELETED").await, [50], "of somebody else");

        engine.delete("role = 'trash'").await;
        engine.sync.run(account).await.unwrap();
        other.expect_ok("SELECT Trash").await;
        assert!(found(&mut other, "ALL").await.is_empty());
        for sql in [
            "SELECT count(*) FROM operations",
            "SELECT count(*) FROM placements WHERE uid < 0",
        ] {
            assert_eq!(engine.count(sql).await, 0, "{sql}");
        }
        // The content of the messages stayed, and that of the deleted ones is gone.
        assert_eq!(engine.count("SELECT count(*) FROM messages").await, 45);
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn junk_goes_to_its_folder_and_back() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        for number in 1..=10 {
            other.append("INBOX", "", &message(number)).await;
        }
        engine.sync.run(account).await.unwrap();
        engine.junk("uid <= 6", true).await;
        engine.sync.run(account).await.unwrap();
        engine.junk("role = 'junk' AND uid <= 2", false).await;
        engine.sync.run(account).await.unwrap();
        for (folder, count) in [("INBOX", 6), ("Junk", 4)] {
            other.expect_ok(&format!("SELECT {folder}")).await;
            let uids = found(&mut other, "ALL").await;
            assert_eq!(uids.len(), count, "{folder}");
            assert_eq!(engine.uids(folder).await, uids);
        }
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    }
}

/// Every message is moved exactly once, although the application is killed again and again.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_moves_continue_where_they_stopped() {
    const MESSAGES: u32 = 400;

    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Work").await;
        for number in 1..=MESSAGES {
            other.append("INBOX", "", &message(number)).await;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        engine.sync.run(account).await.unwrap();
        engine.relocate("TRUE", "Work").await;

        let left = "SELECT count(*) FROM departures";
        let mut waiting = engine.count(left).await;
        let mut kills = 0;
        let start = Instant::now();
        while waiting > 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "stuck");
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "sync_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            // As soon as it has moved a little, and then at any moment.
            while child.try_wait().unwrap().is_none() {
                if engine.count(left).await + 20 < waiting {
                    tokio::time::sleep(Duration::from_millis(kills % 7)).await;
                    child.kill().unwrap();
                    child.wait().unwrap();
                    kills += 1;
                    break;
                }
            }
            waiting = engine.count(left).await;
        }
        assert!(kills >= 3, "killed {kills} times");
        engine.sync.run(account).await.unwrap();
        engine.sync.run(account).await.unwrap();
        other.expect_ok("SELECT INBOX").await;
        assert!(found(&mut other, "ALL").await.is_empty());
        other.expect_ok("SELECT Work").await;
        let uids = found(&mut other, "ALL").await;
        assert_eq!(uids.len(), MESSAGES as usize, "nothing twice");
        assert_eq!(engine.uids("Work").await, uids);
        let subjects = "SELECT count(DISTINCT subject) FROM messages";
        assert_eq!(engine.count(subjects).await, MESSAGES);
        assert_eq!(
            engine.count("SELECT count(*) FROM messages").await,
            MESSAGES
        );
    }
}

/// The user undoes a large move while it is on its way, and the application is killed again and
/// again.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_undoing_continues_where_it_stopped() {
    const MESSAGES: u32 = 300;

    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Work").await;
        for number in 1..=MESSAGES {
            other.append("INBOX", "", &message(number)).await;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        engine.sync.run(account).await.unwrap();
        let origins = engine.move_all("Work").await;

        let left = "SELECT count(*) FROM departures";
        let mut waiting = engine.count(left).await;
        let mut origins = Some(origins);
        let mut kills = 0;
        let start = Instant::now();
        while waiting > 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "stuck");
            if waiting <= MESSAGES - 60
                && let Some(origins) = origins.take()
            {
                let undo = move |tx: &Transaction<'_>| moves::undo(tx, &origins, 0);
                let undone = engine.store.write(undo).await.unwrap();
                assert_eq!((undone.messages.len(), undone.left), (300, 0));
                assert_eq!(engine.shown("INBOX").await, MESSAGES);
                waiting = engine.count(left).await;
                continue;
            }
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "sync_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            while child.try_wait().unwrap().is_none() {
                if engine.count(left).await + 20 < waiting {
                    tokio::time::sleep(Duration::from_millis(kills % 7)).await;
                    child.kill().unwrap();
                    child.wait().unwrap();
                    kills += 1;
                    break;
                }
            }
            waiting = engine.count(left).await;
        }
        assert!(origins.is_none() && kills >= 3, "killed {kills} times");
        engine.sync.run(account).await.unwrap();
        engine.sync.run(account).await.unwrap();
        other.expect_ok("SELECT Work").await;
        assert!(found(&mut other, "ALL").await.is_empty());
        other.expect_ok("SELECT INBOX").await;
        let uids = found(&mut other, "ALL").await;
        assert_eq!(uids.len(), MESSAGES as usize, "nothing twice");
        assert_eq!(engine.uids("INBOX").await, uids);
        let subjects = "SELECT count(DISTINCT subject) FROM messages";
        assert_eq!(engine.count(subjects).await, MESSAGES);
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    }
}

/// The names that a server lists, sorted.
async fn listed(client: &mut RawClient) -> Vec<String> {
    let lines = client.expect_ok(r#"LIST "" "*""#).await;
    let name = |line: &String| {
        let (_, name) = line.split_once(") ").unwrap();
        let (_, name) = name.split_once(' ').unwrap();
        name.trim_matches('"').to_owned()
    };
    let mut names: Vec<_> = lines.iter().map(name).collect();
    names.sort();
    names
}

/// Creates, renames and deletes folders with the extensions and without, next to another mail
/// program.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn folders_are_created_renamed_and_deleted() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        let usual = listed(&mut other).await;
        let with = |names: &[&str]| {
            let mut all = usual.clone();
            all.extend(names.iter().map(|&name| name.to_owned()));
            all.sort();
            all
        };
        for name in ["Work", "Work/A", "Work/A/B"] {
            other.expect_ok(&format!("CREATE {name}")).await;
        }
        for number in 1..=50 {
            other.append("INBOX", "", &message(number)).await;
            other.append("Work/A", "", &message(100 + number)).await;
        }
        engine.sync.run(account).await.unwrap();

        // "Japanese" in Japanese, and quotes
        let name = "日本語 \"x\" & 'y'";
        engine.create_folder(Some("Work"), name).await;
        let remote = r#"Office/&ZeVnLIqe- \"x\" &- 'y'"#;
        engine.rename_folder("Work", "Office").await;
        engine.rename_folder("Work/A", "C").await;
        engine.sync.run(account).await.unwrap();
        let expected = with(&["Office", "Office/C", "Office/C/B", remote]);
        assert_eq!(listed(&mut other).await, expected);
        // The messages did not have to be fetched again.
        assert_eq!(engine.uids("Office/C").await.len(), 50);
        assert_eq!(engine.count("SELECT max(id) FROM messages").await, 100);

        engine.relocate("uid <= 25", "Office").await;
        engine.create_folder(Some("Office"), "Work").await;
        engine.sync.run(account).await.unwrap();
        other.expect_ok("SELECT Office").await;
        assert_eq!(found(&mut other, "ALL").await.len(), 25);
        let mut subscribed = other.expect_ok(r#"LSUB "" "Office*""#).await;
        subscribed.retain(|line| !line.contains("Noselect"));
        assert_eq!(subscribed.len(), 5, "{subscribed:?}");
        assert!(other.expect_ok(r#"LSUB "" "Work*""#).await.is_empty());

        // This one arrives just before the folder is deleted.
        other.append("Office/C", "", &message(200)).await;
        engine.delete_folder("Office").await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(listed(&mut other).await, usual);
        engine.sync.run(account).await.unwrap();
        other.expect_ok("SELECT Trash").await;
        let trash = found(&mut other, "ALL").await;
        assert_eq!(trash.len(), 25 + 50 + 1);
        assert_eq!(engine.uids("Trash").await, trash);
        assert_eq!(engine.count("SELECT count(*) FROM messages").await, 101);
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);

        // The server refuses what somebody else has already done, but it is done.
        engine.create_folder(None, "Same").await;
        other.expect_ok("CREATE Same").await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
        engine.delete_folder("Same").await;
        other.expect_ok("DELETE Same").await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    }
}

/// Something that changes if a placement is fetched again or gets another UID.
const PLACEMENTS: &str = "SELECT sum(id * uid % 1000003) % 1000003 FROM placements";

impl Engine {
    /// The names here are those that the user sees, with `/` between the levels.
    async fn organize(&self, server: &Dovecot, commands: &[(&str, &str)]) {
        for &(from, to) in commands {
            let (from, to) = (server.name_of(from), server.name_of(to));
            let delimiter = server.delimiter;
            let change = move |tx: &Transaction<'_>| {
                let account = tx.query_row("SELECT id FROM accounts", [], |row| row.get(0))?;
                let shown = folder_changes::shown(tx, account)?;
                let find = |name: &str| {
                    let found = shown.iter().find(|s| s.levels.join(delimiter) == name);
                    found.map(|item| item.folder.id)
                };
                let (above, name) = to.rsplit_once(delimiter).unwrap_or(("", &to));
                let folder = find(&from).unwrap();
                // At the top, even if that is in the inbox.
                let parent = find(above).filter(|_| above != "INBOX");
                folder_changes::relocate(tx, folder, parent, 0)?.unwrap();
                folder_changes::rename(tx, folder, name, 0)
            };
            self.store.write(change).await.unwrap().unwrap();
        }
    }

    /// The names that the user sees.
    async fn names(&self) -> Vec<String> {
        let read = self.store.read(|tx| {
            let account = tx.query_row("SELECT id FROM accounts", [], |row| row.get(0))?;
            folder_changes::shown(tx, account)
        });
        let shown = read.await.unwrap();
        let name = |item: &folder_changes::Shown| {
            let delimiter = item.folder.delimiter.as_deref().unwrap();
            item.levels.join(delimiter)
        };
        let mut names: Vec<_> = shown.iter().map(name).collect();
        names.sort();
        names
    }
}

/// Puts folders into others, with thousands of messages that are not fetched again.
async fn folders_are_moved(server: Dovecot) {
    let dir = tempfile::tempdir().unwrap();
    let engine = open(dir.path(), &server.authority);
    let account = engine.add_account(&server).await;
    let mut other = server.raw_client().await;
    let usual = listed(&mut other).await;
    let with = |paths: &[&str]| {
        let mut all = usual.clone();
        all.extend(paths.iter().map(|path| server.name_of(path)));
        all.sort();
        all
    };
    // "Ü" in the way of IMAP.
    for path in ["Work", "Work/A", "Work/A/&ANw-", "Other", "B"] {
        other
            .expect_ok(&format!("CREATE {}", server.name_of(path)))
            .await;
    }
    for (path, first) in [("Work", 1), ("Work/A", 201), ("Work/A/&ANw-", 401)] {
        let name = server.name_of(path);
        for number in first..first + 125 {
            other.append(&name, "", &message(number)).await;
        }
        other.expect_ok(&format!("SELECT {name}")).await;
        for _ in 0..3 {
            other.expect_ok(&format!("COPY 1:* {name}")).await;
            other.expect_ok("NOOP").await;
        }
    }
    engine.sync.run(account).await.unwrap();
    assert_eq!(engine.count("SELECT count(*) FROM placements").await, 3000);
    let before = engine.count(PLACEMENTS).await;

    // Into another one, and further down into that, with a new name. What was in between goes to
    // the top.
    engine
        .organize(
            &server,
            &[
                ("Work/A", "Other/A"),
                ("Work", "Other/A/日本"),
                ("Other/A/Ü", "Ü"),
                ("B", "Ü/B"),
            ],
        )
        .await;
    let expected = with(&["Other", "Other/A", "Other/A/日本", "Ü", "Ü/B"]);
    assert_eq!(engine.names().await, expected);
    engine.sync.run(account).await.unwrap();
    assert_eq!(engine.names().await, expected);
    let remote = with(&["Other", "Other/A", "Other/A/&ZeVnLA-", "&ANw-", "&ANw-/B"]);
    assert_eq!(listed(&mut other).await, remote);
    assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    for path in ["Other/A", "Other/A/&ZeVnLA-", "&ANw-"] {
        let name = server.name_of(path);
        other.expect_ok(&format!("SELECT {name}")).await;
        assert_eq!(found(&mut other, "ALL").await.len(), 1000, "{path}");
    }
    let subscribed = other.expect_ok(r#"LSUB "" "*""#).await;
    let has = |path: &str| {
        let ends = [
            format!(" {}", server.name_of(path)),
            format!("\"{}\"", server.name_of(path)),
        ];
        subscribed
            .iter()
            .any(|line| ends.iter().any(|end| line.ends_with(end)))
    };
    for path in ["Other/A", "Other/A/&ZeVnLA-", "&ANw-", "&ANw-/B"] {
        assert!(has(path), "{path}: {subscribed:?}");
    }
    for path in ["Work", "Work/A", "Work/A/&ANw-", "B"] {
        assert!(!has(path), "{path}: {subscribed:?}");
    }
    // Looking at everything again finds nothing new.
    engine.sync.run(account).await.unwrap();
    assert_eq!(engine.count(PLACEMENTS).await, before);

    // Somebody else has renamed the folder, or its place.
    engine.organize(&server, &[("Ü/B", "B")]).await;
    engine
        .organize(&server, &[("Other/A/日本", "Ü/日本")])
        .await;
    for (from, to) in [("&ANw-", "Else"), ("Other", "Else/Other")] {
        let (from, to) = (server.name_of(from), server.name_of(to));
        other.expect_ok(&format!("RENAME {from} {to}")).await;
    }
    engine.sync.run(account).await.unwrap();
    let expected = with(&["B", "Else", "Else/日本", "Else/Other", "Else/Other/A"]);
    assert_eq!(engine.names().await, expected);
    assert_eq!(engine.count(PLACEMENTS).await, before);

    // Both are put into each other at the same time. The server has the last word.
    engine.organize(&server, &[("Else/Other/A", "B/A")]).await;
    let (from, to) = (server.name_of("B"), server.name_of("Else/Other/A/B"));
    other.expect_ok(&format!("RENAME {from} {to}")).await;
    engine.sync.run(account).await.unwrap();
    let expected = with(&[
        "Else",
        "Else/日本",
        "Else/Other",
        "Else/Other/A",
        "Else/Other/A/B",
    ]);
    assert_eq!(engine.names().await, expected);
    assert_eq!(engine.count(PLACEMENTS).await, before);
    let failures = engine.store.read(folder_changes::failures).await.unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].error.as_deref(), Some("folder_unavailable"));
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn folders_are_moved_with_all_extensions() {
    folders_are_moved(Dovecot::full()).await;
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn folders_are_moved_without_extensions() {
    folders_are_moved(Dovecot::limited()).await;
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn folders_are_moved_in_the_inbox() {
    folders_are_moved(Dovecot::inside()).await;
}

/// Many folders are moved although the application is killed again and again.
async fn killed_moves_of_folders_continue(server: Dovecot) {
    const FOLDERS: usize = 20;

    let mut other = server.raw_client().await;
    let usual = listed(&mut other).await;
    for number in 0..FOLDERS {
        for path in [format!("F{number}"), format!("F{number}/S{number}")] {
            let name = server.name_of(&path);
            other.expect_ok(&format!("CREATE {name}")).await;
            let number = u32::try_from(number).unwrap();
            other.append(&name, "", &message(number)).await;
        }
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
    let engine = open(dir.path(), &server.authority);
    let account = engine.add_account(&server).await;
    engine.sync.run(account).await.unwrap();
    let before = engine.count(PLACEMENTS).await;
    let mut expected = usual;
    for number in 0..FOLDERS {
        // All of them end up in the last one, next to each other, and the inner ones at the top.
        let last = format!("F{}", FOLDERS - 1);
        let (folder, inner) = (format!("F{number}"), format!("F{number}/S{number}"));
        let top = format!("T{number}");
        engine.organize(&server, &[(&inner, &top)]).await;
        expected.push(server.name_of(&top));
        if folder == last {
            expected.push(server.name_of(&folder));
        } else {
            let to = format!("{last}/G{number}");
            engine.organize(&server, &[(&folder, &to)]).await;
            expected.push(server.name_of(&to));
        }
    }
    expected.sort();
    assert_eq!(engine.names().await, expected);

    let left = "SELECT count(*) FROM operations";
    let mut kills = 0;
    let start = Instant::now();
    loop {
        let waiting = engine.count(left).await;
        if waiting == 0 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "stuck");
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sync_in_a_child_process"])
            .env(DIR_VARIABLE, dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        while child.try_wait().unwrap().is_none() {
            if engine.count(left).await + 3 < waiting {
                tokio::time::sleep(Duration::from_millis(kills % 7)).await;
                child.kill().unwrap();
                child.wait().unwrap();
                kills += 1;
                break;
            }
        }
    }
    assert!(kills >= 3, "killed {kills} times");
    engine.sync.run(account).await.unwrap();
    assert_eq!(engine.names().await, expected);
    assert_eq!(listed(&mut other).await, expected);
    assert_eq!(engine.count(PLACEMENTS).await, before);
    let failures = engine.store.read(folder_changes::failures).await.unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_moves_of_folders_continue_with_all_extensions() {
    killed_moves_of_folders_continue(Dovecot::full()).await;
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_moves_of_folders_continue_in_the_inbox() {
    killed_moves_of_folders_continue(Dovecot::inside()).await;
}

/// Another mail program renames folders while changes wait for them.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn changes_follow_folders_that_were_renamed_elsewhere() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        let usual = listed(&mut other).await;
        for name in ["Work", "Work/A", "Work/Empty", "Else"] {
            other.expect_ok(&format!("CREATE {name}")).await;
        }
        for number in 1..=50 {
            other.append("INBOX", "", &message(number)).await;
            other.append("Work", "", &message(100 + number)).await;
            other.append("Work/A", "", &message(200 + number)).await;
        }
        engine.sync.run(account).await.unwrap();
        let known = engine.count("SELECT max(id) FROM messages").await;

        engine.relocate("uid <= 10", "Work").await;
        engine.relocate("uid BETWEEN 11 AND 20", "Work/A").await;
        engine.relocate("uid BETWEEN 21 AND 30", "Work/Empty").await;
        engine
            .delete("remote_name = 'Work' AND uid BETWEEN 1 AND 5 AND role IS NULL")
            .await;
        engine.create_folder(Some("Work"), "New").await;
        engine.rename_folder("Work/A", "B").await;
        // The outer one is also in another folder, and its name is used again.
        other.expect_ok("RENAME Work/Empty Moved").await;
        other.expect_ok("RENAME Work Else/Old").await;
        other.expect_ok("CREATE Work").await;
        engine.sync.run(account).await.unwrap();
        engine.sync.run(account).await.unwrap();

        let mut expected = usual.clone();
        for name in [
            "Else",
            "Else/Old",
            "Else/Old/B",
            "Else/Old/New",
            "Moved",
            "Work",
        ] {
            expected.push(name.to_owned());
        }
        expected.sort();
        assert_eq!(listed(&mut other).await, expected);
        for (folder, count) in [
            ("INBOX", 20),
            ("Else/Old", 55),
            ("Else/Old/B", 60),
            ("Moved", 10),
            ("Trash", 5),
            ("Work", 0),
        ] {
            other.expect_ok(&format!("SELECT {folder}")).await;
            let uids = found(&mut other, "ALL").await;
            assert_eq!(uids.len(), count, "{folder}");
            assert_eq!(engine.uids(folder).await, uids, "{folder}");
        }
        assert_eq!(engine.count("SELECT max(id) FROM messages").await, known);
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    }
}

/// A folder is deleted without losing or duplicating a message, although the application is killed
/// again and again.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_deletion_of_a_folder_continues_where_it_stopped() {
    const MESSAGES: u32 = 400;

    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Work").await;
        for number in 1..=MESSAGES {
            other.append("Work", "", &message(number)).await;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        engine.sync.run(account).await.unwrap();
        engine.rename_folder("Work", "Old").await;
        engine.delete_folder("Work").await;

        let left = "SELECT count(*) FROM placements JOIN folders f ON f.id = folder_id
                    WHERE role IS NULL";
        let mut kills = 0;
        let start = Instant::now();
        while engine.count("SELECT count(*) FROM operations").await > 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "stuck");
            let waiting = engine.count(left).await;
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "sync_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            while child.try_wait().unwrap().is_none() {
                if engine.count(left).await + 20 < waiting {
                    tokio::time::sleep(Duration::from_millis(kills % 7)).await;
                    child.kill().unwrap();
                    child.wait().unwrap();
                    kills += 1;
                    break;
                }
            }
        }
        assert!(kills >= 3, "killed {kills} times");
        engine.sync.run(account).await.unwrap();
        engine.sync.run(account).await.unwrap();
        assert!(!listed(&mut other).await.iter().any(|name| name == "Old"));
        other.expect_ok("SELECT Trash").await;
        let uids = found(&mut other, "ALL").await;
        assert_eq!(uids.len(), MESSAGES as usize, "nothing twice");
        assert_eq!(engine.uids("Trash").await, uids);
        assert_eq!(
            engine.count("SELECT count(*) FROM messages").await,
            MESSAGES
        );
    }
}

impl Engine {
    /// Writes a draft, in the way of the interface but without a window.
    async fn write_draft(&self, account: i64, id: Option<i64>, subject: String) -> i64 {
        let write = self.store.write(move |tx| {
            let id = match id {
                Some(id) => id,
                None => {
                    let message_id = format!("{subject}@example.com");
                    drafts::create(tx, account, &message_id, 0)?.unwrap()
                }
            };
            let content = Content {
                account_id: account,
                body_html: format!("<p>你好 {subject}</p>"),
                subject,
                ..Content::default()
            };
            drafts::save(tx, id, &content, &Summary::default(), 0)?.unwrap();
            drafts::close(tx, id)?;
            Ok(id)
        });
        write.await.unwrap()
    }

    /// The subjects in the folder for drafts of an account, sorted.
    async fn drafts(&self, account: i64) -> Vec<String> {
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(
                "SELECT subject FROM messages m JOIN placements p ON p.message_id = m.id
                 JOIN folders f ON f.id = folder_id
                 WHERE f.account_id = ?1 AND role = 'drafts' ORDER BY subject",
            )?;
            let rows = statement.query_map([account], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        });
        read.await.unwrap()
    }
}

/// The subjects in a folder on the server, sorted.
async fn subjects(client: &mut RawClient, folder: &str) -> Vec<String> {
    client.expect_ok(&format!("SELECT {folder}")).await;
    let fetch = "UID FETCH 1:* (BODY.PEEK[HEADER.FIELDS (SUBJECT)])";
    let Ok(lines) = client.command(fetch).await else {
        return Vec::new();
    };
    let subject = |line: &String| {
        let (_, subject) = line.split_once("Subject: ")?;
        Some(subject.lines().next()?.to_owned())
    };
    let mut subjects: Vec<_> = lines.iter().filter_map(subject).collect();
    subjects.sort();
    subjects
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn drafts_are_kept_on_the_server() {
    for (server, second) in [
        (Dovecot::full(), Dovecot::limited()),
        (Dovecot::limited(), Dovecot::full()),
    ] {
        let mut other = server.raw_client().await;
        let mut other_second = second.raw_client().await;
        other.expect_ok("CREATE Trash").await;
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let account_2 = engine.add_account(&second).await;
        engine.sync.run(account).await.unwrap();
        engine.sync.run(account_2).await.unwrap();

        // The accounts have no folder for drafts yet.
        let id = engine.write_draft(account, None, "one".to_owned()).await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(subjects(&mut other, "Drafts").await, ["one"]);
        let flags = other.expect_ok("UID FETCH 1:* (FLAGS)").await.join("");
        assert!(
            flags.contains(r"\Draft") && flags.contains(r"\Seen"),
            "{flags}"
        );
        engine
            .write_draft(account, Some(id), "two".to_owned())
            .await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(subjects(&mut other, "Drafts").await, ["two"]);
        assert_eq!(engine.drafts(account).await, ["two"]);

        // Another program replaces it while there are changes here, and marks something as deleted.
        other.append("Drafts", r"\Draft", &message(1)).await;
        other
            .append("Drafts", r"\Draft \Deleted", &message(2))
            .await;
        other.expect_ok("SELECT Drafts").await;
        let uid = found(&mut other, "SUBJECT two").await[0];
        other
            .expect_ok(&format!(r"UID STORE {uid} +FLAGS (\Deleted)"))
            .await;
        other.expect_ok(r"UID STORE 1:* -FLAGS (\Seen)").await;
        engine
            .write_draft(account, Some(id), "three".to_owned())
            .await;
        engine.sync.run(account).await.unwrap();
        let expected = ["Message 1", "Message 2", "three"];
        assert_eq!(subjects(&mut other, "Drafts").await, expected);
        assert_eq!(
            found(&mut other, "DELETED").await.len(),
            1,
            "of the other program"
        );
        assert_eq!(engine.drafts(account).await, expected);

        // To another account.
        engine
            .write_draft(account_2, Some(id), "four".to_owned())
            .await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(
            subjects(&mut other, "Drafts").await,
            expected,
            "not before the new one"
        );
        assert_eq!(engine.drafts(account).await, expected[..2]);
        engine.sync.run(account_2).await.unwrap();
        engine.sync.run(account).await.unwrap();
        assert_eq!(subjects(&mut other_second, "Drafts").await, ["four"]);
        assert_eq!(subjects(&mut other, "Drafts").await, expected[..2]);

        // The first change of a draft that somebody else wrote.
        let import = engine.store.write(move |tx| {
            let list = folders::list(tx, account)?;
            let folder = list
                .iter()
                .find(|folder| folder.display_name == "Drafts")
                .unwrap();
            let rows = messages::list(
                tx,
                &[folder.id],
                Section::Everything,
                messages::Rows::Messages,
                0,
                10,
            )?;
            let is_first = |row: &&messages::Listed| row.subject.as_deref() == Some("Message 1");
            let row = rows.iter().find(is_first).unwrap();
            Ok(drafts::import(tx, row.message_id, &Import::default(), 0)?.unwrap())
        });
        let id = import.await.unwrap();
        engine
            .write_draft(account, Some(id), "five".to_owned())
            .await;
        engine.sync.run(account).await.unwrap();
        assert_eq!(subjects(&mut other, "Drafts").await, ["Message 2", "five"]);
        assert_eq!(subjects(&mut other, "Trash").await, ["Message 1"]);
        engine
            .store
            .write(move |tx| drafts::discard(tx, id))
            .await
            .unwrap();
        engine.sync.run(account).await.unwrap();
        assert_eq!(subjects(&mut other, "Drafts").await, ["Message 2"]);
        assert_eq!(
            engine
                .count("SELECT count(*) FROM draft_copies WHERE draft_id IS NULL")
                .await,
            0
        );
    }
}

/// The application is killed again and again while it uploads drafts that keep changing.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_uploads_leave_one_copy_of_each_draft() {
    const DRAFTS: usize = 40;

    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Drafts").await;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        engine.sync.run(account).await.unwrap();
        let mut ids = Vec::new();
        for number in 0..DRAFTS {
            let subject = format!("draft {number:02} version 0");
            ids.push(engine.write_draft(account, None, subject).await);
        }
        let waiting = "SELECT (SELECT count(*) FROM drafts WHERE version > uploaded_version)
            + (SELECT count(*) FROM draft_copies WHERE uid IS NOT NULL)";
        let mut kills = 0;
        for round in 1..=30_u64 {
            for number in (0..DRAFTS).filter(|n| (*n as u64 + round).is_multiple_of(3)) {
                let subject = format!("draft {number:02} version {round}");
                engine
                    .write_draft(account, Some(ids[number]), subject)
                    .await;
            }
            let before = engine.count(waiting).await;
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "sync_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            while child.try_wait().unwrap().is_none() {
                if engine.count(waiting).await != before {
                    tokio::time::sleep(Duration::from_millis(round * 7 % 40)).await;
                    child.kill().unwrap();
                    child.wait().unwrap();
                    kills += 1;
                    break;
                }
            }
        }
        assert!(kills >= 20, "killed {kills} times");
        // Uploads that were interrupted are repeated after a pause.
        let left = "SELECT (SELECT count(*) FROM drafts WHERE version > uploaded_version)
            + (SELECT count(*) FROM draft_copies c WHERE uid IS NOT NULL AND NOT EXISTS (
                SELECT 1 FROM placements WHERE folder_id = c.folder_id AND uid = c.uid))";
        let start = Instant::now();
        while engine.count(left).await > 0 {
            assert!(start.elapsed() < Duration::from_secs(90), "stuck");
            engine.sync.run(account).await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        engine.sync.run(account).await.unwrap();
        let there = subjects(&mut other, "Drafts").await;
        assert_eq!(there.len(), DRAFTS, "{there:?}");
        assert_eq!(engine.drafts(account).await, there);
        for (number, subject) in there.iter().enumerate() {
            let last = (1..=30)
                .rev()
                .find(|round| (number + round).is_multiple_of(3))
                .unwrap();
            assert_eq!(*subject, format!("draft {number:02} version {last}"));
        }
    }
}

const OLD_DATE: &str = "Date: Thu, 1 Jan 1970 00:00:00 +0000";

/// Writes a reply or a forwarded message, and puts it into the outbox. The second kind has a time,
/// which has just come.
async fn queue(engine: &Engine, account: i64, subject: String, kind: OriginKind, origin: &str) {
    let raw = format!(
        "Subject: {subject}\r\nMessage-ID: <{subject}@example.com>\r\n{OLD_DATE}\r\n\r\n\
         Text\r\n.\r\nend\r\n"
    );
    let blob_key = engine.store.blobs().write(raw.as_bytes()).unwrap();
    let start = Import {
        content: Content {
            account_id: account,
            subject: subject.clone(),
            ..Content::default()
        },
        message_id_header: format!("{subject}@example.com"),
        origin: Some(Origin {
            kind,
            message_id: None,
            message_id_header: Some(origin.to_owned()),
        }),
        ..Import::default()
    };
    let send_at = (kind == OriginKind::Forwarded).then(|| WallClock::default().now());
    let queue = engine.store.write(move |tx| {
        let draft_id = drafts::answer(tx, &start, 0)?.unwrap();
        drafts::save(tx, draft_id, &start.content, &Summary::default(), 0)?;
        let new = NewEntry {
            draft_id,
            version: 1,
            blob_key,
            sender: "me@example.com".to_owned(),
            recipients: vec!["a@example.com".to_owned(), "b@example.com".to_owned()],
            bcc: vec!["b@example.com".to_owned()],
            send_at,
        };
        outbox::add(tx, &new, 0)
    });
    queue.await.unwrap().unwrap();
}

/// The application is killed again and again while it sends.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_sending_never_repeats_a_message() {
    const ROUNDS: usize = 15;

    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut other = server.raw_client().await;
        other.append("INBOX", "", &message(1)).await;
        other.append("INBOX", "", &message(2)).await;
        let smtp = FakeSmtp::start().await;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        fs::write(dir.path().join("smtp.pem"), smtp.authority()).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let port = smtp.address().port();
        let set_port = engine.store.write(move |tx| {
            let update = "UPDATE accounts SET smtp_host = '127.0.0.1', smtp_port = ?1";
            Ok(tx.execute(update, [port])?)
        });
        set_port.await.unwrap();
        engine.sync.run(account).await.unwrap();

        let start_child = || {
            Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "engine_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut expected = Vec::new();
        let mut unknown = 0;
        for round in 0..ROUNDS {
            for part in ["a", "b"] {
                let subject = format!("m{round:02}{part}");
                let (kind, origin) = match part {
                    "a" => (OriginKind::Answered, "1@example.com"),
                    _ => (OriginKind::Forwarded, "2@example.com"),
                };
                queue(&engine, account, subject.clone(), kind, origin).await;
                expected.push(subject);
            }
            let step = [SmtpStep::End, SmtpStep::Data, SmtpStep::Body][round % 3];
            smtp.fail(step, Fault::Delay(Duration::from_millis(60)), 2);
            let before = smtp.commands().len();
            let mut child = start_child();
            while smtp.commands().len() < before + 3 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            tokio::time::sleep(Duration::from_millis(round as u64 * 37 % 200)).await;
            child.kill().unwrap();
            child.wait().unwrap();
            smtp.recover();
            // What was interrupted is not sent again, unless the user says so.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let list = engine.store.read(outbox::list).await.unwrap();
            let sending = list.iter().filter(|entry| entry.state == State::Sending);
            for entry in sending {
                unknown += 1;
                let accepted = smtp.accepted();
                let text = format!("Subject: {}\r", entry.subject);
                let was_sent = accepted
                    .iter()
                    .any(|mail| String::from_utf8_lossy(&mail.message).contains(&text));
                let id = entry.id;
                let decide = engine.store.write(move |tx| {
                    outbox::recover(tx, account, 0)?;
                    if was_sent {
                        outbox::sent(tx, id, 0)?;
                    } else {
                        outbox::retry(tx, id, 0)?;
                    }
                    Ok(())
                });
                decide.await.unwrap();
            }
        }
        assert!(unknown > 0, "the kills came at the wrong time");
        let mut child = start_child();
        engine
            .reaches(
                "SELECT (SELECT count(*) FROM outbox) + (SELECT count(*) FROM origin_marks)
                     + (SELECT count(*) FROM drafts)",
                0,
            )
            .await;
        child.kill().unwrap();
        child.wait().unwrap();

        let accepted = smtp.accepted();
        let mut sent: Vec<_> = accepted
            .iter()
            .map(|mail| {
                let text = String::from_utf8_lossy(&mail.message).into_owned();
                assert!(text.ends_with("Text\r\n.\r\nend\r\n"), "{text}");
                let has_old_date = text.contains(OLD_DATE);
                assert_eq!(has_old_date, text.contains("a@example.com>"), "{text}");
                text.lines().next().unwrap()["Subject: ".len()..].to_owned()
            })
            .collect();
        sent.sort();
        assert_eq!(sent, expected, "each once");
        assert_eq!(subjects(&mut other, "Sent").await, expected, "one copy");
        let seen = found(&mut other, "SEEN HEADER Bcc b@example.com").await;
        assert_eq!(seen.len(), expected.len());
        other.expect_ok("SELECT INBOX").await;
        assert_eq!(found(&mut other, "ANSWERED").await.len(), 1);
        assert_eq!(found(&mut other, "KEYWORD $Forwarded").await.len(), 1);
    }
}

/// Runs in another process, started by the test above.
#[tokio::test]
#[ignore = "only runs as part of killed_sending_never_repeats_a_message"]
async fn engine_in_a_child_process() {
    let Ok(dir) = env::var(DIR_VARIABLE) else {
        return;
    };
    let dir = Path::new(&dir);
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    let engine = open(dir, &read("authority.pem"));
    let outgoing = SmtpConnector::trusting(&read("smtp.pem")).unwrap();
    let sync = engine.sync.outgoing(outgoing);
    let bodies = Bodies::new(engine.store);
    let _running = mail_engine::Engine::start(engine.accounts, sync, bodies, Intervals::default());
    tokio::time::sleep(Duration::from_mins(1)).await;
}

/// Returns the UIDs of a search in the open folder.
async fn found(client: &mut RawClient, search: &str) -> Vec<u32> {
    let lines = client.expect_ok(&format!("UID SEARCH {search}")).await;
    let result = lines.iter().find_map(|line| line.strip_prefix("* SEARCH"));
    let uids = result.unwrap_or_default().split_whitespace();
    uids.map(|uid| uid.parse().unwrap()).collect()
}

/// Runs in another process, started by the test below.
#[tokio::test]
#[ignore = "only runs as part of killed_sync_continues_where_it_stopped"]
async fn sync_in_a_child_process() {
    let Ok(dir) = env::var(DIR_VARIABLE) else {
        return;
    };
    let dir = Path::new(&dir);
    let authority = fs::read_to_string(dir.join("authority.pem")).unwrap();
    let engine = open(dir, &authority);
    let accounts = engine.accounts.list().await.unwrap();
    engine.sync.run(accounts[0].id).await.unwrap();
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_sync_continues_where_it_stopped() {
    const MESSAGES: u32 = 1500;

    let server = Dovecot::full();
    let mut other = server.raw_client().await;
    for number in 1..=MESSAGES {
        other.append("INBOX", "", &message(number)).await;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
    let engine = open(dir.path(), &server.authority);
    let account = engine.add_account(&server).await;

    let mut kills = 0;
    let mut saved = 0;
    for step in 1.. {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sync_in_a_child_process"])
            .env(DIR_VARIABLE, dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        // Kill it as soon as it has saved a little more than the one before.
        let start = Instant::now();
        let finished = loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break true;
            }
            if engine.uids("INBOX").await.len() >= saved + 100 + step {
                child.kill().unwrap();
                child.wait().unwrap();
                break false;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "no progress");
        };
        let uids = engine.uids("INBOX").await;
        assert!(uids.len() >= saved, "lost messages");
        saved = uids.len();
        let newest: Vec<_> = (MESSAGES - saved as u32 + 1..=MESSAGES).collect();
        assert_eq!(uids, newest, "gaps after {kills} kills");
        if finished {
            break;
        }
        kills += 1;
    }
    assert!(kills >= 3, "killed {kills} times");
    assert_eq!(saved, MESSAGES as usize);
    let messages = "SELECT count(DISTINCT subject) FROM messages";
    assert_eq!(engine.count(messages).await, MESSAGES);
    assert_eq!(
        engine.count("SELECT count(*) FROM messages").await,
        MESSAGES
    );

    // What arrives later is found too.
    other.append("INBOX", "", &message(MESSAGES + 1)).await;
    engine.sync.run(account).await.unwrap();
    assert_eq!(engine.uids("INBOX").await.len(), MESSAGES as usize + 1);
}

/// Every change arrives, in order, although the application is killed again and again meanwhile.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_changes_continue_where_they_stopped() {
    const MESSAGES: u32 = 600;

    let server = Dovecot::full();
    let mut other = server.raw_client().await;
    for number in 1..=MESSAGES {
        other.append("INBOX", "", &message(number)).await;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
    let engine = open(dir.path(), &server.authority);
    let account = engine.add_account(&server).await;
    engine.sync.run(account).await.unwrap();

    engine.change("TRUE", Flag::Seen, true).await;
    engine.change("uid % 2 = 0", Flag::Flagged, true).await;
    let left = "SELECT count(*) FROM operation_targets";
    let mut waiting = engine.count(left).await;
    assert_eq!(waiting, MESSAGES + MESSAGES / 2);
    let mut kills = 0;
    loop {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sync_in_a_child_process"])
            .env(DIR_VARIABLE, dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let finished = loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break true;
            }
            // As soon as it has sent a little.
            if engine.count(left).await + 40 < waiting {
                child.kill().unwrap();
                child.wait().unwrap();
                break false;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "no progress");
        };
        if finished {
            break;
        }
        waiting = engine.count(left).await;
        kills += 1;
        if kills == 2 {
            // Also what was changed back after it was sent, or while it may have been.
            engine.change("uid % 3 = 0", Flag::Seen, false).await;
            waiting = engine.count(left).await;
        }
    }
    assert!(kills >= 3, "killed {kills} times");
    // An attempt that was cut off is repeated after a pause.
    let start = Instant::now();
    while engine.count(left).await > 0 {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "changes are stuck"
        );
        engine.sync.run(account).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let seen: Vec<_> = (1..=MESSAGES).filter(|uid| uid % 3 != 0).collect();
    let flagged: Vec<_> = (1..=MESSAGES).filter(|uid| uid % 2 == 0).collect();
    other.expect_ok("SELECT INBOX").await;
    assert_eq!(found(&mut other, "SEEN").await, seen);
    assert_eq!(found(&mut other, "FLAGGED").await, flagged);
    engine.sync.run(account).await.unwrap();
    assert_eq!(engine.marked("seen").await, seen);
    assert_eq!(engine.marked("flagged").await, flagged);
}

/// With the extensions and without, next to another mail program, and although the application is
/// killed at any point.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_reading_of_everything_continues_where_it_stopped() {
    const MESSAGES: u32 = 2300;
    const UNREAD: &str = "SELECT count(*) FROM placements WHERE seen = 0";
    const LEFT: &str = "SELECT (SELECT count(*) FROM operation_targets)
         + (SELECT count(*) FROM settings WHERE key LIKE 'read_all.%')";

    let run = async |server: Dovecot| {
        let mut other = server.raw_client().await;
        for number in 1..=MESSAGES {
            // Gaps, so that not all of them can be one range.
            let flags = if number % 7 == 0 { r"\Seen" } else { "" };
            other.append("INBOX", flags, &message(number)).await;
        }
        other.expect_ok("SELECT INBOX").await;
        other.expect_ok("UID COPY 5:6 Trash").await;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        fs::write(dir.path().join("smtp.pem"), &server.authority).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        engine.sync.run(account).await.unwrap();

        let (_, inbox) = engine.folder("INBOX").await;
        let ask = move |tx: &Transaction<'_>| read_all::unread(tx, &[inbox], Section::Everything);
        let asked = engine.store.read(ask).await.unwrap();
        assert_eq!(asked.count, MESSAGES - MESSAGES / 7);
        // Too late for the question.
        other.append("INBOX", "", &message(MESSAGES + 1)).await;
        engine.sync.run(account).await.unwrap();
        let plan = move |tx: &Transaction<'_>| read_all::plan(tx, &asked.messages);
        engine.store.write(plan).await.unwrap();

        let mut kills = 0;
        let mut left = engine.count(LEFT).await;
        while left > 0 {
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "engine_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            // As soon as it has marked some, or sent some of them.
            let (start, unread) = (Instant::now(), engine.count(UNREAD).await);
            loop {
                let is_marking = engine.count(UNREAD).await < unread;
                let now = engine.count(LEFT).await;
                if is_marking || now == 0 || now + 300 < left {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "no progress");
            }
            child.kill().unwrap();
            child.wait().unwrap();
            kills += 1;
            left = engine.count(LEFT).await;
        }
        assert!(kills >= 3, "killed {kills} times");

        other.expect_ok("SELECT INBOX").await;
        assert_eq!(found(&mut other, "UNSEEN").await, [MESSAGES + 1]);
        engine.sync.run(account).await.unwrap();
        // The copies in the trash are the same messages here, so they are read as well.
        assert_eq!(engine.count(UNREAD).await, 1);
        other.expect_ok("SELECT Trash").await;
        assert_eq!(found(&mut other, "UNSEEN").await, [0; 0]);
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    };
    tokio::join!(run(Dovecot::full()), run(Dovecot::limited()));
}

/// With the extensions and without, next to another mail program, and although the application is
/// killed at any point.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn killed_emptying_continues_where_it_stopped() {
    const MESSAGES: u32 = 1600;
    const LEFT: &str = "SELECT (SELECT count(*) FROM departures)
         + (SELECT count(*) FROM settings WHERE key LIKE 'empty.%') * 500";

    let run = async |server: Dovecot| {
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE Work").await;
        other.expect_ok("CREATE Trash/Inside").await;
        for number in 1..=MESSAGES {
            other.append("Junk", "", &message(number)).await;
        }
        other.append("Trash/Inside", "", &message(1)).await;
        other.append("Trash", "", &message(9001)).await;
        other.expect_ok("SELECT Junk").await;
        other.expect_ok("UID COPY 5:9 Work").await;
        other.expect_ok("UID COPY 5:9 Trash").await;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("authority.pem"), &server.authority).unwrap();
        fs::write(dir.path().join("smtp.pem"), &server.authority).unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        engine.sync.run(account).await.unwrap();

        let (_, junk) = engine.folder("Junk").await;
        let ask = move |tx: &Transaction<'_>| emptying::contents(tx, junk);
        let asked = engine.store.read(ask).await.unwrap().unwrap();
        assert_eq!(asked.placements.len(), MESSAGES as usize);
        assert!(!asked.has_older);
        // Too late for the question. Another program has marked the first one.
        other
            .append("Junk", r"\Deleted", &message(MESSAGES + 1))
            .await;
        other.append("Junk", "", &message(MESSAGES + 2)).await;
        // And it saves some of the others.
        other.expect_ok("UID COPY 100:104 Work").await;
        engine.sync.run(account).await.unwrap();
        let plan = move |tx: &Transaction<'_>| emptying::plan(tx, &asked);
        assert!(engine.store.write(plan).await.unwrap());

        let mut kills = 0;
        let mut left = engine.count(LEFT).await;
        while left > 0 {
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", "engine_in_a_child_process"])
                .env(DIR_VARIABLE, dir.path())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let start = Instant::now();
            loop {
                let now = engine.count(LEFT).await;
                if now == 0 || now + 150 < left {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "no progress");
            }
            // At any moment of what follows.
            tokio::time::sleep(Duration::from_millis(kills % 5 * 3)).await;
            child.kill().unwrap();
            child.wait().unwrap();
            kills += 1;
            left = engine.count(LEFT).await;
        }
        assert!(kills >= 3, "killed {kills} times");

        engine.sync.run(account).await.unwrap();
        other.expect_ok("SELECT Junk").await;
        let rest = [MESSAGES + 1, MESSAGES + 2];
        assert_eq!(found(&mut other, "ALL").await, rest);
        // If the process ends in the middle, only the mark can be lost.
        assert!(
            found(&mut other, "DELETED")
                .await
                .iter()
                .all(|uid| *uid == rest[0])
        );
        for (folder, count) in [("Work", 10), ("Trash", 6), ("Trash/Inside", 1)] {
            other.expect_ok(&format!("SELECT {folder}")).await;
            assert_eq!(found(&mut other, "ALL").await.len(), count, "{folder}");
            assert_eq!(engine.uids(folder).await.len(), count, "{folder}");
        }
        assert_eq!(engine.uids("Junk").await, rest);
        assert_eq!(engine.count("SELECT count(*) FROM operations").await, 0);
    };
    tokio::join!(run(Dovecot::full()), run(Dovecot::limited()));
}

/// Bulk mail is recognized by each of its headers, and advertising is not announced.
#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn promotions_are_kept_apart() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let dir = tempfile::tempdir().unwrap();
        let engine = open(dir.path(), &server.authority);
        let account = engine.add_account(&server).await;
        let mut other = server.raw_client().await;
        for (number, name) in (1..).zip(mail_render::BULK_HEADERS) {
            // Only one of them depends on the value.
            let headers = format!("{name}: bulk\r\n{}", message(number));
            other.append("INBOX", "", &headers).await;
        }
        other.append("INBOX", "", &message(100)).await;
        assert!(engine.sync.run(account).await.unwrap().is_empty());
        let count = u32::try_from(mail_render::BULK_HEADERS.len()).unwrap();
        let bulk = "SELECT count(*) FROM messages WHERE is_bulk = 1";
        assert_eq!(engine.count(bulk).await, count);
        let others = "SELECT count(*) FROM messages WHERE is_bulk = 0";
        assert_eq!(engine.count(others).await, 1);

        let web = Web::new(Arc::new(NoProxies));
        let api = Api::start(
            engine.sync.clone(),
            engine.accounts.clone(),
            engine.store.clone(),
            SmtpConnector::new(),
            web,
            Intervals::default(),
        );
        // The downloads have the inbox open then, as it was before the next messages.
        let missing = "SELECT count(*) FROM messages WHERE body_state <> 'downloaded'";
        engine.reaches(missing, 0).await;
        // The time for a text to come is that of the application.
        let pace = Pace {
            collect: Duration::ZERO,
            gap: Duration::ZERO,
            ..Pace::default()
        };
        let (sender, mut reports) = tokio::sync::mpsc::unbounded_channel();
        let reporter = api.arrivals(pace, move |mails| drop(sender.send(mails)));
        let sale = "Subject: 30% off everything\r\nFrom: shop@example.com\r\n\
            List-Unsubscribe: <mailto:leave@example.com>\r\nMessage-ID: <sale@example.com>\r\n\r\n\
            Save 30% off all shoes. Use code SPRING30. Buy now, only today.\r\n";
        other.append("INBOX", "", sale).await;
        let news = format!("List-Id: <news.example.com>\r\n{}", message(101));
        other.append("INBOX", "", &news).await;
        other.append("INBOX", "", &message(102)).await;
        api.action_sync_now(account);
        let mut subjects = std::collections::BTreeSet::new();
        while subjects.len() < 2 {
            let next = tokio::time::timeout(Duration::from_secs(30), reports.recv()).await;
            for mail in next.unwrap().unwrap() {
                assert!(subjects.insert(mail.subject.unwrap()), "twice");
            }
        }
        assert_eq!(Vec::from_iter(subjects), ["Message 101", "Message 102"]);
        let pending = "SELECT count(*) FROM arrivals WHERE is_announced = 0";
        engine.reaches(pending, 0).await;
        // None was given up because the server did not have it at first.
        engine.reaches(missing, 0).await;
        assert!(reports.try_recv().is_err());
        let view = api.query_promotions().await.unwrap();
        assert_eq!((view.messages, view.unread), (1, 1));
        reporter.abort();
        api.close().await;
    }
}
