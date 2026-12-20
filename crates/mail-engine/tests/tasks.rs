//! Account tasks against the fake server, with the failures that happen while an application runs
//! for days.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mail_engine::{
    Accounts, Connector, Engine, Intervals, OAuthClients, PasswordAccount, Provider, Server,
    Status, Statuses, Store, Sync, TlsMode, secrecy::SecretString,
};
use mail_test_server::{FakeServer, GREETING, Step};
use mailbox::{FakeFolder, Folders, Mail};
use support::Fixture as OAuthFixture;
use tempfile::TempDir;
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

/// Only reached if something is broken.
const PATIENCE: Duration = Duration::from_secs(20);
/// Longer than any test. What happens anyway does not depend on this interval.
const NEVER: Duration = Duration::from_hours(1);

/// Nothing happens by itself, and failures are retried quickly.
const QUIET: Intervals = Intervals {
    idle: NEVER,
    poll: NEVER,
    pass: NEVER,
    retry_first: Duration::from_millis(20),
    retry_max: Duration::from_millis(100),
    clock: NEVER,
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

impl Fixture {
    async fn new(inbox: FakeFolder) -> Self {
        let server = FakeServer::start().await;
        let folders = Folders::serve(&server, [("INBOX", inbox)]);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(mail_engine::MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
        let account = password_account(&server, "user@example.com");
        let password = SecretString::from("secret");
        let account = accounts.add_password(account, &password).await;
        let connector = Connector::trusting(server.authority())
            .unwrap()
            .answer_timeout(Duration::from_millis(500));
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

    fn start(&self, intervals: Intervals) -> Engine {
        Engine::start(self.accounts.clone(), self.sync.clone(), intervals)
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

    async fn messages(&self) -> u32 {
        self.count("SELECT count(*) FROM placements").await
    }

    async fn has_messages(&self, expected: u32) {
        let reached = async {
            while self.messages().await != expected {
                sleep(Duration::from_millis(5)).await;
            }
        };
        if timeout(PATIENCE, reached).await.is_err() {
            let found = self.messages().await;
            let commands = self.server.commands();
            panic!("{found} messages instead of {expected}: {commands:#?}");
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
        let engine = fixture.start(Intervals {
            poll: Duration::from_millis(50),
            ..QUIET
        });
        reaches(&engine, fixture.account, Status::UpToDate).await;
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
    let before = fixture.server.connections();
    let mut statuses = engine.statuses();
    let is_different = |all: &Statuses| all[&fixture.account] != offline;
    let changed = statuses.wait_for(is_different);
    let changed = timeout(Duration::from_millis(500), changed).await;
    assert!(changed.is_err(), "the status must not flicker");
    let attempts = fixture.server.connections() - before;
    // Two connections that wait at least 50 ms each once the pauses have grown.
    assert!((3..=25).contains(&attempts), "{attempts} attempts");

    online.store(true, Ordering::Relaxed);
    reaches(&engine, fixture.account, Status::UpToDate).await;
    fixture.has_messages(4).await;
}

/// The network goes away without closing anything.
#[tokio::test]
async fn half_open_connections_are_replaced() {
    let fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    fixture
        .server
        .once("IDLE", [Step::line("+ idling"), Step::Stall]);
    let engine = fixture.start(Intervals {
        idle: Duration::from_millis(100),
        ..QUIET
    });
    fixture.server.received("IDLE", 1).await;
    reaches(&engine, fixture.account, Status::UpToDate).await;
    // Nobody reports this one, but the new watcher looks for it.
    fixture.folders.add("INBOX", Mail::new(4));
    fixture.has_messages(4).await;

    // The same for the connection that does the work.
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
    let mut fixture = Fixture::new(FakeFolder::new(1..=3)).await;
    let connector = Connector::trusting(fixture.server.authority()).unwrap();
    fixture.sync = Sync::new(fixture.store.clone(), fixture.accounts.clone(), connector);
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
    let engine = fixture.start(QUIET);
    let failed = Status::Failed("server_error");
    reaches(&engine, fixture.account, failed).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(fixture.server.connections(), 1);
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

    engine.stop().await;
    // The server may still be busy with the last command.
    sleep(Duration::from_millis(200)).await;
    let commands = fixture.server.commands().len();
    sleep(Duration::from_millis(100)).await;
    assert_eq!(fixture.server.commands().len(), commands);
    // Nothing uses the database anymore.
    let Fixture {
        store,
        accounts,
        sync,
        ..
    } = fixture;
    drop((accounts, sync));
    assert!(Arc::into_inner(store).is_some());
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
        Engine::start(accounts, sync, QUIET)
    }

    fn logins(&self) -> Vec<String> {
        let mut commands = self.imap.commands();
        commands.retain(|command| command.starts_with("AUTHENTICATE"));
        commands
    }
}

/// Servers end sessions when the token expires, and do not accept it anymore.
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
    let engine = gmail.start();
    reaches(&engine, gmail.account, Status::LoginRequired).await;
    let connections = gmail.imap.connections();
    engine.sync_now(gmail.account);
    engine.reconnect();
    sleep(Duration::from_millis(300)).await;
    assert_eq!(gmail.imap.connections(), connections);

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
