//! Account tasks against the fake server, with the failures that happen while an application runs
//! for days.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::{
    mem,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use mail_engine::{
    Accounts, Bodies, Change, Connector, Engine, Error, Failure, Flag, Intervals, OAuthClients,
    PasswordAccount, Provider, Server, Status, Statuses, Store, Sync, TlsMode,
    api::Mailbox,
    folder_changes::{self, FolderFailure},
    search,
    secrecy::SecretString,
    undo::UndoKind,
};
use mail_test_server::{FakeServer, GREETING, RawClient, Step};
use mailbox::{FakeFolder, Folders, Mail};
use support::Fixture as OAuthFixture;
use tempfile::TempDir;
use tokio::{
    sync::Notify,
    task::{JoinSet, yield_now},
    time::{sleep, timeout},
};

/// Only reached if something is broken.
const PATIENCE: Duration = Duration::from_secs(60);
/// Longer than any test. What happens anyway does not depend on this interval.
const NEVER: Duration = Duration::from_hours(1);

/// Nothing happens by itself, and failures are retried quickly.
const QUIET: Intervals = Intervals {
    idle: NEVER,
    poll: NEVER,
    pass: NEVER,
    retry_first: Duration::from_millis(20),
    retry_max: Duration::from_millis(100),
    ahead: NEVER,
    clock: NEVER,
    schedule: NEVER,
};

struct Fixture {
    server: FakeServer,
    folders: Folders,
    store: Arc<Store>,
    accounts: Accounts,
    account: i64,
    sync: Sync,
    _dir: TempDir,
}

fn password_account(server: &FakeServer, email: &str) -> PasswordAccount {
    let address = |port| Server {
        host: "127.0.0.1".to_owned(),
        port,
        tls: TlsMode::Implicit,
    };
    let imap = address(server.address().port());
    PasswordAccount::new(Provider::Other, email, None, None, imap, address(465)).unwrap()
}

/// How many threads of the database read (`READERS` in `store.rs`).
const READERS: usize = 3;

impl Fixture {
    async fn new(inbox: FakeFolder) -> Self {
        Self::with([("INBOX", inbox)]).await
    }

    async fn with<const N: usize>(folders: [(&str, FakeFolder); N]) -> Self {
        let server = FakeServer::start().await;
        let folders = Folders::serve(&server, folders);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(mail_engine::MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
        let account = password_account(&server, "user@example.com");
        let password = SecretString::from("secret");
        let account = accounts.add_password(account, &password).await;
        let connector = Connector::trusting(server.authority()).unwrap();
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

    /// Gives up servers that stop answering soon. On a slow computer, this can also happen to those
    /// that do answer. Otherwise the limit is that of the application.
    fn hurry(&mut self) {
        let connector = Connector::trusting(self.server.authority()).unwrap();
        let connector = connector.answer_timeout(Duration::from_millis(500));
        let sync = Sync::new(self.store.clone(), self.accounts.clone(), connector);
        self.sync = sync.batch_size(10);
    }

    fn start(&self, intervals: Intervals) -> Engine {
        let bodies = Bodies::new(self.store.clone());
        Engine::start(self.accounts.clone(), self.sync.clone(), bodies, intervals)
    }

    /// Lets the server report a change in the first IDLE command after this.
    fn on_idle(&self, steps: impl IntoIterator<Item = Step>) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        let mut all = vec![Step::line("+ idling"), Step::Until(notify.clone())];
        all.extend(steps);
        self.server.once("IDLE", all);
        notify
    }

    async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }

    /// Returns when everything that others have read from the database so far has reached them.
    async fn reads_are_done(&self) {
        // Each thread needs its turn, so none can still be busy with something else.
        let all = Arc::new(Barrier::new(READERS));
        let reads = (0..READERS).map(|_| {
            let all = all.clone();
            let store = self.store.clone();
            async move {
                let wait = move |_: &mail_store::Transaction<'_>| {
                    all.wait();
                    Ok(())
                };
                store.read(wait).await.unwrap();
            }
        });
        let mut reads: JoinSet<()> = reads.collect();
        while let Some(read) = reads.join_next().await {
            read.unwrap();
        }
        yield_now().await;
    }

    async fn messages(&self) -> u32 {
        self.count("SELECT count(*) FROM placements").await
    }

    /// Only gives up if nothing changes for a long time, because many messages take longer.
    async fn has_messages(&self, expected: u32) {
        let mut found = self.messages().await;
        let mut last_change = Instant::now();
        while found != expected {
            if last_change.elapsed() > PATIENCE {
                let commands = self.server.commands();
                panic!("{found} messages instead of {expected}: {commands:#?}");
            }
            sleep(Duration::from_millis(5)).await;
            let now = self.messages().await;
            if mem::replace(&mut found, now) != now {
                last_change = Instant::now();
            }
        }
    }
}

async fn reaches(engine: &Engine, account: i64, expected: Status) {
    let mut statuses = engine.statuses();
    let reached = statuses.wait_for(|all| all.get(&account) == Some(&expected));
    if timeout(PATIENCE, reached).await.is_err() {
        panic!("{:?} instead of {expected:?}", statuses.borrow());
    }
}

const RESTLESS: &str = "restless@example.com";

/// How often others than [`RESTLESS`] have logged in with a password.
fn logins(server: &FakeServer) -> usize {
    let mut commands = server.commands();
    commands.retain(|c| c.starts_with("LOGIN") && !c.contains(RESTLESS));
    commands.len()
}

/// Adds an account that the engine tries to connect again and again as fast as it can. It shows
/// when there was time for another attempt, however busy the computer is. The others get `answer`
/// when they log in.
async fn add_restless(
    server: &FakeServer,
    accounts: &Accounts,
    answer: impl Fn() -> &'static str + Send + std::marker::Sync + 'static,
) {
    server.always_with("LOGIN", move |command| {
        vec![Step::finish(if command.contains(RESTLESS) {
            "NO [UNAVAILABLE] later"
        } else {
            answer()
        })]
    });
    let password = SecretString::from("secret");
    let account = password_account(server, RESTLESS);
    accounts.add_password(account, &password).await.unwrap();
}

/// Waits until the engine could have tried everything several times that it tries again soon.
async fn others_had_time(server: &FakeServer) {
    let attempts = || {
        let commands = server.commands();
        let own = commands.iter().filter(|c| c.contains(RESTLESS));
        own.count()
    };
    let enough = attempts() + 6;
    let reached = async {
        while attempts() < enough {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, reached).await.expect("more attempts");
}

/// Waits for this many more connections, which is how attempts without a network show up.
async fn connects_again(server: &FakeServer, times: usize) {
    let enough = server.connections() + times;
    let reached = async {
        while server.connections() < enough {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, reached).await.expect("more attempts");
}

fn change_reported() -> [Step; 3] {
    [
        Step::line("* 4 EXISTS"),
        Step::Read,
        Step::finish("OK done"),
    ]
}

#[tokio::test]
async fn new_mail_arrives_through_idle_without_new_logins() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let mut notify = fixture.on_idle(change_reported());
    let engine = fixture.start(QUIET);
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    fixture.has_messages(3).await;

    for number in 4..=8 {
        let next = fixture.on_idle(change_reported());
        fixture.folders.add("INBOX", Mail::new(number));
        notify.notify_one();
        fixture.has_messages(number).await;
        notify = next;
    }
    assert_eq!(fixture.server.connections(), 2, "they are reused");
    let lists = |commands: Vec<String>| commands.iter().filter(|c| c.starts_with("LIST")).count();
    assert_eq!(lists(fixture.server.commands()), 1, "only the inbox");
}

/// Also for servers that only claim to support IDLE.
#[tokio::test]
async fn inbox_is_polled_without_idle() {
    for can_idle in [false, true] {
        let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
        if can_idle {
            fixture.server.always("IDLE", [Step::finish("NO not now")]);
        } else {
            fixture.server.set_capabilities("IMAP4rev1");
        }
        let _engine = fixture.start(Intervals {
            poll: Duration::from_millis(50),
            ..QUIET
        });
        // Not until it is up to date: on a slow computer, the next check is always due already.
        fixture.has_messages(3).await;
        for number in 4..=6 {
            fixture.folders.add("INBOX", Mail::new(number));
            fixture.has_messages(number).await;
        }
        let expected = if can_idle { 2 } else { 1 };
        assert_eq!(fixture.server.connections(), expected);
    }
}

#[tokio::test]
async fn all_folders_are_checked_regularly_and_on_request() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture.server.set_capabilities("IMAP4rev1");
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    fixture.folders.add("INBOX", Mail::new(4));
    engine.sync_now(fixture.account);
    fixture.has_messages(4).await;
    engine.stop().await;

    let _engine = fixture.start(Intervals {
        pass: Duration::from_millis(50),
        ..QUIET
    });
    let lists = fixture.server.commands();
    let lists = lists.iter().filter(|c| c.starts_with("LIST")).count();
    let passes = fixture.server.received("LIST", lists + 4);
    timeout(PATIENCE, passes).await.expect("regular checks");
}

#[tokio::test]
async fn lost_network_is_retried_until_it_is_back() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let online = Arc::new(AtomicBool::new(true));
    let is_online = online.clone();
    fixture.server.always_with(GREETING, move |_| {
        if is_online.load(Ordering::Relaxed) {
            vec![Step::line("* OK ready")]
        } else {
            vec![Step::Disconnect]
        }
    });
    let notify = fixture.on_idle([Step::Disconnect]);
    // The worker has no reason of its own to use its connection, so only the loss of the watcher
    // shows that something is wrong.
    let engine = fixture.start(QUIET);
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;

    online.store(false, Ordering::Relaxed);
    fixture.server.once("SELECT", [Step::Disconnect]);
    notify.notify_one();
    let offline = Status::Retrying("server_unreachable");
    reaches(&engine, fixture.account, offline).await;
    fixture.folders.add("INBOX", Mail::new(4));
    let mut statuses = engine.statuses();
    let is_different = |all: &Statuses| all[&fixture.account] != offline;
    let start = Instant::now();
    tokio::select! {
        _ = statuses.wait_for(is_different) => panic!("the status must not flicker"),
        () = connects_again(&fixture.server, 10) => {}
    }
    // Two connections are tried five times each, with pauses that grow to at least 50 ms.
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_millis(100), "{elapsed:?}");

    online.store(true, Ordering::Relaxed);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    fixture.has_messages(4).await;
}

/// The network goes away without closing anything.
#[tokio::test]
async fn half_open_connections_are_replaced() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture.hurry();
    // Every watcher, because the first one may be replaced before the message is there.
    fixture
        .server
        .always("IDLE", [Step::line("+ idling"), Step::Stall]);
    let engine = fixture.start(Intervals {
        idle: Duration::from_millis(100),
        ..QUIET
    });
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    // Nobody reports this one, but the new watcher looks for it.
    fixture.folders.add("INBOX", Mail::new(4));
    fixture.has_messages(4).await;

    // The same for the connection that does the work. Watchers also open the inbox, until one of
    // them has got a second answer.
    fixture.server.always(
        "IDLE",
        [Step::line("+ idling"), Step::Read, Step::finish("OK done")],
    );
    let commands = fixture.server.commands();
    let idles = commands.iter().filter(|c| c.starts_with("IDLE")).count();
    fixture.server.received("IDLE", idles + 2).await;
    fixture.server.once("SELECT", [Step::Stall]);
    fixture.folders.add("INBOX", Mail::new(5));
    engine.sync_now(fixture.account);
    let slow = Status::Retrying("server_unreachable");
    reaches(&engine, fixture.account, slow).await;
    fixture.has_messages(5).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
}

#[tokio::test]
async fn sessions_ended_by_the_server_are_replaced() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let notify = fixture.on_idle(Step::bye("[UNAVAILABLE] restarting"));
    let engine = fixture.start(QUIET);
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    fixture.folders.add("INBOX", Mail::new(4));
    notify.notify_one();
    fixture.server.received("IDLE", 2).await;
    fixture.has_messages(4).await;

    fixture.folders.add("INBOX", Mail::new(5));
    fixture.server.once("LIST", Step::bye("too long"));
    engine.sync_now(fixture.account);
    fixture.has_messages(5).await;
}

/// For example after the computer was asleep. Otherwise this would take until the next timeout.
#[tokio::test]
async fn reconnecting_replaces_connections_at_once() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture
        .server
        .once("IDLE", [Step::line("+ idling"), Step::Stall]);
    let engine = fixture.start(QUIET);
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;

    fixture.server.once("LIST", [Step::Stall]);
    engine.sync_now(fixture.account);
    fixture.server.received("LIST", 2).await;
    fixture.folders.add("INBOX", Mail::new(4));
    engine.reconnect();
    fixture.has_messages(4).await;
    fixture.server.received("IDLE", 2).await;
    assert_eq!(fixture.server.connections(), 4);
}

#[tokio::test]
async fn user_does_not_have_to_wait_for_the_next_attempt() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture
        .server
        .once(GREETING, Step::bye("[UNAVAILABLE] too many connections"));
    let engine = fixture.start(Intervals {
        retry_first: NEVER,
        retry_max: NEVER,
        ..QUIET
    });
    let full = Status::Retrying("server_unavailable");
    reaches(&engine, fixture.account, full).await;
    assert_eq!(fixture.server.connections(), 1);
    engine.sync_now(fixture.account);
    reaches(&engine, fixture.account, Status::UpToDate).await;
}

/// Trying again quickly does not help here.
#[tokio::test]
async fn permanent_errors_are_not_retried_quickly() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture
        .server
        .always("LIST", [Step::finish("BAD no such command")]);
    add_restless(&fixture.server, &fixture.accounts, || "OK done").await;
    let engine = fixture.start(QUIET);
    let failed = Status::Failed("server_error");
    reaches(&engine, fixture.account, failed).await;
    others_had_time(&fixture.server).await;
    assert_eq!(logins(&fixture.server), 1);
}

/// `imap-proto` panics on this answer.
#[tokio::test]
async fn panic_does_not_end_the_task() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture.server.once(
        "LIST",
        [Step::line("* OK [ALERT]中文"), Step::finish("OK done")],
    );
    let engine = fixture.start(QUIET);
    let panicked = Status::Retrying("internal_error");
    reaches(&engine, fixture.account, panicked).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    fixture.has_messages(3).await;
}

#[tokio::test]
async fn new_mail_does_not_wait_for_the_history() {
    let fixture = Fixture::new(FakeFolder::new(1..=1000)).await;
    let original = fixture.folders.clone();
    fixture.server.always_with("UID FETCH", move |command| {
        let mut steps = vec![Step::Wait(Duration::from_millis(10))];
        steps.extend(original.fetch(command));
        steps
    });
    let notify = fixture.on_idle(change_reported());
    let engine = fixture.start(QUIET);
    fixture.server.received("IDLE", 1).await;
    fixture.folders.add("INBOX", Mail::new(1001));
    notify.notify_one();
    let arrived = async {
        while fixture
            .count("SELECT count(*) FROM placements WHERE uid = 1001")
            .await
            == 0
        {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, arrived).await.expect("the new message");
    let saved = fixture.messages().await;
    assert!(saved < 900, "the history was already there: {saved}");
    assert_eq!(
        engine.statuses().borrow()[&fixture.account],
        Status::Syncing
    );
    fixture.has_messages(1001).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
}

#[tokio::test]
async fn accounts_can_come_and_go() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;

    let second = password_account(&fixture.server, "second@example.com");
    let password = SecretString::from("secret");
    let second = fixture.accounts.add_password(second, &password).await;
    let second = second.unwrap().id;
    reaches(&engine, second, Status::UpToDate).await;
    fixture.has_messages(6).await;

    fixture.accounts.remove(fixture.account).await.unwrap();
    let mut statuses = engine.statuses();
    let gone = statuses.wait_for(|all| !all.contains_key(&fixture.account));
    timeout(PATIENCE, gone).await.unwrap().unwrap();
    fixture.has_messages(3).await;
    assert_eq!(statuses.borrow()[&second], Status::UpToDate);

    let lists = |server: &FakeServer| {
        let commands = server.commands();
        commands.iter().filter(|c| c.starts_with("LIST")).count()
    };
    let before = lists(&fixture.server);
    engine.stop().await;
    // Nobody is left to do this. While somebody else talks to the server, it would be noticed.
    engine.sync_now(second);
    let (address, authority) = (fixture.server.address(), fixture.server.authority());
    let (mut client, _) = RawClient::connect_tls(address, authority).await.unwrap();
    for _ in 0..5 {
        client.expect_ok("NOOP").await;
    }
    assert_eq!(lists(&fixture.server), before);
    drop(engine);
    let Fixture {
        store,
        accounts,
        sync,
        ..
    } = fixture;
    drop((accounts, sync));
    assert!(Arc::into_inner(store).is_some());
}

