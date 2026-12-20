//! The interface layer against the fake server: what it reads, and the events it sends.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;

use std::{sync::Arc, time::Duration};

use mail_engine::{
    Accounts, Connector, Intervals, OAuthClients, PasswordAccount, Provider, Server, Store, Sync,
    TlsMode,
    api::{Api, Event, Opened, SyncState},
    secrecy::SecretString,
};
use mail_test_server::{FakeServer, Step};
use mailbox::{FakeFolder, Folders, Mail};
use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

const PATIENCE: Duration = Duration::from_secs(20);
const NEVER: Duration = Duration::from_hours(1);

struct Fixture {
    server: FakeServer,
    folders: Folders,
    api: Api,
    account: i64,
    events: mpsc::UnboundedReceiver<Event>,
    _dir: TempDir,
}

impl Fixture {
    async fn new(inbox: FakeFolder) -> Self {
        let server = FakeServer::start().await;
        server.set_capabilities("IMAP4rev1");
        let folders = Folders::serve(&server, [("INBOX", inbox)]);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(mail_engine::MemorySecretStore::default());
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
        )
        .unwrap();
        let password = SecretString::from("secret");
        let account = accounts.add_password(account, &password).await.unwrap().id;
        let connector = Connector::trusting(server.authority()).unwrap();
        let sync = Sync::new(store.clone(), accounts.clone(), connector).batch_size(10);
        let intervals = Intervals {
            idle: NEVER,
            poll: NEVER,
            pass: NEVER,
            retry_first: Duration::from_millis(20),
            retry_max: Duration::from_millis(100),
            clock: NEVER,
        };
        let api = Api::start(sync, accounts, store, intervals);
        let (sender, events) = mpsc::unbounded_channel();
        api.events(move |event| drop(sender.send(event)));
        Self {
            server,
            folders,
            api,
            account,
            events,
            _dir: dir,
        }
    }

    async fn next_event(&mut self) -> Event {
        timeout(PATIENCE, self.events.recv())
            .await
            .unwrap()
            .unwrap()
    }

    /// Waits until the account has this state, and returns the events until then.
    async fn reaches(&mut self, state: SyncState) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let accounts = self.api.query_accounts().await.unwrap();
            if accounts[0].status.state == state {
                return events;
            }
            events.push(self.next_event().await);
        }
    }

    async fn inbox(&self) -> i64 {
        let folders = self.api.query_folders(self.account).await.unwrap();
        folders
            .iter()
            .find(|folder| folder.name == "INBOX")
            .unwrap()
            .id
    }
}

