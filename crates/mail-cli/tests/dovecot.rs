//! The soak test itself, against a real server.

use std::{fs, future::pending, sync::Arc, time::Duration};

use mail_cli::{
    audit::{Kind, audit},
    samples::{FOLDER, sample},
    soak::{Log, Options, add_samples, soak},
};
use mail_engine::{
    Accounts, Bodies, Connector, Engine, Intervals, MemorySecretStore, OAuthClients,
    PasswordAccount, Provider, Server, Store, Sync, TlsMode, secrecy::SecretString,
};
use mail_store::operations::{self, Flag};
use mail_test_server::{Dovecot, RawClient};

struct Client {
    server: Dovecot,
    other: RawClient,
    store: Arc<Store>,
    accounts: Accounts,
    connector: Connector,
    account: i64,
    dir: tempfile::TempDir,
}

impl Client {
    /// An account that has the folder for tests.
    async fn new(server: Dovecot) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
        let address = |port| Server {
            host: server.host.clone(),
            port,
            tls: TlsMode::Implicit,
        };
        let new = PasswordAccount::new(
            Provider::Other,
            &format!("{}@example.com", server.user),
            Some(&server.user),
            None,
            address(server.tls_port),
            address(465),
        );
        let password = SecretString::from(server.password);
        let account = accounts.add_password(new.unwrap(), &password).await;
        let mut other = server.raw_client().await;
        other.expect_ok(&format!("CREATE {FOLDER}")).await;
        Self {
            connector: Connector::trusting(&server.authority).unwrap(),
            account: account.unwrap().id,
            server,
            other,
            store,
            accounts,
            dir,
        }
    }

    fn sync(&self) -> Sync {
        let (store, accounts) = (self.store.clone(), self.accounts.clone());
        Sync::new(store, accounts, self.connector.clone())
    }

    async fn differences(&self) -> Vec<(Kind, u32)> {
        let report = audit(&self.store, &self.accounts, &self.connector, self.account).await;
        let differences = report.unwrap().differences;
        differences.iter().map(|d| (d.kind, d.uid)).collect()
    }

    async fn waiting(&self) -> u32 {
        let report = audit(&self.store, &self.accounts, &self.connector, self.account).await;
        report.unwrap().waiting
    }

    async fn seed(&self, count: u32) {
        let (accounts, connector) = (&self.accounts, &self.connector);
        let added = add_samples(accounts, connector, self.account, "seed", 0, count).await;
        added.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn differences_with_the_server_are_found() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut client = Client::new(server).await;
        client.seed(4).await;
        client.sync().run(client.account).await.unwrap();
        assert_eq!(client.differences().await, []);

        // What waits to be sent is no difference, but it is counted.
        let change = client.store.write(|tx| {
            let id = tx.query_row("SELECT min(id) FROM messages", [], |row| row.get(0))?;
            operations::set_flag(tx, &[id], Flag::Flagged, true, 0)
        });
        change.await.unwrap();
        assert_eq!(client.differences().await, []);
        assert_eq!(client.waiting().await, 1);
        client.sync().run(client.account).await.unwrap();
        assert_eq!(client.differences().await, []);
        assert_eq!(client.waiting().await, 0);

        client.seed(1).await;
        client.other.expect_ok(&format!("SELECT {FOLDER}")).await;
        client.other.expect_ok(r"STORE 1 +FLAGS (\Seen)").await;
        client.other.expect_ok(r"STORE 2 +FLAGS (\Deleted)").await;
        client.other.expect_ok("EXPUNGE").await;
        client.other.expect_ok("CREATE New").await;
        let expected = [
            (Kind::FolderMissing, 0),
            (Kind::Missing, 5),
            (Kind::Extra, 2),
            (Kind::Flags, 1),
        ];
        assert_eq!(client.differences().await, expected);

        client.sync().run(client.account).await.unwrap();
        assert_eq!(client.differences().await, []);
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn samples_are_read_as_intended() {
    let client = Client::new(Dovecot::full()).await;
    client.seed(6).await;
    client.sync().run(client.account).await.unwrap();
    let bodies = Bodies::new(client.store.clone());
    let accounts = client.accounts.clone();
    let intervals = Intervals::default();
    let engine = Engine::start(accounts, client.sync(), bodies.clone(), intervals);
    let read = client.store.read(|tx| {
        let mut statement = tx.prepare("SELECT message_id FROM placements ORDER BY uid")?;
        let ids = statement.query_map([], |row| row.get::<_, i64>(0))?;
        Ok(ids.collect::<mail_store::rusqlite::Result<Vec<_>>>()?)
    });
    for (number, id) in (0..).zip(read.await.unwrap()) {
        let expected = sample("seed", number, 0);
        engine.download(id).await.unwrap();
        let body = bodies.open(id).await.unwrap().unwrap();
        let names: Vec<_> = body.attachments.iter().map(|a| &a.filename).collect();
        assert_eq!(names.len(), expected.attachments, "{number}: {names:?}");
        let html = body.html.unwrap_or_default();
        assert!(
            body.text.contains(expected.visible) || html.contains(expected.visible),
            "{number}"
        );
        if number == 3 {
            let expected = ["报告.txt", "表格.csv", "data.bin"].map(|name| Some(name.to_owned()));
            assert!(names.into_iter().eq(&expected));
        }
    }
    engine.stop().await;
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn a_short_soak_passes_and_its_log_has_no_private_data() {
    let client = Client::new(Dovecot::full()).await;
    client.seed(8).await;
    let (log, path) = Log::create(&client.dir.path().join("log")).unwrap();
    let options = Options {
        duration: Duration::from_secs(5),
        interval: Duration::from_secs(1),
        feed: true,
    };
    let (store, connector) = (client.store.clone(), client.connector.clone());
    let summary = soak(store, &client.accounts, connector, options, log, pending()).await;
    let summary = summary.unwrap();
    assert!(summary.audits >= 2, "{summary:?}");
    assert!(summary.downloads >= 8, "{summary:?}");
    let failures = [
        summary.failed_audits,
        summary.failed_downloads,
        summary.problems,
    ];
    assert_eq!(failures, [0; 3]);

    let log = fs::read_to_string(path).unwrap();
    for event in ["started", "status", "audit", "fed", "ended"] {
        assert!(log.contains(&format!("\"event\":\"{event}\"")), "{event}");
    }
    for private in [&*client.server.user, "example.com", FOLDER, "INBOX", "测试"] {
        assert!(!log.contains(private), "{private}");
    }
}