/// A message with a text and a file.
fn with_attachment(number: u32) -> Mail {
    Mail {
        headers: format!(
            "Subject: Message {number}\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=b\r\n\r\n"
        ),
        body: format!(
            "--b\r\nContent-Type: text/plain\r\n\r\nText {number}\r\n\
             --b\r\nContent-Type: text/csv; name=data.csv\r\n\r\n{number};1\r\n--b--\r\n"
        ),
        ..Mail::new(number)
    }
}

impl Fixture {
    async fn id(&self, uid: u32) -> i64 {
        let read = self.store.read(move |tx| {
            let query = "SELECT message_id FROM placements WHERE uid = ?1";
            Ok(tx.query_row(query, [uid], |row| row.get(0))?)
        });
        read.await.unwrap()
    }

    /// How many files there are.
    fn files(&self) -> usize {
        let directories = std::fs::read_dir(self._dir.path().join("blobs")).unwrap();
        let count = |directory: std::fs::DirEntry| {
            let files = std::fs::read_dir(directory.path());
            files.map_or(0, Iterator::count)
        };
        directories.map(|directory| count(directory.unwrap())).sum()
    }

    /// Starts the engine and waits until nothing is left to sync. Without IDLE, it then sends
    /// nothing by itself.
    async fn started(&self) -> (Engine, Bodies) {
        self.server.set_capabilities("IMAP4rev1");
        let engine = self.start(QUIET);
        reaches(&engine, self.account, Status::UpToDate).await;
        (engine, Bodies::new(self.store.clone()))
    }
}

#[tokio::test]
async fn messages_are_downloaded_on_request() {
    let mut inbox = FakeFolder::new(1..=2);
    inbox.add(with_attachment(3));
    let fixture = Fixture::new(inbox).await;
    let (engine, bodies) = fixture.started().await;
    let id = fixture.id(3).await;
    assert!(bodies.open(id).await.unwrap().is_none());
    assert_eq!(fixture.files(), 0);

    engine.download(id).await.unwrap();
    let body = bodies.open(id).await.unwrap().unwrap();
    assert_eq!((body.text.trim(), body.html), ("Text 3", None));
    let [attachment] = &body.attachments[..] else {
        panic!("{:?}", body.attachments);
    };
    assert_eq!(attachment.filename.as_deref(), Some("data.csv"));
    let file = bodies.attachment(attachment.id).await.unwrap().unwrap();
    assert_eq!(file.data, b"3;1");
    let preview = "SELECT count(*) FROM messages WHERE preview = 'Text 3' AND has_attachments";
    assert_eq!(fixture.count(preview).await, 1);

    // The next one uses the same connection, and nothing is downloaded twice.
    let connections = fixture.server.connections();
    let other = fixture.id(1).await;
    engine.download(other).await.unwrap();
    engine.download(id).await.unwrap();
    let commands = fixture.server.commands();
    let bodies_sent = commands.iter().filter(|c| c.contains("BODY.PEEK[]"));
    assert_eq!(bodies_sent.count(), 2);
    assert_eq!(fixture.server.connections(), connections);
    let selects = commands.iter().filter(|c| c.starts_with("SELECT")).count();
    assert_eq!(selects, 2, "the folder stays open");

    // Without the server.
    engine.stop().await;
    assert!(bodies.open(other).await.unwrap().is_some());
}

/// Servers need not show what has arrived since the folder was opened, until it is opened again.
#[tokio::test]
async fn new_message_is_downloaded_although_the_open_folder_does_not_have_it_yet() {
    let fixture = Fixture::new(FakeFolder::new(1..=2)).await;
    let (engine, bodies) = fixture.started().await;
    let (first, second) = (fixture.id(1).await, fixture.id(2).await);
    engine.download(first).await.unwrap();
    let connections = fixture.server.connections();
    fixture.server.once("UID FETCH", [Step::finish("OK done")]);
    engine.download(second).await.unwrap();
    assert!(bodies.open(second).await.unwrap().is_some());
    assert_eq!(fixture.server.connections(), connections);
}

#[tokio::test]
async fn downloaded_text_can_be_searched_even_without_its_file() {
    let mut inbox = FakeFolder::new(1..=2);
    inbox.add(Mail {
        headers: "Subject: Message 3\r\nMIME-Version: 1.0\r\n\
                  Content-Type: text/html; charset=utf-8\r\n\r\n"
            .to_owned(),
        body: "<p>下周的<b>项目</b>会议</p>\r\n".to_owned(),
        ..Mail::new(3)
    });
    let fixture = Fixture::new(inbox).await;
    let (engine, bodies) = fixture.started().await;
    let (id, other) = (fixture.id(3).await, fixture.id(1).await);
    let find = async |query: &'static str| {
        let read = fixture
            .store
            .read(move |tx| search::search(tx, None, query, 10));
        read.await.unwrap()
    };
    assert_eq!(find("message").await.len(), 3);
    assert_eq!(find("message 3").await, [id]);
    assert!(find("项目会议").await.is_empty(), "not downloaded");

    engine.download(id).await.unwrap();
    assert_eq!(find("项目会议").await, [id]);

    engine.download(other).await.unwrap();
    bodies.clone().cache_limit(1).clean().await.unwrap();
    assert_eq!(fixture.files(), 1);
    assert_eq!(find("项目会议").await, [id]);
    assert_eq!(find("text").await, [other]);
}

/// The sync could not read the headers of this one.
#[tokio::test]
async fn downloaded_message_completes_missing_headers() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let original = fixture.folders.clone();
    fixture.server.always_with("UID FETCH", move |command| {
        let mut steps = original.fetch(command);
        if command.contains("HEADER.FIELDS") {
            steps.retain(|step| !matches!(step, Step::Line(line) if line.contains("UID 2 ")));
        }
        steps
    });
    let (engine, _) = fixture.started().await;
    let subject = "SELECT count(*) FROM messages WHERE subject = 'Message 2'";
    assert_eq!(fixture.count(subject).await, 0);
    engine.download(fixture.id(2).await).await.unwrap();
    assert_eq!(fixture.count(subject).await, 1);
}

#[tokio::test]
async fn failed_downloads_are_reported_at_once() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let (engine, bodies) = fixture.started().await;
    let (first, second) = (fixture.id(1).await, fixture.id(2).await);

    fixture.server.once(GREETING, [Step::Disconnect]);
    let error = engine.download(first).await.unwrap_err();
    assert_eq!(error.code(), "server_unreachable");
    engine.download(first).await.unwrap();

    // Servers close connections that are not used. That is not an error.
    fixture.server.once("UID FETCH", [Step::Disconnect]);
    engine.download(second).await.unwrap();

    // Deleted on the server, and the sync does not know yet.
    let third = fixture.id(3).await;
    fixture
        .folders
        .all()
        .get_mut("INBOX")
        .unwrap()
        .mails
        .clear();
    let error = engine.download(third).await.unwrap_err();
    assert_eq!(error.code(), "message_not_found");
    let error = engine.download(999).await.unwrap_err();
    assert_eq!(error.code(), "message_not_found");
    assert!(bodies.open(third).await.unwrap().is_none());

    // The folder was replaced, so the UID means something else.
    {
        let mut folders = fixture.folders.all();
        let inbox = folders.get_mut("INBOX").unwrap();
        *inbox = FakeFolder::new(1..=3);
        inbox.uid_validity = 2;
    }
    fixture.server.once("UID FETCH", [Step::Disconnect]);
    let error = engine.download(third).await.unwrap_err();
    assert_eq!(error.code(), "message_not_found");
}

/// A message that was archived is still in another folder.
#[tokio::test]
async fn message_is_downloaded_from_the_folder_that_still_has_it() {
    let inbox = |numbers: std::ops::RangeInclusive<u32>| {
        let mut folder = FakeFolder::new([]);
        for number in numbers {
            folder.add(Mail::new(number));
        }
        folder
    };
    let mut fixture = Fixture::new(inbox(3..=3)).await;
    fixture.folders = Folders::serve(
        &fixture.server,
        [("INBOX", inbox(3..=3)), ("All", inbox(1..=3))],
    );
    let (engine, bodies) = fixture.started().await;
    let id = fixture.id(3).await;
    fixture
        .folders
        .all()
        .get_mut("INBOX")
        .unwrap()
        .mails
        .clear();
    engine.download(id).await.unwrap();
    let body = bodies.open(id).await.unwrap().unwrap();
    assert_eq!(body.text.trim(), "Text 3");
}

/// The user looks at the latest one, and does not need those they have left again.
#[tokio::test]
async fn latest_request_comes_first_and_abandoned_ones_are_dropped() {
    let fixture = Fixture::new(FakeFolder::new(1..=4)).await;
    let (engine, _) = fixture.started().await;
    let mut ids = Vec::new();
    for uid in 1..=4 {
        ids.push(fixture.id(uid).await);
    }
    let release = Arc::new(Notify::new());
    let original = fixture.folders.clone();
    let blocked = release.clone();
    fixture.server.once_with("UID FETCH", move |command| {
        let mut steps = vec![Step::Until(blocked.clone())];
        steps.extend(original.fetch(command));
        steps
    });
    let fetched = || -> Vec<String> {
        let commands = fixture.server.commands();
        let bodies = commands.iter().filter(|c| c.contains("BODY.PEEK[]"));
        bodies
            .map(|c| c.split(' ').nth(2).unwrap().to_owned())
            .collect()
    };
    let queued = async {
        while fetched().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
        // Each of them waits for its turn once it knows where its message is.
        tokio::select! {
            biased;
            _ = engine.download(ids[1]) => panic!("the first one is not done"),
            () = fixture.reads_are_done() => {}
        }
        let third = engine.download(ids[2]);
        let fourth = async {
            fixture.reads_are_done().await;
            tokio::join!(engine.download(ids[3]), async {
                fixture.reads_are_done().await;
                release.notify_one();
            })
            .0
        };
        let (third, fourth) = tokio::join!(third, fourth);
        third.unwrap();
        fourth.unwrap();
    };
    let (first, ()) = tokio::join!(engine.download(ids[0]), queued);
    first.unwrap();
    assert_eq!(fetched(), ["1", "4", "3"]);
}

#[tokio::test]
async fn large_download_is_given_up_if_nobody_waits() {
    let fixture = Fixture::new(FakeFolder::new(1..=2)).await;
    let (engine, _) = fixture.started().await;
    let (large, small) = (fixture.id(1).await, fixture.id(2).await);
    let resize = fixture.store.write(move |tx| {
        tx.execute("UPDATE messages SET size = 50000000 WHERE id = ?1", [large])?;
        Ok(())
    });
    resize.await.unwrap();
    // Data keeps arriving, so this is not a timeout.
    let slow = (0..1000).flat_map(|_| {
        [
            Step::line("* OK still here"),
            Step::Wait(Duration::from_millis(100)),
        ]
    });
    let commands = fixture.server.commands();
    let fetches = commands.iter().filter(|c| c.starts_with("UID FETCH"));
    let fetches = fetches.count();
    fixture.server.once("UID FETCH", slow);
    tokio::select! {
        _ = engine.download(large) => panic!("it takes longer than the test"),
        () = fixture.server.received("UID FETCH", fetches + 1) => {}
    }
    timeout(PATIENCE, engine.download(small))
        .await
        .expect("it does not wait for the other one")
        .unwrap();
}

#[tokio::test]
async fn download_continues_after_reconnecting() {
    let fixture = Fixture::new(FakeFolder::new(1..=2)).await;
    let (engine, _) = fixture.started().await;
    let id = fixture.id(1).await;
    let commands = fixture.server.commands();
    let fetches = commands.iter().filter(|c| c.starts_with("UID FETCH"));
    let fetches = fetches.count();
    fixture.server.once("UID FETCH", [Step::Stall]);
    let (result, ()) = tokio::join!(engine.download(id), async {
        fixture.server.received("UID FETCH", fetches + 1).await;
        engine.reconnect();
    });
    result.unwrap();
}

#[tokio::test]
async fn files_are_deleted_when_they_are_not_needed() {
    let inbox = FakeFolder {
        mails: (1..=4).map(|uid| (uid, with_attachment(uid))).collect(),
        ..FakeFolder::new(1..=4)
    };
    let fixture = Fixture::new(inbox).await;
    let (engine, bodies) = fixture.started().await;
    let mut ids = Vec::new();
    for uid in 1..=4 {
        ids.push(fixture.id(uid).await);
        engine.download(ids[uid as usize - 1]).await.unwrap();
    }
    assert_eq!(fixture.files(), 4);
    let opened = bodies.open(ids[0]).await.unwrap().unwrap();

    // That the message was opened is recorded in the background, so let that be first.
    yield_now().await;
    // Make the order of use certain. The second one was not opened for the longest time.
    let order = fixture.store.write(|tx| {
        tx.execute(
            "UPDATE messages SET blob_used_at = CASE id WHEN 1 THEN 9 ELSE id END",
            [],
        )?;
        Ok(())
    });
    order.await.unwrap();
    let size = u64::from(fixture.count("SELECT max(blob_size) FROM messages").await);
    bodies.clone().cache_limit(size * 3).clean().await.unwrap();
    assert!(bodies.open(ids[1]).await.unwrap().is_none());
    let left = fixture.files();
    assert!((1..4).contains(&left), "{left}");
    // Even a limit that is too small for one message leaves the last one.
    bodies.clone().cache_limit(1).clean().await.unwrap();
    assert_eq!(fixture.files(), 1);
    assert!(bodies.open(ids[0]).await.unwrap().is_some());

    // Something else deleted the file. The attachment keeps its ID.
    std::fs::remove_dir_all(fixture._dir.path().join("blobs")).unwrap();
    std::fs::create_dir(fixture._dir.path().join("blobs")).unwrap();
    let attachment = opened.attachments[0].id;
    assert!(bodies.attachment(attachment).await.unwrap().is_none());
    engine.download(ids[0]).await.unwrap();
    let again = bodies.open(ids[0]).await.unwrap().unwrap();
    assert_eq!(again.attachments, opened.attachments);

    // The files of an account go with it.
    engine.download(ids[2]).await.unwrap();
    assert_eq!(fixture.files(), 2);
    fixture.accounts.remove(fixture.account).await.unwrap();
    let gone = async {
        while fixture.files() > 0 {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, gone)
        .await
        .expect("the files are deleted");
}

/// Messages are downloaded without being asked for.
const AHEAD: Intervals = Intervals {
    ahead: Duration::from_millis(1),
    ..QUIET
};

/// Older than all of [`dated`], and as large.
fn old(number: u32) -> Mail {
    Mail {
        body: format!("Text {number} {}\r\n", "x".repeat(900)),
        ..Mail::new(number)
    }
}

/// Messages of about 1000 bytes. The one with the highest UID is the oldest.
fn dated(days: std::ops::RangeInclusive<u32>) -> FakeFolder {
    const DATES: [&str; 6] = [
        "06-Jan-2024 00:00:00 +0000",
        "05-Jan-2024 00:00:00 +0000",
        "04-Jan-2024 00:00:00 +0000",
        "03-Jan-2024 00:00:00 +0000",
        "02-Jan-2024 00:00:00 +0000",
        "01-Jan-2024 00:00:00 +0000",
    ];
    let mut folder = FakeFolder::new([]);
    for uid in days {
        folder.add(Mail {
            date: DATES[uid as usize - 1],
            body: format!("Text {uid} {}\r\n", "x".repeat(900)),
            ..Mail::new(uid)
        });
    }
    folder
}

impl Fixture {
    /// The UIDs of the messages whose text was asked for, in this order.
    fn fetched(&self) -> Vec<u32> {
        let commands = self.server.commands();
        let bodies = commands.iter().filter(|c| c.contains("BODY.PEEK[]"));
        bodies
            .map(|c| c.split(' ').nth(2).unwrap().parse().unwrap())
            .collect()
    }

    async fn downloaded(&self) -> Vec<u32> {
        let read = self.store.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT uid FROM placements JOIN messages ON messages.id = message_id
                 WHERE body_state = 'downloaded' ORDER BY uid",
            )?;
            let uids = statement.query_map([], |row| row.get(0))?;
            Ok(uids.collect::<mail_store::rusqlite::Result<_>>()?)
        });
        read.await.unwrap()
    }

    async fn has_downloaded(&self, expected: &[u32]) {
        let reached = async {
            while self.downloaded().await != expected {
                sleep(Duration::from_millis(5)).await;
            }
        };
        if timeout(PATIENCE, reached).await.is_err() {
            let (found, fetched) = (self.downloaded().await, self.fetched());
            panic!("{found:?} instead of {expected:?}, fetched {fetched:?}");
        }
    }

    fn start_with(&self, bodies: Bodies, intervals: Intervals) -> Engine {
        self.server.set_capabilities("IMAP4rev1");
        let accounts = self.accounts.clone();
        Engine::start(accounts, self.sync.clone(), bodies, intervals)
    }
}