#[tokio::test]
async fn synced_messages_can_be_listed_and_searched() {
    let mut inbox = FakeFolder::new(1..=25);
    inbox.set_flags(3, r"\Seen");
    let mut fixture = Fixture::new(inbox).await;
    let events = fixture.reaches(SyncState::UpToDate).await;
    // The sync saves three batches, which are reported together or in few events.
    assert!(!events.is_empty() && events.len() < 10, "{events:#?}");

    let folders = fixture.api.query_folders(fixture.account).await.unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].unread, 24);

    let inbox = fixture.inbox().await;
    let first = fixture.api.query_messages(inbox, 0, 10).await.unwrap();
    assert_eq!((first.offset, first.rows.len(), first.total), (0, 10, 25));
    let mut all = first.rows.clone();
    for offset in [10, 20] {
        let slice = fixture.api.query_messages(inbox, offset, 10).await.unwrap();
        assert_eq!((slice.offset, slice.total), (offset, 25));
        all.extend(slice.rows);
    }
    assert_eq!(all.len(), 25);
    let ids = fixture.api.query_message_ids(inbox, 0, 1000).await.unwrap();
    assert_eq!(ids, all.iter().map(|row| row.id).collect::<Vec<_>>());
    let tail = fixture
        .api
        .query_message_ids(inbox, 23, 1000)
        .await
        .unwrap();
    assert_eq!(tail, ids[23..]);
    // The fake server gives all messages the same date, so only the IDs decide the order.
    let mut subjects: Vec<_> = all.iter().filter_map(|row| row.subject.clone()).collect();
    subjects.sort();
    subjects.dedup();
    assert_eq!(subjects.len(), 25);
    assert!(
        all.iter()
            .find(|row| row.subject.as_deref() == Some("Message 3"))
            .unwrap()
            .seen
    );

    let found = fixture
        .api
        .query_search("message 7".to_owned(), None, None, 10);
    let found = found.await.unwrap();
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].subject.as_deref(), Some("Message 7"));
    let found = fixture
        .api
        .query_search("message".to_owned(), None, None, 20);
    let found = found.await.unwrap();
    let rest = fixture
        .api
        .query_search("message".to_owned(), None, found.next, 20)
        .await
        .unwrap();
    assert_eq!(
        (found.rows.len(), rest.rows.len(), rest.next),
        (20, 5, None)
    );
    let elsewhere = fixture
        .api
        .query_search("message".to_owned(), Some(999), None, 20);
    assert!(elsewhere.await.unwrap().rows.is_empty());

    // New mail is reported with its folder.
    fixture.folders.add("INBOX", Mail::new(26));
    fixture.api.action_sync_now(fixture.account);
    loop {
        if let Event::Changed {
            folders, messages, ..
        } = fixture.next_event().await
            && folders.contains(&inbox)
            && messages.is_some_and(|ids| !ids.is_empty())
        {
            break;
        }
    }
    let found = fixture
        .api
        .query_search("message 26".to_owned(), None, None, 10);
    assert_eq!(found.await.unwrap().rows.len(), 1);
}

#[tokio::test]
async fn messages_are_downloaded_in_the_background() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=2)).await;
    fixture.reaches(SyncState::UpToDate).await;
    let inbox = fixture.inbox().await;
    let rows = fixture.api.query_messages(inbox, 0, 10).await.unwrap().rows;
    let id = |subject: &str| {
        let row = rows
            .iter()
            .find(|row| row.subject.as_deref() == Some(subject));
        row.unwrap().id
    };
    let (newest, oldest) = (id("Message 2"), id("Message 1"));

    assert_eq!(
        fixture.api.query_message(newest).await.unwrap(),
        Opened::Downloading
    );
    // Asking again does not download it twice.
    assert_eq!(
        fixture.api.query_message(newest).await.unwrap(),
        Opened::Downloading
    );
    loop {
        if let Event::Changed {
            messages: Some(ids),
            ..
        } = fixture.next_event().await
            && ids.contains(&newest)
        {
            break;
        }
    }
    let Opened::Ready { text, has_html, .. } = fixture.api.query_message(newest).await.unwrap()
    else {
        panic!("not downloaded");
    };
    assert_eq!((text.trim(), has_html), ("Text 2", false));
    let page = fixture.api.query_messages(inbox, 0, 10).await.unwrap();
    let row = page.rows.iter().find(|row| row.id == newest).unwrap();
    assert_eq!(row.preview.as_deref(), Some("Text 2"));
    let downloads = fixture.server.commands();
    assert_eq!(
        downloads
            .iter()
            .filter(|c| c.contains("BODY.PEEK[]"))
            .count(),
        1
    );

    // Deleted on the server, and the sync does not know yet.
    fixture
        .server
        .always("UID FETCH", [Step::finish("OK done")]);
    assert_eq!(
        fixture.api.query_message(oldest).await.unwrap(),
        Opened::Downloading
    );
    loop {
        if let Event::DownloadFailed { message_id, error } = fixture.next_event().await {
            assert_eq!(
                (message_id, error.code.as_str()),
                (oldest, "message_not_found")
            );
            break;
        }
    }
    assert_eq!(
        fixture.api.query_message(999).await.unwrap(),
        Opened::Downloading
    );
    fixture.api.clone().stop().await;
}