/// The exit criterion of phase 2.
#[tokio::test]
async fn messages_that_were_never_opened_can_be_read_and_searched_offline() {
    let fixture = Fixture::new(dated(1..=4)).await;
    let bodies = Bodies::new(fixture.store.clone());
    let engine = fixture.start_with(bodies.clone(), AHEAD);
    fixture.has_downloaded(&[1, 2, 3, 4]).await;
    assert_eq!(
        fixture.fetched(),
        [1, 2, 3, 4],
        "the newest first, and once"
    );

    // New ones follow.
    fixture.folders.add("INBOX", Mail::new(5));
    engine.sync_now(fixture.account);
    fixture.has_downloaded(&[1, 2, 3, 4, 5]).await;
    assert_eq!(fixture.fetched(), [1, 2, 3, 4, 5]);

    // The network is gone.
    fixture.server.always(GREETING, [Step::Disconnect]);
    engine.reconnect();
    let offline = Status::Retrying("server_unreachable");
    reaches(&engine, fixture.account, offline).await;
    let id = fixture.id(4).await;
    engine.download(id).await.unwrap();
    let body = bodies.open(id).await.unwrap().unwrap();
    assert!(body.text.starts_with("Text 4"));
    let read = fixture
        .store
        .read(|tx| search::search(tx, None, "text 4", 10));
    assert_eq!(read.await.unwrap(), [id]);
}

#[tokio::test]
async fn message_that_always_fails_does_not_stop_the_others() {
    let fixture = Fixture::new(dated(1..=4)).await;
    let original = fixture.folders.clone();
    fixture.server.always_with("UID FETCH", move |command| {
        if command.starts_with("UID FETCH 1 ") && command.contains("BODY.PEEK[]") {
            vec![Step::Disconnect]
        } else if command.starts_with("UID FETCH 2 ") && command.contains("BODY.PEEK[]") {
            vec![Step::finish("NO cannot read it")]
        } else {
            original.fetch(command)
        }
    });
    let engine = fixture.start_with(Bodies::new(fixture.store.clone()), AHEAD);
    fixture.has_downloaded(&[3, 4]).await;
    assert_eq!(fixture.fetched(), [1, 2, 3, 4]);
    // The newest come first, so the two that failed would be tried again before each of these.
    for number in 5..=7 {
        fixture.folders.add("INBOX", old(number));
        engine.sync_now(fixture.account);
        let all: Vec<_> = (3..=number).collect();
        fixture.has_downloaded(&all).await;
    }
    assert_eq!(fixture.fetched(), [1, 2, 3, 4, 5, 6, 7], "not again soon");
    reaches(&engine, fixture.account, Status::UpToDate).await;
}

/// Otherwise the engine would download the same messages forever.
#[tokio::test]
async fn full_cache_keeps_the_newest_and_does_not_download_the_others() {
    let fixture = Fixture::new(dated(1..=6)).await;
    // Room for three of about 1000 bytes, and one that is opened.
    let bodies = Bodies::new(fixture.store.clone()).cache_limit(4600);
    let engine = fixture.start_with(bodies.clone(), AHEAD);
    fixture.has_downloaded(&[1, 2, 3]).await;
    engine.download(fixture.id(6).await).await.unwrap();
    fixture.has_downloaded(&[1, 2, 3, 6]).await;

    // Something new takes the place of the oldest that was not opened. The clock of this server is
    // wrong, which does not make its messages more important than what is opened later.
    fixture.folders.add(
        "INBOX",
        Mail {
            date: "01-Jan-2090 00:00:00 +0000",
            body: format!("Text 7 {}\r\n", "x".repeat(900)),
            ..Mail::new(7)
        },
    );
    engine.sync_now(fixture.account);
    fixture.has_downloaded(&[1, 2, 6, 7]).await;
    // There is no space for these either. Each shows that the engine has looked at everything.
    for number in 8..=12 {
        fixture.folders.add("INBOX", old(number));
        engine.sync_now(fixture.account);
        fixture.has_messages(number).await;
        reaches(&engine, fixture.account, Status::UpToDate).await;
    }
    fixture.has_downloaded(&[1, 2, 6, 7]).await;
    assert_eq!(fixture.fetched(), [1, 2, 3, 6, 7]);
}

#[tokio::test]
async fn opened_message_does_not_wait_for_a_large_one_that_nobody_asked_for() {
    let fixture = Fixture::new(dated(1..=2)).await;
    let (engine, _) = fixture.started().await;
    engine.stop().await;
    let large = fixture.id(1).await;
    let resize = fixture.store.write(move |tx| {
        tx.execute("UPDATE messages SET size = 50000000 WHERE id = ?1", [large])?;
        Ok(())
    });
    resize.await.unwrap();
    let original = fixture.folders.clone();
    let is_first = AtomicBool::new(true);
    fixture.server.always_with("UID FETCH", move |command| {
        let is_large = command.starts_with("UID FETCH 1 ") && command.contains("BODY.PEEK[]");
        if !is_large || !is_first.swap(false, Ordering::Relaxed) {
            return original.fetch(command);
        }
        // Data keeps arriving, so this is not a timeout.
        let slow = (0..1000).flat_map(|_| {
            [
                Step::line("* OK still here"),
                Step::Wait(Duration::from_millis(100)),
            ]
        });
        slow.collect()
    });
    let engine = fixture.start_with(Bodies::new(fixture.store.clone()), AHEAD);
    let started = async {
        while fixture.fetched().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, started).await.expect("the large one");
    let small = engine.download(fixture.id(2).await);
    timeout(PATIENCE, small)
        .await
        .expect("it does not wait for the other one")
        .unwrap();
    fixture.has_downloaded(&[1, 2]).await;
    assert_eq!(fixture.fetched(), [1, 2, 1]);
}

/// The other connections may stay open after the password was changed elsewhere.
#[tokio::test]
async fn refused_login_is_not_repeated_to_download_ahead() {
    let fixture = Fixture::new(dated(1..=4)).await;
    let is_first = AtomicBool::new(true);
    let answer = move || match is_first.swap(false, Ordering::Relaxed) {
        true => "OK done",
        false => "NO [AUTHENTICATIONFAILED] no",
    };
    add_restless(&fixture.server, &fixture.accounts, answer).await;
    let engine = fixture.start_with(Bodies::new(fixture.store.clone()), AHEAD);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let refused = async {
        while logins(&fixture.server) < 2 {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, refused).await.expect("a second login");
    others_had_time(&fixture.server).await;
    assert_eq!(logins(&fixture.server), 2);
    assert!(fixture.downloaded().await.is_empty());
}

struct Gmail {
    oauth: OAuthFixture,
    imap: FakeServer,
    _folders: Folders,
    account: i64,
}

impl Gmail {
    async fn new() -> Self {
        let oauth = OAuthFixture::new().await;
        let imap = FakeServer::start().await;
        imap.set_capabilities("IMAP4rev1 IDLE AUTH=XOAUTH2 SASL-IR");
        let folders = Folders::serve(&imap, [("INBOX", FakeFolder::new(1..=3))]);
        let login = oauth.accounts.start_login(Provider::Gmail, None).await;
        let login = login.unwrap();
        let url = login.url().to_owned();
        let (account, _) = tokio::join!(
            oauth.accounts.add_oauth(login, None),
            oauth.server.approve(&url)
        );
        let port = imap.address().port();
        let redirect = oauth.store.write(move |tx| {
            let update = "UPDATE accounts SET imap_host = '127.0.0.1', imap_port = ?1";
            tx.execute(update, [port])?;
            Ok(())
        });
        redirect.await.unwrap();
        Self {
            account: account.unwrap().id,
            oauth,
            imap,
            _folders: folders,
        }
    }

    fn start(&self) -> Engine {
        let connector = Connector::trusting(self.imap.authority()).unwrap();
        let accounts = self.oauth.accounts.clone();
        let sync = Sync::new(self.oauth.store.clone(), accounts.clone(), connector);
        let bodies = Bodies::new(self.oauth.store.clone());
        Engine::start(accounts, sync, bodies, QUIET)
    }

    fn logins(&self) -> Vec<String> {
        let mut commands = self.imap.commands();
        commands.retain(|command| command.starts_with("AUTHENTICATE"));
        commands
    }
}

/// Servers end sessions when the token expires, and refuse it afterwards.
#[tokio::test]
async fn expired_token_is_replaced_during_the_session() {
    let gmail = Gmail::new().await;
    let expired = Arc::new(Notify::new());
    let mut steps = vec![Step::line("+ idling"), Step::Until(expired.clone())];
    steps.extend(Step::bye("Session expired, please login again"));
    gmail.imap.once("IDLE", steps);
    let engine = gmail.start();
    gmail.imap.received("IDLE", 1).await;
    reaches(&engine, gmail.account, Status::UpToDate).await;

    let old = gmail.logins()[0].clone();
    let refused = old.clone();
    gmail.imap.always_with("AUTHENTICATE", move |command| {
        let answer = if command == refused {
            "NO [AUTHENTICATIONFAILED] Invalid credentials"
        } else {
            "OK done"
        };
        vec![Step::finish(answer)]
    });
    expired.notify_one();
    timeout(PATIENCE, gmail.imap.received("IDLE", 2))
        .await
        .expect("a new session");
    assert_ne!(gmail.logins().last().unwrap(), &old);
    assert_eq!(gmail.oauth.server.state().refreshes, 1);
    reaches(&engine, gmail.account, Status::UpToDate).await;
}

/// More attempts could get the account locked.
#[tokio::test]
async fn revoked_login_waits_for_the_user() {
    let gmail = Gmail::new().await;
    gmail.imap.always(
        "AUTHENTICATE",
        [Step::finish("NO [AUTHENTICATIONFAILED] no")],
    );
    gmail.oauth.server.state().failure = Some((400, r#"{"error":"invalid_grant"}"#.to_owned()));
    add_restless(&gmail.imap, &gmail.oauth.accounts, || "OK done").await;
    let engine = gmail.start();
    reaches(&engine, gmail.account, Status::LoginRequired).await;
    let logins = gmail.logins().len();
    engine.sync_now(gmail.account);
    engine.reconnect();
    others_had_time(&gmail.imap).await;
    assert_eq!(gmail.logins().len(), logins);

    gmail.oauth.server.state().failure = None;
    gmail.imap.always("AUTHENTICATE", [Step::finish("OK done")]);
    let accounts = &gmail.oauth.accounts;
    let login = accounts.start_login(Provider::Gmail, None).await.unwrap();
    let url = login.url().to_owned();
    let (result, _) = tokio::join!(
        accounts.reauthorize(gmail.account, login),
        gmail.oauth.server.approve(&url)
    );
    result.unwrap();
    reaches(&engine, gmail.account, Status::UpToDate).await;
}

const SEEN: &str = "SELECT count(*) FROM placements WHERE seen";
const WAITING: &str = "SELECT count(*) FROM operations WHERE state <> 'failed'";

impl Fixture {
    async fn reaches(&self, sql: &'static str, expected: u32) {
        let reached = async {
            while self.count(sql).await != expected {
                sleep(Duration::from_millis(5)).await;
            }
        };
        if timeout(PATIENCE, reached).await.is_err() {
            let found = self.count(sql).await;
            let commands = self.server.commands();
            panic!("{found} instead of {expected} for {sql}: {commands:#?}");
        }
    }

    fn sent(&self) -> Vec<String> {
        let mut commands = self.server.commands();
        commands.retain(|command| command.starts_with("UID STORE"));
        commands
    }

    async fn failures(&self) -> Vec<Failure> {
        let read = self.store.read(mail_store::operations::failures);
        read.await.unwrap()
    }

    /// Nobody can reach the server until the returned function is called.
    fn cut_off(&self) -> impl Fn() + '_ {
        self.server.always(GREETING, [Step::Disconnect]);
        || self.server.always(GREETING, [Step::line("* OK ready")])
    }
}

#[tokio::test]
async fn changes_are_sent_at_once_and_in_order() {
    let fixture = Fixture::new(FakeFolder::new(1..=30)).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let connections = fixture.server.connections();

    let ids: Vec<i64> = (1..=30).collect();
    engine.set_flag(&ids, Flag::Seen, true).await.unwrap();
    assert_eq!(fixture.count(SEEN).await, 30, "without waiting");
    engine
        .set_flag(&ids[..1], Flag::Flagged, true)
        .await
        .unwrap();
    fixture.reaches(WAITING, 0).await;
    engine
        .set_flag(&ids[..1], Flag::Flagged, false)
        .await
        .unwrap();
    fixture.reaches(WAITING, 0).await;

    let sent = fixture.sent();
    let actions: Vec<_> = sent
        .iter()
        .map(|command| command.split_once("FLAGS").unwrap())
        .map(|(start, end)| (&start[start.len() - 1..], end))
        .collect();
    let seen = ("+", r".SILENT (\Seen)");
    let (star, unstar) = (("+", r".SILENT (\Flagged)"), ("-", r".SILENT (\Flagged)"));
    assert_eq!(
        actions,
        [seen, seen, seen, star, unstar],
        "in batches of 10"
    );
    let folders = fixture.folders.all();
    assert!(
        folders["INBOX"]
            .mails
            .values()
            .all(|mail| mail.flags == r"\Seen")
    );
    assert_eq!(fixture.server.connections(), connections, "no new login");
}

/// Also over a restart of the application, and although sync sees the old state first.
#[tokio::test]
async fn changes_without_a_connection_are_sent_later() {
    let fixture = Fixture::new(FakeFolder::new(1..=5)).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;

    let reconnect = fixture.cut_off();
    let engine = fixture.start(QUIET);
    reaches(
        &engine,
        fixture.account,
        Status::Retrying("server_unreachable"),
    )
    .await;
    engine.set_flag(&[2, 4], Flag::Seen, true).await.unwrap();
    engine.set_flag(&[4], Flag::Flagged, true).await.unwrap();
    engine.set_flag(&[2], Flag::Seen, false).await.unwrap();
    assert_eq!(fixture.count(SEEN).await, 1);
    connects_again(&fixture.server, 6).await;
    engine.stop().await;
    let attempts = "SELECT coalesce(sum(attempts), 0) FROM operations";
    assert_eq!(
        fixture.count(attempts).await,
        0,
        "being offline does not count"
    );

    fixture
        .folders
        .all()
        .get_mut("INBOX")
        .unwrap()
        .set_flags(5, r"\Seen");
    reconnect();
    let engine = fixture.start(QUIET);
    fixture.reaches(WAITING, 0).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let flags = [2, 4, 5].map(|uid| fixture.folders.flags("INBOX", uid));
    assert_eq!(flags, ["", r"\Seen \Flagged", r"\Seen"]);
    fixture.reaches(SEEN, 2).await;
    assert_eq!(fixture.sent().len(), 2, "nothing for what was undone");
}

/// The server has done it, but nobody knows.
#[tokio::test]
async fn changes_are_repeated_if_the_answer_is_lost() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=5)).await;
    fixture.sync = fixture.sync.change_pause(Duration::ZERO);
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let (folders, arrived) = (fixture.folders.clone(), Arc::new(Notify::new()));
    let answer = arrived.clone();
    fixture.server.once_with("UID STORE", move |command| {
        folders.store(command);
        vec![Step::Until(answer.clone()), Step::Disconnect]
    });
    engine.set_flag(&[1], Flag::Seen, true).await.unwrap();
    fixture.server.received("UID STORE", 1).await;
    assert_eq!(fixture.folders.flags("INBOX", 1), r"\Seen");
    // The user changes their mind before the connection breaks.
    engine.set_flag(&[1], Flag::Seen, false).await.unwrap();
    arrived.notify_one();
    fixture.reaches(WAITING, 0).await;
    assert_eq!(fixture.folders.flags("INBOX", 1), "");
    assert_eq!(fixture.count(SEEN).await, 0);
    assert!(fixture.failures().await.is_empty());
}

#[tokio::test]
async fn refused_changes_are_undone_and_reported() {
    let fixture = Fixture::new(FakeFolder::new(1..=5)).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    // It works for the first message only.
    let folders = fixture.folders.clone();
    fixture.server.once_with("UID STORE", move |_| {
        folders.store(r"UID STORE 1 +FLAGS.SILENT (\Seen)");
        vec![Step::finish("NO [NOPERM] a@example.com may not do this")]
    });
    engine.set_flag(&[1, 2, 3], Flag::Seen, true).await.unwrap();
    engine.set_flag(&[4], Flag::Flagged, true).await.unwrap();
    fixture.reaches(WAITING, 0).await;

    assert_eq!(fixture.count(SEEN).await, 1);
    let failures = fixture.failures().await;
    assert_eq!(failures.len(), 1);
    let change = Change::Flag {
        flag: Flag::Seen,
        value: true,
    };
    assert_eq!((failures[0].change, failures[0].messages), (change, 2));
    assert_eq!(failures[0].error.as_deref(), Some("server_error"));
    assert_eq!(fixture.folders.flags("INBOX", 4), r"\Flagged");
    reaches(&engine, fixture.account, Status::UpToDate).await;
}

/// Without a connection, over a restart, and also what was only planned when the process ended.
#[tokio::test]
async fn everything_is_read_after_the_process_has_ended() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=30)).await;
    fixture.sync = fixture.sync.batch_size(5);
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    drop(engine);
    let reconnect = fixture.cut_off();
    let plan = fixture.store.write(|tx| {
        let ids: Vec<i64> = (1..=10).collect();
        mail_store::read_all::plan(tx, &ids)
    });
    plan.await.unwrap();
    let engine = fixture.start(QUIET);
    fixture.reaches(SEEN, 10).await;
    let (question, messages) = engine.ask_read_all(Mailbox::Inboxes).await.unwrap();
    assert_eq!(messages, 20);
    engine.read_all(question).await.unwrap();
    fixture.reaches(SEEN, 30).await;
    engine.stop().await;
    drop(engine);
    assert_eq!(fixture.sent(), [""; 0]);

    reconnect();
    // The server refuses some of them.
    let folders = fixture.folders.clone();
    fixture.server.always_with("UID STORE", move |command| {
        if command.contains("30") {
            return vec![Step::finish("NO [NOPERM] may not do this")];
        }
        folders.store(command)
    });
    let engine = fixture.start(QUIET);
    fixture.reaches(WAITING, 0).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    assert_eq!(fixture.sent().len(), 6, "{:?}", fixture.sent());
    let failures = fixture.failures().await;
    assert_eq!((failures.len(), failures[0].messages), (1, 5));
    assert_eq!(fixture.count(SEEN).await, 25);
}

/// Servers only accept lines of a certain length. With gaps between them, UIDs cannot be combined.
#[tokio::test]
async fn commands_for_many_messages_stay_short() {
    const MESSAGES: u32 = 1100;
    let far = (0..MESSAGES).map(|number| 4_000_000_000 + 3 * number);
    let mut fixture = Fixture::new(FakeFolder::new(far)).await;
    fixture.sync = Sync::new(
        fixture.store.clone(),
        fixture.accounts.clone(),
        Connector::trusting(fixture.server.authority()).unwrap(),
    );
    let engine = fixture.start(QUIET);
    fixture.has_messages(MESSAGES).await;
    let (question, _) = engine.ask_read_all(Mailbox::Inboxes).await.unwrap();
    engine.read_all(question).await.unwrap();
    fixture.reaches(SEEN, MESSAGES).await;
    fixture.reaches(WAITING, 0).await;
    let sent = fixture.sent();
    assert_eq!(sent.len(), 3, "two operations of 1000 and 100");
    let longest = sent.iter().map(String::len).max().unwrap();
    // What RFC 7162 tells servers to accept.
    assert!(longest < 8192, "{longest}");
    let folders = fixture.folders.all();
    let mut mails = folders["INBOX"].mails.values();
    assert!(mails.all(|mail| mail.flags == r"\Seen"));
}

/// The first answer makes the IMAP parser panic.
#[tokio::test]
async fn a_change_that_never_works_does_not_stop_the_sync() {
    for answer in [
        "OK [ALERT]\u{4e2d}",
        "NO [LIMIT] slow down",
        "NO [INUSE] busy",
    ] {
        let mut fixture = Fixture::new(FakeFolder::new(1..=3)).await;
        fixture.sync = fixture.sync.change_pause(Duration::from_secs(1000));
        fixture.server.always("UID STORE", [Step::finish(answer)]);
        let engine = fixture.start(QUIET);
        fixture.has_messages(3).await;
        engine.set_flag(&[1], Flag::Seen, true).await.unwrap();
        fixture.server.received("UID STORE", 1).await;
        fixture.folders.add("INBOX", Mail::new(4));
        engine.sync_now(fixture.account);
        fixture.has_messages(4).await;
        reaches(&engine, fixture.account, Status::UpToDate).await;
        assert_eq!(fixture.sent().len(), 1, "{answer}");
        assert_eq!(fixture.count(SEEN).await, 1, "{answer}");
        assert_eq!(fixture.count(WAITING).await, 1, "{answer}");
    }
}

#[tokio::test]
async fn changes_are_given_up_after_many_attempts() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture.sync = fixture.sync.change_pause(Duration::ZERO);
    let answer = Step::finish("NO [LIMIT] slow down");
    fixture.server.always("UID STORE", [answer]);
    let engine = fixture.start(QUIET);
    fixture.has_messages(3).await;
    engine.set_flag(&[1], Flag::Seen, true).await.unwrap();
    fixture.reaches(WAITING, 0).await;
    assert_eq!(fixture.sent().len(), 20);
    assert_eq!(fixture.count(SEEN).await, 0);
    assert_eq!(fixture.failures().await[0].messages, 1);
}

#[tokio::test]
async fn changes_find_messages_with_new_uids() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let write = fixture
        .store
        .write(|tx| mail_store::operations::set_flag(tx, &[2], Flag::Seen, true, 0));
    write.await.unwrap();
    {
        let mut folders = fixture.folders.all();
        let inbox = folders.get_mut("INBOX").unwrap();
        inbox.uid_validity = 2;
        inbox.uid_next = Some(14);
        inbox.mails = mem::take(&mut inbox.mails)
            .into_iter()
            .map(|(uid, mail)| (uid + 10, mail))
            .collect();
    }
    let engine = fixture.start(QUIET);
    fixture.reaches(WAITING, 0).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let flags = [11, 12, 13].map(|uid| fixture.folders.flags("INBOX", uid));
    assert_eq!(flags, ["", r"\Seen", ""]);
    assert_eq!(fixture.count(SEEN).await, 1);
}

/// Servers without these extensions still have to do the same.
const CAPABILITIES: [&str; 3] = ["IMAP4rev1 MOVE UIDPLUS", "IMAP4rev1 UIDPLUS", "IMAP4rev1"];

impl Fixture {
    /// An inbox with the messages 1 to 5, and other folders without any.
    async fn with_folders(capabilities: &str) -> Self {
        let trash = FakeFolder {
            attributes: r"\Trash",
            ..FakeFolder::new([])
        };
        // Known by its name.
        let archive = FakeFolder::new([]);
        let work = FakeFolder::new([]);
        let inbox = FakeFolder::new(1..=5);
        let fixture = Self::with([
            ("INBOX", inbox),
            ("Archive", archive),
            ("Trash", trash),
            ("Work", work),
        ]);
        let fixture = fixture.await;
        fixture.server.set_capabilities(capabilities);
        fixture
    }

    async fn folder(&self, name: &'static str) -> i64 {
        let read = self.store.read(move |tx| {
            let id = "SELECT id FROM folders WHERE remote_name = ?1";
            Ok(tx.query_row(id, [name], |row| row.get(0))?)
        });
        read.await.unwrap()
    }

    /// The message with this number.
    async fn message(&self, number: u32) -> i64 {
        let read = self.store.read(move |tx| {
            let id = "SELECT id FROM messages WHERE subject = 'Message ' || ?1";
            Ok(tx.query_row(id, [number], |row| row.get(0))?)
        });
        read.await.unwrap()
    }

    /// The numbers of the messages in a folder, here and on the server, which must be the same.
    async fn numbers(&self, name: &'static str) -> Vec<u32> {
        let local = self.local_numbers(name).await;
        assert_eq!(local, self.folders.numbers(name), "{name}");
        local
    }

    async fn local_numbers(&self, name: &'static str) -> Vec<u32> {
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(
                "SELECT subject FROM placements JOIN messages m ON m.id = message_id
                 JOIN folders f ON f.id = folder_id WHERE remote_name = ?1",
            )?;
            let subjects = statement.query_map([name], |row| row.get::<_, String>(0))?;
            Ok(subjects.collect::<mail_store::rusqlite::Result<Vec<_>>>()?)
        });
        let subjects = read.await.unwrap().into_iter();
        let mut local: Vec<u32> = subjects
            .map(|subject| subject.strip_prefix("Message ").unwrap().parse().unwrap())
            .collect();
        local.sort_unstable();
        local
    }

    async fn is_settled(&self, engine: &Engine) {
        self.reaches(WAITING, 0).await;
        self.reaches("SELECT count(*) FROM placements WHERE uid < 0", 0)
            .await;
        reaches(engine, self.account, Status::UpToDate).await;
    }
}

#[tokio::test]
async fn messages_are_moved_archived_and_deleted() {
    for capabilities in CAPABILITIES {
        let fixture = Fixture::with_folders(capabilities).await;
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let (inbox, trash) = (fixture.folder("INBOX").await, fixture.folder("Trash").await);
        // Somebody else has marked this one, and may change their mind.
        fixture
            .folders
            .all()
            .get_mut("INBOX")
            .unwrap()
            .set_flags(5, r"\Deleted");

        let work = fixture.folder("Work").await;
        let one = fixture.message(1).await;
        engine.move_to(&[one], &[inbox], work).await.unwrap();
        engine
            .archive(&[fixture.message(2).await], &[inbox])
            .await
            .unwrap();
        let three = fixture.message(3).await;
        engine.delete(&[three], &[inbox], false).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.numbers("INBOX").await, [4, 5], "{capabilities}");
        assert_eq!(fixture.numbers("Work").await, [1]);
        assert_eq!(fixture.numbers("Archive").await, [2]);
        assert_eq!(fixture.numbers("Trash").await, [3]);
        assert_eq!(fixture.folders.flags("INBOX", 5), r"\Deleted");

        // In the trash, nothing happens without a confirmation.
        engine.delete(&[three], &[trash], false).await.unwrap();
        assert_eq!(fixture.numbers("Trash").await, [3]);
        engine.delete(&[three], &[trash], true).await.unwrap();
        fixture.is_settled(&engine).await;
        assert!(fixture.numbers("Trash").await.is_empty());

        // Everything is still the same after looking at it again.
        engine.sync_now(fixture.account);
        fixture.reaches("SELECT count(*) FROM messages", 4).await;
        assert_eq!(fixture.numbers("INBOX").await, [4, 5]);
        assert_eq!(fixture.numbers("Work").await, [1]);
        assert!(fixture.failures().await.is_empty());
        let commands = fixture.server.commands();
        let expunged_all = commands.iter().any(|command| command == "EXPUNGE");
        assert_eq!(expunged_all, !capabilities.contains("UIDPLUS"));
    }
}

#[tokio::test]
async fn junk_goes_to_its_folder_and_back() {
    for capabilities in CAPABILITIES {
        let junk = FakeFolder {
            attributes: r"\Junk",
            ..FakeFolder::new([])
        };
        let folders = [("INBOX", FakeFolder::new(1..=3)), ("Bulk", junk)];
        let fixture = Fixture::with(folders).await;
        fixture.server.set_capabilities(capabilities);
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let (inbox, junk) = (fixture.folder("INBOX").await, fixture.folder("Bulk").await);
        let ids = [fixture.message(1).await, fixture.message(2).await];
        engine.junk(&ids, &[inbox], true).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.numbers("INBOX").await, [3], "{capabilities}");
        assert_eq!(fixture.numbers("Bulk").await, [1, 2]);
        engine.junk(&ids[..1], &[junk], false).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.numbers("INBOX").await, [1, 3]);
        assert_eq!(fixture.numbers("Bulk").await, [2]);
        assert!(fixture.failures().await.is_empty());
    }
}

/// Whichever command it happens in, nothing is lost and nothing is there twice.
#[tokio::test]
async fn moves_survive_lost_answers() {
    for capabilities in CAPABILITIES {
        for command in [
            "UID MOVE",
            "UID COPY",
            "UID STORE",
            "UID EXPUNGE",
            "EXPUNGE",
        ] {
            for arrives in [true, false] {
                let mut fixture = Fixture::with_folders(capabilities).await;
                fixture.sync = fixture.sync.change_pause(Duration::ZERO);
                let engine = fixture.start(QUIET);
                reaches(&engine, fixture.account, Status::UpToDate).await;
                let folders = fixture.folders.clone();
                fixture.server.once_with(command, move |command| {
                    if arrives {
                        let _ = match command {
                            _ if command.contains("EXPUNGE") => folders.expunge(command),
                            _ if command.contains("STORE") => folders.store(command),
                            _ => folders.relocate(command),
                        };
                    }
                    vec![Step::Disconnect]
                });
                let ids = [fixture.message(2).await, fixture.message(4).await];
                let inbox = fixture.folder("INBOX").await;
                let work = fixture.folder("Work").await;
                engine.move_to(&ids, &[inbox], work).await.unwrap();
                fixture.is_settled(&engine).await;
                let case = format!("{capabilities}, {command}, {arrives}");
                assert_eq!(fixture.numbers("INBOX").await, [1, 3, 5], "{case}");
                assert_eq!(fixture.numbers("Work").await, [2, 4], "{case}");
                assert!(fixture.failures().await.is_empty(), "{case}");
            }
        }
    }
}

#[tokio::test]
async fn what_was_done_can_be_undone() {
    for capabilities in CAPABILITIES {
        for is_sent in [false, true] {
            let fixture = Fixture::with_folders(capabilities).await;
            let engine = fixture.start(QUIET);
            reaches(&engine, fixture.account, Status::UpToDate).await;
            let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
            let ids = [fixture.message(1).await, fixture.message(2).await];
            let three = [fixture.message(3).await];
            assert_eq!(engine.undoable().await, None);
            engine.archive(&ids, &[inbox]).await.unwrap();
            engine.move_to(&three, &[inbox], work).await.unwrap();
            engine.delete(&three, &[work], false).await.unwrap();
            // Nothing happens, because it is there already, so there is nothing to undo either.
            engine.archive(&ids, &[inbox]).await.unwrap();
            if is_sent {
                fixture.is_settled(&engine).await;
                assert_eq!(fixture.numbers("Trash").await, [3], "{capabilities}");
            }
            let last = engine.undoable().await.unwrap();
            assert_eq!((last.kind, last.messages), (UndoKind::Delete, 1));
            let undone = engine.undo(Some(last.id)).await.unwrap().unwrap();
            assert_eq!(
                (undone.kind, &undone.messages[..]),
                (UndoKind::Delete, &three[..])
            );
            assert_eq!(fixture.local_numbers("Work").await, [3]);
            assert!(engine.undo(Some(last.id)).await.unwrap().is_none());
            let undone = engine.undo(None).await.unwrap().unwrap();
            assert_eq!(undone.kind, UndoKind::Move);
            let undone = engine.undo(None).await.unwrap().unwrap();
            assert_eq!((undone.kind, undone.messages.len()), (UndoKind::Archive, 2));
            assert_eq!(engine.undoable().await, None);
            assert!(engine.undo(None).await.unwrap().is_none());
            fixture.is_settled(&engine).await;
            assert_eq!(fixture.numbers("INBOX").await, [1, 2, 3, 4, 5]);
            for name in ["Work", "Trash", "Archive"] {
                assert!(fixture.numbers(name).await.is_empty(), "{name}");
            }

            // For good means for good.
            engine.delete(&ids[..1], &[inbox], false).await.unwrap();
            let trash = fixture.folder("Trash").await;
            engine.delete(&ids[..1], &[trash], true).await.unwrap();
            let undone = engine.undo(None).await.unwrap().unwrap();
            assert_eq!((undone.messages.len(), undone.left), (0, 1));
            fixture.is_settled(&engine).await;
            assert_eq!(fixture.numbers("INBOX").await, [2, 3, 4, 5]);
        }
    }
}

/// The connection is lost in any command of the deletion or its undoing, whether the server has
/// carried it out or not, and the application may restart at that moment. Nothing is lost or
/// duplicated.
#[tokio::test(flavor = "multi_thread")]
async fn undoing_survives_lost_answers_and_restarts() {
    let mut cases = Vec::new();
    for capabilities in CAPABILITIES {
        for command in [
            "UID MOVE",
            "UID COPY",
            "UID STORE",
            "UID EXPUNGE",
            "EXPUNGE",
        ] {
            let has = |name| capabilities.contains(name);
            let is_used = match command {
                "UID MOVE" => has("MOVE"),
                "UID EXPUNGE" => has("UIDPLUS") && !has("MOVE"),
                "EXPUNGE" => !has("UIDPLUS"),
                _ => !has("MOVE"),
            };
            for arrives in [true, false] {
                for times in [1, 3] {
                    for restarts in [true, false] {
                        if is_used {
                            cases.push((capabilities, command, arrives, times, restarts));
                        }
                    }
                }
            }
        }
    }
    let mut runs = JoinSet::new();
    for case in cases {
        runs.spawn(undo_with_lost_answers(case));
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

/// The extensions, the command, whether the server carries it out, how often the connection is lost
/// then, and whether the application starts again.
type LostAnswers = (&'static str, &'static str, bool, usize, bool);

async fn undo_with_lost_answers((capabilities, command, arrives, times, restarts): LostAnswers) {
    let case = format!("{capabilities}, {command}, {arrives}, {times}, {restarts}");
    let mut fixture = Fixture::with_folders(capabilities).await;
    fixture.sync = fixture.sync.change_pause(Duration::ZERO);
    let mut engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    for _ in 0..times {
        let folders = fixture.folders.clone();
        fixture.server.once_with(command, move |command| {
            if arrives {
                let _ = match command {
                    _ if command.contains("EXPUNGE") => folders.expunge(command),
                    _ if command.contains("STORE") => folders.store(command),
                    _ => folders.relocate(command),
                };
            }
            vec![Step::Disconnect]
        });
    }
    let ids = [fixture.message(2).await, fixture.message(4).await];
    let inbox = fixture.folder("INBOX").await;
    engine.delete(&ids, &[inbox], false).await.unwrap();
    fixture.server.received(command, 1).await;
    let undone = engine.undo(None).await.unwrap().unwrap();
    assert_eq!((undone.messages.len(), undone.left), (2, 0), "{case}");
    if restarts {
        engine.stop().await;
        engine = fixture.start(QUIET);
        assert_eq!(engine.undoable().await, None);
    }
    assert_eq!(fixture.local_numbers("INBOX").await, [1, 2, 3, 4, 5]);
    fixture.is_settled(&engine).await;
    fixture.has("INBOX", &[1, 2, 3, 4, 5]).await;
    fixture.has("Trash", &[]).await;
    assert!(fixture.failures().await.is_empty(), "{case}");
}

/// A migration adds the table of people. Those in existing messages follow later.
#[tokio::test]
async fn people_in_older_messages_are_counted_in_the_background() {
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let forget = fixture.store.write(|tx| {
        // More than one part.
        tx.execute_batch(
            "UPDATE messages SET from_json = '[{\"name\":\"A\",\"email\":\"' || id || '@x.example\"}]';
             DELETE FROM addresses;
             INSERT INTO address_progress SELECT max(id) + 1000 FROM messages;",
        )?;
        Ok(())
    });
    forget.await.unwrap();
    let engine = fixture.start(QUIET);
    fixture
        .reaches("SELECT count(*) FROM address_progress", 0)
        .await;
    let count = "SELECT count(*) FROM addresses WHERE received = 1";
    fixture.reaches(count, 5).await;
    engine.stop().await;
}

/// Deleting a message at Gmail takes all of its labels away. They come back one after the other,
/// also if the connection is lost at any of these steps, whether the server has carried it out or
/// not.
#[tokio::test(flavor = "multi_thread")]
async fn labels_at_gmail_come_back_after_lost_answers() {
    let mut runs = JoinSet::new();
    // How many commands get an answer before that.
    for answered in 0..5 {
        for arrives in [true, false] {
            for restarts in [true, false] {
                runs.spawn(restore_labels(answered, arrives, restarts));
            }
        }
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

async fn restore_labels(answered: usize, arrives: bool, restarts: bool) {
    let case = format!("{answered}, {arrives}, {restarts}");
    let mail = |number: u32| Mail {
        gmail_id: Some(number.into()),
        ..Mail::new(number)
    };
    let with = |numbers: &[u32], attributes: &'static str| {
        let mut folder = FakeFolder {
            attributes,
            ..FakeFolder::new([])
        };
        numbers.iter().for_each(|number| folder.add(mail(*number)));
        folder
    };
    let mut fixture = Fixture::with([
        ("INBOX", with(&[1, 2, 3], "")),
        ("Work", with(&[1, 2], "")),
        ("Home", with(&[1], "")),
        ("All", with(&[1, 2, 3], r"\All")),
        ("Trash", with(&[], r"\Trash")),
    ])
    .await;
    let capabilities = "IMAP4rev1 MOVE UIDPLUS X-GM-EXT-1";
    fixture.server.set_capabilities(capabilities);
    fixture.sync = fixture.sync.change_pause(Duration::ZERO);
    let mut engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;

    let count = Arc::new(AtomicUsize::new(0));
    for command in ["UID MOVE", "UID COPY"] {
        let (folders, count) = (fixture.folders.clone(), Arc::clone(&count));
        fixture.server.always_with(command, move |command| {
            let is_lost = count.fetch_add(1, Ordering::Relaxed) == answered;
            if is_lost && !arrives {
                return vec![Step::Disconnect];
            }
            let answer = folders.relocate(command);
            if is_lost {
                vec![Step::Disconnect]
            } else {
                answer
            }
        });
    }
    let ids = [fixture.message(1).await, fixture.message(2).await];
    let inbox = fixture.folder("INBOX").await;
    engine.delete(&ids, &[inbox], false).await.unwrap();
    fixture.server.received("UID MOVE", 1).await;
    let undone = engine.undo(None).await.unwrap().unwrap();
    assert_eq!((undone.messages.len(), undone.left), (2, 0), "{case}");
    if restarts {
        engine.stop().await;
        engine = fixture.start(QUIET);
    }
    let shown = async || {
        assert_eq!(fixture.local_numbers("INBOX").await, [1, 2, 3], "{case}");
        assert_eq!(fixture.local_numbers("Work").await, [1, 2], "{case}");
        assert_eq!(fixture.local_numbers("Home").await, [1], "{case}");
        assert_eq!(fixture.local_numbers("All").await, [1, 2, 3], "{case}");
        assert!(fixture.local_numbers("Trash").await.is_empty(), "{case}");
    };
    shown().await;
    fixture.is_settled(&engine).await;
    shown().await;
    for name in ["INBOX", "Work", "Home", "All", "Trash"] {
        fixture.numbers(name).await;
    }
    assert!(fixture.failures().await.is_empty(), "{case}");
}

/// Without a Message-ID, nobody can tell whether a copy that is found later is the same message. So
/// if the answer is lost, it is not copied again.
#[tokio::test]
async fn messages_without_a_name_are_never_copied_twice() {
    for arrives in [true, false] {
        let nameless = |number| Mail {
            headers: format!("Subject: Message {number}\r\n\r\n"),
            ..Mail::new(number)
        };
        let mut inbox = FakeFolder::new([2]);
        inbox.add(nameless(3));
        let folders = [("INBOX", inbox), ("Work", FakeFolder::new([]))];
        let mut fixture = Fixture::with(folders).await;
        fixture.server.set_capabilities("IMAP4rev1");
        fixture.sync = fixture.sync.change_pause(Duration::ZERO);
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let folders = fixture.folders.clone();
        fixture.server.once_with("UID COPY", move |command| {
            if arrives {
                folders.relocate(command);
            }
            vec![Step::Disconnect]
        });
        let ids = [fixture.message(2).await, fixture.message(3).await];
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
        engine.move_to(&ids, &[inbox], work).await.unwrap();
        fixture.is_settled(&engine).await;
        // The other one is known to have arrived, or is copied again.
        let expected: &[u32] = if arrives { &[2, 3] } else { &[2] };
        fixture.has("Work", expected).await;
        fixture.has("INBOX", &[3]).await;
        let copies = fixture.server.commands().into_iter();
        let of_three = |command: &String| command.starts_with("UID COPY") && command.contains('3');
        assert_eq!(copies.filter(of_three).count(), 1);
    }
}

#[tokio::test]
async fn moves_without_a_connection_are_sent_later() {
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let reconnect = fixture.cut_off();
    let engine = fixture.start(QUIET);
    let inbox = fixture.folder("INBOX").await;
    let (archive, work) = (
        fixture.folder("Archive").await,
        fixture.folder("Work").await,
    );
    let ids = [fixture.message(1).await, fixture.message(2).await];
    engine.move_to(&ids, &[inbox], work).await.unwrap();
    engine.set_flag(&ids, Flag::Flagged, true).await.unwrap();
    engine.move_to(&ids[..1], &[work], archive).await.unwrap();
    engine.delete(&ids[1..], &[work], false).await.unwrap();
    engine.stop().await;

    // Somebody else has deleted one of them in the meantime, and there is new mail.
    fixture
        .folders
        .all()
        .get_mut("INBOX")
        .unwrap()
        .mails
        .remove(&2);
    fixture.folders.add("INBOX", Mail::new(6));
    reconnect();
    let engine = fixture.start(QUIET);
    fixture.is_settled(&engine).await;
    assert_eq!(fixture.numbers("INBOX").await, [3, 4, 5, 6]);
    assert_eq!(fixture.numbers("Archive").await, [1]);
    assert!(fixture.numbers("Work").await.is_empty(), "never there");
    assert!(fixture.numbers("Trash").await.is_empty(), "gone for good");
    assert_eq!(fixture.folders.flags("Archive", 1), r"\Flagged");
}

#[tokio::test]
async fn refused_moves_are_undone_and_reported() {
    for capabilities in CAPABILITIES {
        let fixture = Fixture::with_folders(capabilities).await;
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        // The first message is moved before the server notices that there is no space.
        let command = if capabilities.contains("MOVE") {
            "UID MOVE"
        } else {
            "UID COPY"
        };
        let folders = fixture.folders.clone();
        let moves = capabilities.contains("MOVE");
        fixture.server.once_with(command, move |_| {
            if moves {
                folders.relocate(r#"UID MOVE 1 "Work""#);
            }
            vec![Step::finish("NO [OVERQUOTA] full")]
        });
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
        let ids = [fixture.message(1).await, fixture.message(2).await];
        engine.move_to(&ids, &[inbox], work).await.unwrap();
        fixture.reaches(WAITING, 0).await;
        fixture.has_messages(5).await;
        fixture.is_settled(&engine).await;
        let (stayed, moved) = if moves {
            (&[2, 3, 4, 5][..], &[1][..])
        } else {
            (&[1, 2, 3, 4, 5][..], &[][..])
        };
        assert_eq!(fixture.numbers("INBOX").await, stayed, "{capabilities}");
        assert_eq!(fixture.numbers("Work").await, moved, "{capabilities}");
        let failures = fixture.failures().await;
        assert_eq!(failures.len(), 1);
        assert_eq!(
            failures[0].change,
            Change::Move {
                from: inbox,
                to: work
            }
        );
        assert_eq!(failures[0].messages as usize, 2 - moved.len());

        engine.retry(failures[0].id).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.numbers("INBOX").await, [3, 4, 5]);
        assert_eq!(fixture.numbers("Work").await, [1, 2]);
        assert!(fixture.failures().await.is_empty());
    }
}

#[tokio::test]
async fn impossible_moves_are_refused_at_once() {
    let fixture = Fixture::new(FakeFolder::new(1..=2)).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let (inbox, one) = (fixture.folder("INBOX").await, fixture.message(1).await);
    let result = engine.archive(&[one], &[inbox]).await;
    assert!(matches!(result, Err(Error::NoArchive)));
    let result = engine.junk(&[one], &[inbox], true).await;
    assert!(matches!(result, Err(Error::NoJunk)));
    let result = engine.move_to(&[one], &[inbox], 999).await;
    assert!(matches!(result, Err(Error::FolderUnavailable)));
    // Without a trash, there is only one way.
    engine.delete(&[one], &[inbox], true).await.unwrap();
    fixture.is_settled(&engine).await;
    assert_eq!(fixture.numbers("INBOX").await, [2]);
}

impl Fixture {
    /// The folders as the user sees them.
    async fn shown(&self) -> Vec<String> {
        let account = self.account;
        let read = self
            .store
            .read(move |tx| folder_changes::shown(tx, account));
        let shown = read.await.unwrap();
        let mut names: Vec<_> = shown.iter().map(|item| item.levels.join("/")).collect();
        names.sort();
        names
    }

    /// Waits until a folder has these messages, here and on the server.
    async fn has(&self, name: &'static str, expected: &[u32]) {
        let reached = async {
            while self.local_numbers(name).await != expected {
                sleep(Duration::from_millis(5)).await;
            }
        };
        let _ = timeout(PATIENCE, reached).await;
        assert_eq!(self.numbers(name).await, expected, "{name}");
    }

    async fn folder_failures(&self) -> Vec<FolderFailure> {
        let read = self.store.read(folder_changes::failures);
        read.await.unwrap()
    }
}

/// The names of the folders in every test of these, besides those that it adds.
const USUAL: [&str; 3] = ["Archive", "INBOX", "Trash"];

fn with_usual(names: &[&str]) -> Vec<String> {
    let mut all: Vec<_> = names.iter().chain(&USUAL).map(|&n| n.to_owned()).collect();
    all.sort();
    all
}

#[tokio::test]
async fn folders_are_created_renamed_and_deleted() {
    for capabilities in CAPABILITIES {
        let fixture = Fixture::with_folders(capabilities).await;
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);

        // Everything can be used at once.
        let create = engine.create_folder(fixture.account, Some(work), "Café");
        let cafe = create.await.unwrap();
        let [one, two] = [fixture.message(1).await, fixture.message(2).await];
        engine.move_to(&[one], &[inbox], cafe).await.unwrap();
        engine.rename_folder(work, "日本語").await.unwrap();
        engine.move_to(&[two], &[inbox], work).await.unwrap();
        let expected = with_usual(&["日本語", "日本語/Café"]);
        assert_eq!(fixture.shown().await, expected);
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.shown().await, expected);
        let server = with_usual(&["&ZeVnLIqe-", "&ZeVnLIqe-/Caf&AOk-"]);
        assert_eq!(fixture.folders.names(), server, "{capabilities}");
        fixture.has("&ZeVnLIqe-/Caf&AOk-", &[1]).await;
        fixture.has("&ZeVnLIqe-", &[2]).await;
        let subscribed = fixture.folders.subscribed.lock().unwrap().clone();
        let expected = ["&ZeVnLIqe-", "&ZeVnLIqe-/Caf&AOk-"];
        assert!(subscribed.iter().eq(&expected), "{subscribed:?}");

        // Messages that are not known here yet are not lost either.
        fixture.folders.add("&ZeVnLIqe-", Mail::new(7));
        engine.delete_folder(work, false).await.unwrap();
        assert_eq!(fixture.shown().await, USUAL);
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.folders.names(), USUAL);
        fixture.has("Trash", &[1, 2, 7]).await;
        fixture.has("INBOX", &[3, 4, 5]).await;
        assert_eq!(fixture.message(1).await, one, "it was recognized");
        assert_eq!(*fixture.folders.lost.lock().unwrap(), 0);
        assert!(fixture.folders.subscribed.lock().unwrap().is_empty());
        assert!(fixture.folder_failures().await.is_empty());

        engine.sync_now(fixture.account);
        fixture.server.received("LIST", 2).await;
        reaches(&engine, fixture.account, Status::UpToDate).await;
        assert_eq!(fixture.shown().await, USUAL);
    }
}

/// Whichever command it happens in, nothing is lost and nothing is there twice. One test for each
/// kind of server, because there are many cases.
mod changes_of_folders_survive_lost_answers {
    use super::*;

    #[tokio::test]
    async fn with_all_extensions() {
        survive_lost_answers(CAPABILITIES[0], false).await;
    }

    #[tokio::test]
    async fn without_move() {
        survive_lost_answers(CAPABILITIES[1], false).await;
    }

    #[tokio::test]
    async fn without_extensions() {
        survive_lost_answers(CAPABILITIES[2], false).await;
    }

    #[tokio::test]
    async fn to_another_place_with_all_extensions() {
        survive_lost_answers(CAPABILITIES[0], true).await;
    }

    #[tokio::test]
    async fn to_another_place_without_move() {
        survive_lost_answers(CAPABILITIES[1], true).await;
    }

    #[tokio::test]
    async fn to_another_place_without_extensions() {
        survive_lost_answers(CAPABILITIES[2], true).await;
    }
}

async fn survive_lost_answers(capabilities: &'static str, is_moved: bool) {
    // With all of them at once, a slow computer does not answer the engine in time.
    const AT_ONCE: usize = 6;

    let mut cases = JoinSet::new();
    for command in [
        "CREATE",
        "RENAME",
        "DELETE",
        "SUBSCRIBE",
        "UID MOVE",
        "UID COPY",
        "UID STORE",
        "UID EXPUNGE",
        "EXPUNGE",
    ] {
        for arrives in [true, false] {
            for is_renamed in [true, false] {
                let case = Case {
                    capabilities,
                    command,
                    arrives,
                    is_renamed,
                    is_moved,
                };
                if cases.len() == AT_ONCE {
                    cases.join_next().await.unwrap().unwrap();
                }
                cases.spawn(survives_lost_answer(case));
            }
        }
    }
    cases.join_all().await;
}

#[derive(Clone, Copy, Debug)]
struct Case {
    capabilities: &'static str,
    /// The first of these has no answer.
    command: &'static str,
    arrives: bool,
    /// Somebody else renames the folder before the engine is back.
    is_renamed: bool,
    /// The folder is moved into one that is new, and the one in it to the top.
    is_moved: bool,
}

async fn survives_lost_answer(case: Case) {
    let mut fixture = Fixture::with_folders(case.capabilities).await;
    fixture.sync = fixture.sync.change_pause(Duration::ZERO);
    for number in 11..=13 {
        fixture.folders.add("Work", Mail::new(number));
    }
    // If it is empty when it is renamed, only this tells that it is the same.
    fixture.folders.all().get_mut("Work").unwrap().uid_validity = 7;
    if case.is_moved {
        fixture.folders.organize(r#"CREATE "Work/Sub""#);
        fixture.folders.add("Work/Sub", Mail::new(21));
        fixture
            .folders
            .all()
            .get_mut("Work/Sub")
            .unwrap()
            .uid_validity = 8;
    }
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let folders = fixture.folders.clone();
    fixture.server.once_with(case.command, move |command| {
        if case.arrives {
            let _ = match command {
                _ if command.contains("EXPUNGE") => folders.expunge(command),
                _ if command.contains("STORE") => folders.store(command),
                _ if command.starts_with("UID") => folders.relocate(command),
                _ => folders.organize(command),
            };
        }
        if case.is_renamed {
            for name in ["Work", "Old", "Archive/B/Old"] {
                folders.organize(&format!(r#"RENAME "{name}" "Else""#));
            }
        }
        vec![Step::Disconnect]
    });
    let archive = fixture.folder("Archive").await;
    let work = fixture.folder("Work").await;
    let create = engine.create_folder(fixture.account, Some(archive), "A");
    let new = create.await.unwrap();
    engine.rename_folder(new, "B").await.unwrap();
    engine.rename_folder(work, "Old").await.unwrap();
    let mut inner = None;
    if case.is_moved {
        let sub = fixture.folder_in_work().await;
        engine.relocate_folder(work, Some(new)).await.unwrap();
        engine.relocate_folder(sub, None).await.unwrap();
        inner = Some((sub, fixture.placement(21).await));
    }
    engine.delete_folder(work, false).await.unwrap();
    fixture.is_settled(&engine).await;

    let mut expected = vec!["Archive/B"];
    if let Some((sub, placement)) = inner {
        expected.push("Sub");
        assert_eq!(fixture.folder("Sub").await, sub, "{case:?}");
        assert_eq!(fixture.placement(21).await, placement, "{case:?}");
        fixture.has("Sub", &[21]).await;
    }
    let expected = with_usual(&expected);
    assert_eq!(fixture.folders.names(), expected, "{case:?}");
    assert_eq!(fixture.shown().await, expected, "{case:?}");
    assert_eq!(fixture.folder("Archive/B").await, new, "{case:?}");
    fixture.has("Trash", &[11, 12, 13]).await;
    assert_eq!(*fixture.folders.lost.lock().unwrap(), 0, "{case:?}");
    assert!(fixture.folder_failures().await.is_empty(), "{case:?}");
}

impl Fixture {
    /// The folder `Sub`, wherever it is at the moment.
    async fn folder_in_work(&self) -> i64 {
        let read = self.store.read(|tx| {
            let id = "SELECT id FROM folders WHERE remote_name LIKE '%Sub'";
            Ok(tx.query_row(id, [], |row| row.get(0))?)
        });
        read.await.unwrap()
    }

    /// The place of the message with this number. It is another one if the folder was fetched again.
    async fn placement(&self, number: u32) -> i64 {
        let read = self.store.read(move |tx| {
            let id = "SELECT p.id FROM placements p JOIN messages m ON m.id = message_id
                      WHERE subject = ?1";
            Ok(tx.query_row(id, [format!("Message {number}")], |row| row.get(0))?)
        });
        read.await.unwrap()
    }
}

/// While there is no connection, and with many messages that do not have to be fetched again.
#[tokio::test]
async fn folders_are_moved_with_their_messages() {
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    fixture.folders.organize(r#"CREATE "Work/Café &- Büro""#);
    fixture.folders.organize(r#"CREATE "Work/Sub""#);
    fixture.folders.organize(r#"CREATE "Work/Sub/A""#);
    for number in 1001..=4000 {
        fixture.folders.add("Work", Mail::new(number));
    }
    for number in 4001..=5000 {
        fixture.folders.add("Work/Sub/A", Mail::new(number));
    }
    let engine = fixture.start(QUIET);
    // First, because this waits as long as more of them arrive.
    fixture.has_messages(4005).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let reconnect = fixture.cut_off();
    let engine = fixture.start(QUIET);
    let (archive, work) = (
        fixture.folder("Archive").await,
        fixture.folder("Work").await,
    );
    let (sub, inner) = (
        fixture.folder("Work/Sub").await,
        fixture.folder("Work/Sub/A").await,
    );
    let ids = "SELECT sum(id * uid % 1000003) % 1000003 FROM placements";
    let before = fixture.count(ids).await;
    let new = engine.create_folder(fixture.account, Some(archive), "é");
    let new = new.await.unwrap();
    engine.relocate_folder(work, Some(new)).await.unwrap();
    engine.relocate_folder(sub, None).await.unwrap();
    engine.rename_folder(work, "Old").await.unwrap();
    let shown = with_usual(&["Archive/é", "Archive/é/Old", "Archive/é/Old/Café & Büro"]);
    let mut shown: Vec<_> = shown
        .into_iter()
        .chain(["Sub".into(), "Sub/A".into()])
        .collect();
    shown.sort();
    assert_eq!(fixture.shown().await, shown);
    let before_connecting = fixture.server.commands().len();
    reconnect();
    fixture.is_settled(&engine).await;
    assert_eq!(fixture.shown().await, shown);
    let server = with_usual(&[
        "Archive/&AOk-",
        "Archive/&AOk-/Old",
        "Archive/&AOk-/Old/Café &- Büro",
        "Sub",
        "Sub/A",
    ]);
    assert_eq!(fixture.folders.names(), server);
    assert_eq!(fixture.folder("Archive/&AOk-/Old").await, work);
    assert_eq!(fixture.folder("Sub/A").await, inner);
    assert_eq!(fixture.count(ids).await, before);
    let commands = fixture.server.commands().split_off(before_connecting);
    let mut fetched = commands.iter().filter(|c| c.contains("HEADER"));
    assert!(fetched.next().is_none(), "{fetched:?}");
}

/// What somebody else has done to the folder or to its new place while the move was waiting.
#[tokio::test]
async fn moves_of_folders_meet_changes_of_others() {
    for (changes, expected, error) in [
        // The folder has another name, and keeps it.
        (
            &[r#"RENAME "Work" "Old""#][..],
            &["Archive/Old", "Archive/Old/Sub"][..],
            None,
        ),
        // So has the place, where there is another folder in the meantime.
        (
            &[r#"RENAME "Other" "Else""#, r#"CREATE "Other""#],
            &["Archive/Work", "Archive/Work/Sub"],
            None,
        ),
        // It is in another folder already.
        (
            &[r#"RENAME "Work" "Other/Work""#],
            &["Archive/Work", "Archive/Work/Sub"],
            None,
        ),
        // It is where it should be.
        (
            &[r#"RENAME "Work" "Archive/Work""#],
            &["Archive/Work", "Archive/Work/Sub"],
            None,
        ),
        // The folder is gone.
        (&[r#"DELETE "Work/Sub""#, r#"DELETE "Work""#], &[], None),
        // There is one with the same name.
        (
            &[r#"CREATE "Archive/Work""#],
            &["Archive/Work", "Work", "Work/Sub"],
            Some("folder_exists"),
        ),
        // The place is gone.
        (
            &[r#"DELETE "Archive""#],
            &["Work", "Work/Sub"],
            Some("folder_unavailable"),
        ),
        // The place is in the folder.
        (
            &[r#"RENAME "Archive" "Work/Archive""#],
            &["Work", "Work/Archive", "Work/Sub"],
            Some("folder_unavailable"),
        ),
    ] {
        let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
        fixture.folders.organize(r#"CREATE "Work/Sub""#);
        fixture.folders.organize(r#"CREATE "Other""#);
        for (number, (name, uid_validity)) in
            [("Work", 7), ("Archive", 8), ("Other", 9), ("Work/Sub", 10)]
                .iter()
                .enumerate()
        {
            fixture
                .folders
                .add(name, Mail::new(11 + u32::try_from(number).unwrap()));
            let mut folders = fixture.folders.all();
            folders.get_mut(*name).unwrap().uid_validity = *uid_validity;
        }
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        engine.stop().await;
        let reconnect = fixture.cut_off();
        let engine = fixture.start(QUIET);
        let (archive, work) = (
            fixture.folder("Archive").await,
            fixture.folder("Work").await,
        );
        engine.relocate_folder(work, Some(archive)).await.unwrap();
        for change in changes {
            if let Some(name) = change.strip_prefix("DELETE ") {
                fixture.folders.all().remove(name.trim_matches('"'));
                continue;
            }
            let steps = fixture.folders.organize(change);
            assert!(format!("{steps:?}").contains("OK done"), "{steps:?}");
        }
        reconnect();
        fixture.is_settled(&engine).await;
        let server = fixture.folders.names();
        let about = |name: &&String| name.contains("Work") || name.contains("Old");
        let found: Vec<_> = server.iter().filter(about).collect();
        assert_eq!(found, expected, "{changes:?}");
        assert_eq!(fixture.shown().await, server, "{changes:?}");
        let failures = fixture.folder_failures().await;
        let errors: Vec<_> = failures.iter().filter_map(|f| f.error.as_deref()).collect();
        assert_eq!(errors, Vec::from_iter(error), "{changes:?}");
    }
}

#[tokio::test]
async fn changes_of_folders_without_a_connection_are_sent_later() {
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let reconnect = fixture.cut_off();
    let engine = fixture.start(QUIET);
    let work = fixture.folder("Work").await;
    let inbox = fixture.folder("INBOX").await;
    let ids = [fixture.message(1).await, fixture.message(2).await];
    let new = engine.create_folder(fixture.account, None, "New");
    let new = new.await.unwrap();
    engine.move_to(&ids, &[inbox], new).await.unwrap();
    engine.rename_folder(work, "Old").await.unwrap();
    // The name is free again.
    let again = engine.create_folder(fixture.account, Some(new), "Work");
    let again = again.await.unwrap();
    engine.move_to(&ids[..1], &[new], again).await.unwrap();
    let expected = with_usual(&["New", "New/Work", "Old"]);
    assert_eq!(fixture.shown().await, expected);
    engine.stop().await;

    // Meanwhile, somebody else has put a message and a folder there.
    fixture.folders.add("Work", Mail::new(9));
    fixture.folders.organize(r#"CREATE "Work/Theirs""#);
    reconnect();
    let engine = fixture.start(QUIET);
    fixture.is_settled(&engine).await;
    let expected = with_usual(&["New", "New/Work", "Old", "Old/Theirs"]);
    engine.sync_now(fixture.account);
    fixture.reaches("SELECT count(*) FROM folders", 7).await;
    assert_eq!(fixture.folders.names(), expected);
    assert_eq!(fixture.shown().await, expected);
    fixture.has("New/Work", &[1]).await;
    fixture.has("New", &[2]).await;
    fixture.has("Old", &[9]).await;
}

#[tokio::test]
async fn refused_changes_of_folders_are_undone_and_reported() {
    for capabilities in CAPABILITIES {
        let fixture = Fixture::with_folders(capabilities).await;
        fixture.folders.add("Work", Mail::new(9));
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
        for command in ["CREATE", "RENAME", "DELETE"] {
            fixture
                .server
                .once(command, [Step::finish("NO [NOPERM] no")]);
        }
        let usual = with_usual(&["Work"]);

        let new = engine.create_folder(fixture.account, None, "New");
        let new = new.await.unwrap();
        let one = fixture.message(1).await;
        engine.move_to(&[one], &[inbox], new).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.shown().await, usual);
        fixture.has("INBOX", &[1, 2, 3, 4, 5]).await;
        let failures = fixture.failures().await;
        assert_eq!(failures.len(), 1, "the message could not be moved");
        fixture
            .store
            .write(move |tx| mail_store::operations::dismiss(tx, failures[0].id))
            .await
            .unwrap();

        engine.rename_folder(work, "Old").await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.shown().await, usual);
        fixture
            .server
            .once("RENAME", [Step::finish("NO [NOPERM] no")]);
        let archive = fixture.folder("Archive").await;
        engine.relocate_folder(work, Some(archive)).await.unwrap();
        let moved = with_usual(&["Archive/Work"]);
        assert_eq!(fixture.shown().await, moved);
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.shown().await, usual);
        assert_eq!(fixture.folders.names(), usual);

        // The messages have moved already. They can be moved back.
        engine.delete_folder(work, false).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.shown().await, usual);
        fixture.has("Work", &[]).await;
        fixture.has("Trash", &[9]).await;

        let failures = fixture.folder_failures().await;
        let names: Vec<_> = failures.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["New", "Work", "Work"]);
        assert!(
            failures
                .iter()
                .all(|f| f.error.as_deref() == Some("server_error"))
        );
        for failure in failures {
            engine.retry(failure.id).await.unwrap();
        }
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.folders.names(), with_usual(&["New"]));
        assert!(fixture.folder_failures().await.is_empty());
    }
}

#[tokio::test]
async fn deleting_a_folder_never_loses_messages_unasked() {
    // Without a trash, the user has to agree.
    let folders = [
        ("INBOX", FakeFolder::new([])),
        ("Work", FakeFolder::new(1..=3)),
    ];
    let fixture = Fixture::with(folders).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let work = fixture.folder("Work").await;
    let error = engine.delete_folder(work, false).await.unwrap_err();
    assert!(matches!(error, Error::NotConfirmed));
    engine.delete_folder(work, true).await.unwrap();
    fixture.is_settled(&engine).await;
    assert_eq!(fixture.folders.names(), ["INBOX"]);
    // The content is only removed after all folders were checked.
    engine.sync_now(fixture.account);
    fixture.reaches("SELECT count(*) FROM messages", 0).await;

    // The trash was deleted after the user was told that the messages go there.
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    fixture.folders.add("Work", Mail::new(9));
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let work = fixture.folder("Work").await;
    let delete = fixture
        .store
        .write(move |tx| folder_changes::delete(tx, work, false, 0));
    delete.await.unwrap().unwrap();
    fixture
        .store
        .write(|tx| Ok(tx.execute("DELETE FROM folders WHERE role = 'trash'", [])?))
        .await
        .unwrap();
    fixture.folders.all().remove("Trash");
    let engine = fixture.start(QUIET);
    fixture.is_settled(&engine).await;
    fixture.has("Work", &[9]).await;
    let failures = fixture.folder_failures().await;
    assert_eq!(failures[0].error.as_deref(), Some("folder_unavailable"));

    // New messages arrive faster than they can be moved.
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    fixture.folders.add("Work", Mail::new(9));
    let folders = fixture.folders.clone();
    fixture.server.always_with("UID MOVE", move |command| {
        let steps = folders.relocate(command);
        folders.add("Work", Mail::new(9));
        steps
    });
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let work = fixture.folder("Work").await;
    engine.delete_folder(work, false).await.unwrap();
    fixture.is_settled(&engine).await;
    assert_eq!(*fixture.folders.lost.lock().unwrap(), 0);
    let failures = fixture.folder_failures().await;
    assert_eq!(failures[0].error.as_deref(), Some("folder_not_empty"));
    assert_eq!(fixture.shown().await, with_usual(&["Work"]));
}

/// At Gmail, folders are labels, and deleting one does not touch the messages.
#[tokio::test]
async fn deleting_a_label_keeps_the_messages() {
    let gmail = |numbers: std::ops::RangeInclusive<u32>| {
        let mut folder = FakeFolder::new(numbers);
        for (uid, mail) in &mut folder.mails {
            mail.gmail_id = Some(u64::from(*uid));
        }
        folder
    };
    let all = FakeFolder {
        attributes: r"\All",
        ..gmail(1..=3)
    };
    let trash = FakeFolder {
        attributes: r"\Trash",
        ..FakeFolder::new([])
    };
    let folders = [
        ("INBOX", FakeFolder::new([])),
        ("All", all),
        ("Label", gmail(1..=2)),
        ("Trash", trash),
    ];
    let fixture = Fixture::with(folders).await;
    fixture
        .server
        .set_capabilities("IMAP4rev1 MOVE UIDPLUS X-GM-EXT-1");
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let label = fixture.folder("Label").await;
    engine.delete_folder(label, false).await.unwrap();
    fixture.is_settled(&engine).await;
    assert_eq!(fixture.folders.names(), ["All", "INBOX", "Trash"]);
    fixture.has("All", &[1, 2, 3]).await;
    fixture.has("Trash", &[]).await;
}

/// Folders that somebody else renames while changes wait for them.
impl Fixture {
    /// `Work` has the messages 11 to 14, and `Work/A` 21 and 22.
    async fn with_work(capabilities: &str) -> Self {
        let fixture = Self::with_folders(capabilities).await;
        fixture.folders.organize(r#"CREATE "Work/A""#);
        for number in 11..=14 {
            fixture.folders.add("Work", Mail::new(number));
        }
        for number in 21..=22 {
            fixture.folders.add("Work/A", Mail::new(number));
        }
        fixture
    }

    fn rename_elsewhere(&self, from: &str, to: &str) {
        let steps = self.folders.organize(&format!(r#"RENAME "{from}" "{to}""#));
        assert!(format!("{steps:?}").contains("OK done"), "{steps:?}");
    }

    /// Changes everything that can be changed about `Work` and what is in it.
    async fn change_work(&self, engine: &Engine) {
        let (inbox, work) = (self.folder("INBOX").await, self.folder("Work").await);
        let (archive, inner) = (self.folder("Archive").await, self.folder("Work/A").await);
        let [one, two] = [self.message(1).await, self.message(2).await];
        engine.move_to(&[one], &[inbox], work).await.unwrap();
        let moved = self.message(11).await;
        engine.move_to(&[moved], &[work], archive).await.unwrap();
        let marked = self.message(12).await;
        engine.set_flag(&[marked], Flag::Seen, true).await.unwrap();
        let deleted = self.message(13).await;
        engine.delete(&[deleted], &[work], false).await.unwrap();
        let new = engine.create_folder(self.account, Some(work), "New");
        let new = new.await.unwrap();
        engine.move_to(&[two], &[inbox], new).await.unwrap();
        engine.rename_folder(inner, "B").await.unwrap();
    }

    async fn has_changed_old(&self, case: &str) {
        self.has("INBOX", &[3, 4, 5]).await;
        self.has("Old", &[1, 12, 14]).await;
        self.has("Old/B", &[21, 22]).await;
        self.has("Old/New", &[2]).await;
        self.has("Archive", &[11]).await;
        self.has("Trash", &[13]).await;
        assert_eq!(self.folders.flags("Old", 2), r"\Seen", "{case}");
        assert!(self.failures().await.is_empty(), "{case}");
        assert!(self.folder_failures().await.is_empty(), "{case}");
    }
}

#[tokio::test]
async fn changes_follow_folders_that_were_renamed_while_offline() {
    for capabilities in CAPABILITIES {
        for is_name_used_again in [false, true] {
            let fixture = Fixture::with_work(capabilities).await;
            let engine = fixture.start(QUIET);
            reaches(&engine, fixture.account, Status::UpToDate).await;
            let work = fixture.folder("Work").await;
            let known = "SELECT p.id FROM placements p JOIN messages m ON m.id = message_id
                         WHERE subject = 'Message 14'";
            let untouched = fixture.count(known).await;
            engine.stop().await;
            let reconnect = fixture.cut_off();
            let engine = fixture.start(QUIET);
            fixture.change_work(&engine).await;
            engine.stop().await;

            fixture.rename_elsewhere("Work", "Old");
            let mut expected = vec!["Old", "Old/B", "Old/New"];
            if is_name_used_again {
                fixture.folders.organize(r#"CREATE "Work""#);
                fixture.folders.add("Work", Mail::new(31));
                expected.push("Work");
            }
            reconnect();
            let engine = fixture.start(QUIET);
            fixture.is_settled(&engine).await;
            let case = format!("{capabilities}, {is_name_used_again}");
            fixture.has_changed_old(&case).await;
            assert_eq!(fixture.folder("Old").await, work, "{case}");
            assert_eq!(fixture.folders.names(), with_usual(&expected), "{case}");
            assert_eq!(fixture.shown().await, with_usual(&expected), "{case}");
            if is_name_used_again {
                fixture.has("Work", &[31]).await;
            }
            // Nothing had to be fetched again.
            assert_eq!(fixture.count(known).await, untouched, "{case}");
        }
    }
}

/// Nobody knows whether the messages have moved, and the folder has another name.
#[tokio::test]
async fn moves_survive_lost_answers_and_renamed_folders() {
    for capabilities in CAPABILITIES {
        for command in [
            "UID MOVE",
            "UID COPY",
            "UID STORE",
            "UID EXPUNGE",
            "EXPUNGE",
        ] {
            for arrives in [true, false] {
                let mut fixture = Fixture::with_work(capabilities).await;
                fixture.sync = fixture.sync.change_pause(Duration::ZERO);
                let engine = fixture.start(QUIET);
                reaches(&engine, fixture.account, Status::UpToDate).await;
                let folders = fixture.folders.clone();
                fixture.server.once_with(command, move |command| {
                    if arrives {
                        let _ = match command {
                            _ if command.contains("EXPUNGE") => folders.expunge(command),
                            _ if command.contains("STORE") => folders.store(command),
                            _ => folders.relocate(command),
                        };
                    }
                    folders.organize(r#"RENAME "Work" "Old""#);
                    vec![Step::Disconnect]
                });
                let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
                let archive = fixture.folder("Archive").await;
                let [one, two] = [fixture.message(1).await, fixture.message(2).await];
                let eleven = fixture.message(11).await;
                engine.move_to(&[one, two], &[inbox], work).await.unwrap();
                engine.move_to(&[eleven], &[work], archive).await.unwrap();
                fixture.is_settled(&engine).await;
                // It does not happen with every combination.
                let is_renamed = fixture.folders.names().contains(&"Old".to_owned());
                let name = if is_renamed { "Old" } else { "Work" };
                fixture.has("INBOX", &[3, 4, 5]).await;
                fixture.has(name, &[1, 2, 12, 13, 14]).await;
                fixture.has("Archive", &[11]).await;
                let case = format!("{capabilities}, {command}, {arrives}");
                assert_eq!(fixture.folder(name).await, work, "{case}");
                assert!(fixture.failures().await.is_empty(), "{case}");
            }
        }
    }
}

/// Here, the engine only notices it when the server refuses something.
#[tokio::test]
async fn changes_follow_folders_that_were_renamed_while_connected() {
    for capabilities in CAPABILITIES {
        let fixture = Fixture::with_work(capabilities).await;
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
        let one = fixture.message(1).await;

        // Into it, out of it, and the folder itself.
        fixture.rename_elsewhere("Work", "X");
        engine.move_to(&[one], &[inbox], work).await.unwrap();
        fixture.is_settled(&engine).await;
        fixture.has("X", &[1, 11, 12, 13, 14]).await;
        fixture.rename_elsewhere("X", "Y");
        engine.move_to(&[one], &[work], inbox).await.unwrap();
        fixture.is_settled(&engine).await;
        fixture.has("Y", &[11, 12, 13, 14]).await;
        fixture.rename_elsewhere("Y", "Work");
        engine.sync_now(fixture.account);
        let known = "SELECT count(*) FROM folders WHERE remote_name = 'Work/A'";
        fixture.reaches(known, 1).await;
        reaches(&engine, fixture.account, Status::UpToDate).await;
        fixture.rename_elsewhere("Work", "Old");
        fixture.change_work(&engine).await;
        fixture.is_settled(&engine).await;
        fixture.has_changed_old(capabilities).await;
        fixture.rename_elsewhere("Old", "Z");
        engine.delete_folder(work, false).await.unwrap();
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.folders.names(), USUAL, "{capabilities}");
        fixture.has("Trash", &[1, 2, 12, 13, 14, 21, 22]).await;
        assert_eq!(*fixture.folders.lost.lock().unwrap(), 0);
    }
}

/// Gmail creates a label when messages are moved to a name that does not exist.
#[tokio::test]
async fn old_names_are_not_sent() {
    const LIFETIME: Duration = Duration::from_millis(300);

    for capabilities in CAPABILITIES {
        let mut fixture = Fixture::with_work(capabilities).await;
        fixture.sync = fixture.sync.list_lifetime(LIFETIME);
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
        let one = fixture.message(1).await;
        fixture.rename_elsewhere("Work", "Old");
        sleep(LIFETIME * 2).await;
        engine.move_to(&[one], &[inbox], work).await.unwrap();
        fixture.is_settled(&engine).await;
        fixture.has("Old", &[1, 11, 12, 13, 14]).await;
        let commands = fixture.server.commands();
        let has_old = |command: &String| {
            (command.starts_with("UID MOVE") || command.starts_with("UID COPY"))
                && command.ends_with(r#""Work""#)
        };
        assert!(!commands.iter().any(has_old), "{commands:#?}");
    }
}

/// Deleting a folder must never hit another one that only looks similar in the list.
#[tokio::test]
async fn new_folders_are_not_mistaken_for_renamed_ones() {
    // Every folder has the same UIDVALIDITY here, and the same UIDs.
    let other = |numbers: std::ops::RangeInclusive<u32>| {
        let mut folder = FakeFolder::new([]);
        for number in numbers {
            folder.add(Mail {
                date: "02-Jan-2024 00:00:00 +0000",
                ..Mail::new(number)
            });
        }
        folder
    };
    for (count, other) in [(4, other(41..=44)), (0, FakeFolder::new([]))] {
        let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
        for number in 11..11 + count {
            fixture.folders.add("Work", Mail::new(number));
        }
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        engine.stop().await;
        let reconnect = fixture.cut_off();
        let engine = fixture.start(QUIET);
        let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
        let one = fixture.message(1).await;
        engine.move_to(&[one], &[inbox], work).await.unwrap();
        engine.delete_folder(work, false).await.unwrap();
        engine.stop().await;

        fixture.folders.all().remove("Work");
        let expected = other.mails.len();
        fixture.folders.all().insert("Other".to_owned(), other);
        reconnect();
        let engine = fixture.start(QUIET);
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.folders.names(), with_usual(&["Other"]));
        assert_eq!(fixture.shown().await, with_usual(&["Other"]));
        assert_eq!(fixture.folders.numbers("Other").len(), expected);
        // The folder that it was moved to is gone, so it stays, and the user is told.
        fixture.has("INBOX", &[1, 2, 3, 4, 5]).await;
        let failures = fixture.failures().await;
        assert_eq!(failures[0].error.as_deref(), Some("folder_unavailable"));
    }
}

/// Without messages to compare, a UIDVALIDITY that no other folder has is enough.
#[tokio::test]
async fn empty_folders_are_recognized_too() {
    let fixture = Fixture::with_folders(CAPABILITIES[0]).await;
    fixture.folders.all().get_mut("Work").unwrap().uid_validity = 7;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
    fixture.rename_elsewhere("Work", "Old");
    let one = fixture.message(1).await;
    engine.move_to(&[one], &[inbox], work).await.unwrap();
    fixture.is_settled(&engine).await;
    fixture.has("Old", &[1]).await;
    assert_eq!(fixture.folder("Old").await, work);
    assert!(fixture.failures().await.is_empty());
}

/// Somebody else has given another folder the name that the user has chosen.
#[tokio::test]
async fn names_that_somebody_else_has_taken_are_reported() {
    let fixture = Fixture::with_work(CAPABILITIES[0]).await;
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    engine.stop().await;
    let reconnect = fixture.cut_off();
    let engine = fixture.start(QUIET);
    let (inbox, work) = (fixture.folder("INBOX").await, fixture.folder("Work").await);
    let [one, two] = [fixture.message(1).await, fixture.message(2).await];
    engine.move_to(&[one], &[inbox], work).await.unwrap();
    let new = engine.create_folder(fixture.account, None, "New");
    let new = new.await.unwrap();
    engine.move_to(&[two], &[inbox], new).await.unwrap();
    engine.stop().await;

    fixture.rename_elsewhere("Work", "New");
    reconnect();
    let engine = fixture.start(QUIET);
    fixture.is_settled(&engine).await;
    fixture.has("INBOX", &[2, 3, 4, 5]).await;
    fixture.has("New", &[1, 11, 12, 13, 14]).await;
    assert_eq!(fixture.folder("New").await, work);
    assert_eq!(fixture.shown().await, with_usual(&["New", "New/A"]));
    assert_eq!(fixture.folder_failures().await.len(), 1);
    assert_eq!(fixture.failures().await.len(), 1);
}

const EMPTYING: &str = "SELECT (SELECT count(*) FROM operations WHERE state <> 'failed')
    + (SELECT count(*) FROM settings WHERE key LIKE 'empty.%')";

fn bin(numbers: impl IntoIterator<Item = u32>, attributes: &'static str) -> FakeFolder {
    let mut folder = FakeFolder {
        attributes,
        ..FakeFolder::new([])
    };
    numbers
        .into_iter()
        .for_each(|number| folder.add(Mail::new(number)));
    folder
}

async fn empty(engine: &Engine, folder: i64) -> usize {
    let (question, contents) = engine.ask_empty(folder).await.unwrap();
    engine.empty(question).await.unwrap();
    contents.placements.len()
}

/// Without a connection, over a restart, and also what was only planned when the process ended.
#[tokio::test]
async fn folders_are_emptied_after_the_process_has_ended() {
    for capabilities in CAPABILITIES {
        let mut fixture = Fixture::with([
            ("INBOX", FakeFolder::new([1, 2])),
            ("Spam", bin(10..=19, r"\Junk")),
            ("Trash", bin([1, 20, 21, 22, 23], r"\Trash")),
            ("Work", bin([10], "")),
        ])
        .await;
        fixture.server.set_capabilities(capabilities);
        fixture.sync = fixture.sync.batch_size(4);
        // Another program has marked this one, and may change its mind.
        fixture.folders.all().get_mut("Spam").unwrap().add(Mail {
            flags: r"\Deleted".to_owned(),
            ..Mail::new(30)
        });
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        engine.stop().await;
        drop(engine);
        let reconnect = fixture.cut_off();
        let (spam, trash) = (fixture.folder("Spam").await, fixture.folder("Trash").await);
        let marked = fixture.message(30).await;
        let inbox = fixture.folder("INBOX").await;

        let engine = fixture.start(QUIET);
        let Err(Error::FolderUnavailable) = engine.ask_empty(inbox).await else {
            panic!("the inbox can be emptied");
        };
        let (old, _) = engine.ask_empty(spam).await.unwrap();
        let (question, contents) = engine.ask_empty(trash).await.unwrap();
        assert_eq!(contents.placements.len(), 5);
        for wrong in [old, question + 1] {
            let Err(Error::Cancelled) = engine.empty(wrong).await else {
                panic!("answered another question");
            };
        }
        let Err(Error::Cancelled) = engine.read_all(question).await else {
            panic!("another kind of question");
        };
        engine.empty(question).await.unwrap();
        let Err(Error::Cancelled) = engine.empty(question).await else {
            panic!("answered twice");
        };
        fixture
            .reaches("SELECT message_count FROM folders WHERE role = 'trash'", 0)
            .await;
        engine.stop().await;
        drop(engine);
        // The process ends right after the user has agreed.
        let plan = fixture.store.write(move |tx| {
            let mut contents = mail_store::emptying::contents(tx, spam)?.unwrap();
            let kept = "SELECT id FROM placements WHERE message_id = ?1";
            let kept: i64 = tx.query_row(kept, [marked], |row| row.get(0))?;
            contents.placements.retain(|id| *id != kept);
            mail_store::emptying::plan(tx, &contents)
        });
        assert!(plan.await.unwrap());
        let engine = fixture.start(QUIET);
        fixture
            .reaches("SELECT message_count FROM folders WHERE role = 'junk'", 1)
            .await;
        engine.stop().await;
        drop(engine);
        assert!(fixture.sent().is_empty(), "{capabilities}");

        // Before the server hears of it, another program saves one and adds others.
        {
            let mut folders = fixture.folders.all();
            let saved = folders.get_mut("Spam").unwrap().mails.remove(&3).unwrap();
            folders.get_mut("Work").unwrap().add(saved);
        }
        fixture.folders.add("Spam", Mail::new(40));
        fixture.folders.add("Trash", Mail::new(41));
        reconnect();
        let engine = fixture.start(QUIET);
        fixture.reaches(EMPTYING, 0).await;
        fixture.is_settled(&engine).await;
        assert_eq!(fixture.numbers("Spam").await, [30, 40], "{capabilities}");
        assert_eq!(fixture.numbers("Trash").await, [41], "{capabilities}");
        assert_eq!(fixture.numbers("INBOX").await, [1, 2], "{capabilities}");
        assert_eq!(fixture.numbers("Work").await, [10, 12], "{capabilities}");
        assert_eq!(fixture.folders.flags("Spam", 11), r"\Deleted");
        assert!(fixture.failures().await.is_empty());
    }
}

/// While hundreds of commands for a large folder are on their way, new mail and what the user does
/// come first.
#[tokio::test]
async fn emptying_gives_way_to_everything_else() {
    let fixture = Fixture::with([
        ("INBOX", FakeFolder::new([1, 2])),
        ("Trash", bin(100..=699, r"\Trash")),
    ])
    .await;
    fixture
        .server
        .set_capabilities("IMAP4rev1 IDLE MOVE UIDPLUS");
    let has_new = fixture.on_idle(change_reported());
    let engine = Arc::new(fixture.start(QUIET));
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let (inbox, trash) = (fixture.folder("INBOX").await, fixture.folder("Trash").await);
    let first = fixture.message(1).await;

    // The server is slow until both have happened.
    let (count, is_slow) = (AtomicUsize::new(0), Arc::new(Notify::new()));
    let (folders, slow) = (fixture.folders.clone(), is_slow.clone());
    fixture.server.always_with("UID EXPUNGE", move |command| {
        let mut steps = folders.expunge(command);
        if count.fetch_add(1, Ordering::Relaxed) == 2 {
            folders.add("INBOX", Mail::new(3));
            has_new.notify_one();
            steps.insert(0, Step::Until(slow.clone()));
        }
        steps
    });
    assert_eq!(empty(&engine, trash).await, 600);
    fixture.server.received("UID EXPUNGE", 3).await;
    engine.delete(&[first], &[inbox], false).await.unwrap();
    // The watcher has told the worker.
    fixture.server.received("IDLE", 2).await;
    is_slow.notify_one();
    fixture.reaches(EMPTYING, 0).await;
    fixture.is_settled(&engine).await;
    assert_eq!(fixture.numbers("INBOX").await, [2, 3]);
    assert_eq!(fixture.numbers("Trash").await, [1]);

    let commands = fixture.server.commands();
    let expunges_before = |wanted: &str| {
        let end = commands
            .iter()
            .rposition(|c| c.starts_with(wanted))
            .unwrap();
        let before = commands[..end].iter();
        before.filter(|c| c.starts_with("UID EXPUNGE")).count()
    };
    assert!(expunges_before("UID MOVE") <= 4, "{commands:#?}");
    let new = "UID FETCH 3 ";
    assert!(expunges_before(new) <= 6, "{commands:#?}");
    assert_eq!(expunges_before("UID EXPUNGE"), 59);
}

#[tokio::test]
async fn refused_emptying_is_undone_and_reported() {
    let fixture = Fixture::with([
        ("INBOX", FakeFolder::new([1])),
        ("Trash", bin(1..=25, r"\Trash")),
    ])
    .await;
    fixture.server.set_capabilities(CAPABILITIES[0]);
    let engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    let folders = fixture.folders.clone();
    fixture.server.always_with("UID STORE", move |command| {
        if command.contains("25") {
            return vec![Step::finish("NO [NOPERM] may not do this")];
        }
        folders.store(command)
    });
    let trash = fixture.folder("Trash").await;
    empty(&engine, trash).await;
    fixture.reaches(EMPTYING, 0).await;
    fixture.has("Trash", &[21, 22, 23, 24, 25]).await;
    let failures = fixture.failures().await;
    assert_eq!(failures.len(), 1);
    let expected = (Change::Delete { from: trash }, 5);
    assert_eq!((failures[0].change, failures[0].messages), expected);
}

/// The connection is lost in any command, whether the server has carried it out or not, and the
/// application may restart at that moment. Everything goes that should, and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn emptying_survives_lost_answers_and_restarts() {
    let mut runs = JoinSet::new();
    for capabilities in [
        "IMAP4rev1 MOVE UIDPLUS X-GM-EXT-1",
        CAPABILITIES[1],
        CAPABILITIES[2],
    ] {
        for command in ["UID MOVE", "UID STORE", "UID EXPUNGE", "EXPUNGE"] {
            let has = |name| capabilities.contains(name);
            let is_used = match command {
                "UID MOVE" => has("X-GM"),
                "UID EXPUNGE" => has("UIDPLUS"),
                "EXPUNGE" => !has("UIDPLUS"),
                _ => true,
            };
            for arrives in [true, false] {
                for times in [1, 3] {
                    for restarts in [true, false] {
                        if is_used {
                            let case = (capabilities, command, arrives, times, restarts);
                            runs.spawn(empty_with_lost_answers(case));
                        }
                    }
                }
            }
        }
    }
    while let Some(result) = runs.join_next().await {
        result.unwrap();
    }
}

async fn empty_with_lost_answers((capabilities, command, arrives, times, restarts): LostAnswers) {
    let case = format!("{capabilities}, {command}, {arrives}, {times}, {restarts}");
    let is_gmail = capabilities.contains("X-GM");
    let with = |numbers: &[u32], attributes: &'static str| {
        let mut folder = bin([], attributes);
        for &number in numbers {
            folder.add(Mail {
                gmail_id: is_gmail.then(|| number.into()),
                ..Mail::new(number)
            });
        }
        folder
    };
    let mut fixture = Fixture::with([
        ("INBOX", with(&[1], "")),
        ("All", with(&[1], if is_gmail { r"\All" } else { "" })),
        ("Spam", with(&[2, 3, 4, 5, 6], r"\Junk")),
        ("Trash", with(&[7, 8], r"\Trash")),
        ("Work", with(if is_gmail { &[] } else { &[3, 4] }, "")),
    ])
    .await;
    fixture.server.set_capabilities(capabilities);
    fixture.sync = fixture.sync.change_pause(Duration::ZERO).batch_size(2);
    fixture
        .folders
        .all()
        .get_mut("Trash")
        .unwrap()
        .set_flags(2, r"\Deleted");
    let mut engine = fixture.start(QUIET);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    for _ in 0..times {
        let folders = fixture.folders.clone();
        fixture.server.once_with(command, move |command| {
            if arrives {
                let _ = match command {
                    _ if command.contains("EXPUNGE") => folders.expunge(command),
                    _ if command.contains("STORE") => folders.store(command),
                    _ => folders.relocate(command),
                };
            }
            vec![Step::Disconnect]
        });
    }
    let spam = fixture.folder("Spam").await;
    assert_eq!(empty(&engine, spam).await, 5, "{case}");
    fixture
        .folders
        .add("Spam", with(&[9], "").mails.remove(&1).unwrap());
    fixture.server.received(command, 1).await;
    if restarts {
        engine.stop().await;
        engine = fixture.start(QUIET);
    }
    fixture.reaches(EMPTYING, 0).await;
    engine.sync_now(fixture.account);
    fixture.has("Spam", &[9]).await;
    fixture.is_settled(&engine).await;
    fixture.has("Trash", &[7, 8]).await;
    fixture.has("INBOX", &[1]).await;
    fixture
        .has("Work", if is_gmail { &[] } else { &[3, 4] })
        .await;
    assert!(fixture.failures().await.is_empty(), "{case}");
}

/// Mails that can be told apart by what the server says about them.
fn distinct(number: u32) -> Mail {
    let date = format!("{:02}-Jan-2024 00:00:00 +0000", number % 28 + 1);
    Mail {
        date: date.leak(),
        body: "x".repeat(number as usize),
        ..Mail::new(number)
    }
}

/// The trash gets another name, and another folder gets its name, with the same UIDVALIDITY and the
/// same UIDs. Or it only starts to count again. Only the messages go that the user has seen in the
/// trash.
#[tokio::test]
async fn emptying_does_not_touch_a_folder_that_has_replaced_the_trash() {
    for (is_replaced, validity) in [(true, 1), (true, 2), (false, 2)] {
        let with = |numbers: std::ops::RangeInclusive<u32>| {
            let mut folder = bin([], r"\Trash");
            numbers.for_each(|number| folder.add(distinct(number)));
            folder
        };
        let fixture =
            Fixture::with([("INBOX", FakeFolder::new([1])), ("Trash", with(10..=14))]).await;
        fixture.server.set_capabilities(CAPABILITIES[0]);
        let engine = fixture.start(QUIET);
        reaches(&engine, fixture.account, Status::UpToDate).await;
        engine.stop().await;
        let reconnect = fixture.cut_off();
        let engine = fixture.start(QUIET);
        let trash = fixture.folder("Trash").await;
        empty(&engine, trash).await;
        fixture.reaches("SELECT count(*) FROM departures", 5).await;
        engine.stop().await;

        {
            let mut folders = fixture.folders.all();
            let old = folders.remove("Trash").unwrap();
            let mut new = with(20..=24);
            new.uid_validity = validity;
            if is_replaced {
                folders.insert(
                    "Old".to_owned(),
                    FakeFolder {
                        attributes: "",
                        ..old
                    },
                );
            } else {
                // The same messages, under UIDs that others had before.
                old.mails.into_values().rev().for_each(|mail| new.add(mail));
                let uids = 1..=10;
                let mails = std::mem::take(&mut new.mails).into_values().rev();
                new.mails = uids.zip(mails).collect();
            }
            folders.insert("Trash".to_owned(), new);
        }
        reconnect();
        let engine = fixture.start(QUIET);
        fixture.reaches(EMPTYING, 0).await;
        fixture.is_settled(&engine).await;
        let case = format!("{is_replaced}, {validity}");
        assert_eq!(
            fixture.numbers("Trash").await,
            [20, 21, 22, 23, 24],
            "{case}"
        );
        if is_replaced && validity == 1 {
            // It cannot be told that this was the trash, so they stay.
            assert_eq!(fixture.numbers("Old").await, [10, 11, 12, 13, 14]);
        } else if is_replaced {
            assert!(fixture.numbers("Old").await.is_empty(), "{case}");
        }
    }
}
