//! An account with a fake server for each direction.

#[path = "mailbox.rs"]
pub mod mailbox;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mail_engine::{
    Accounts, Connector, Intervals, MemorySecretStore, OAuthClients, PasswordAccount, Provider,
    Server, SmtpConnector, SmtpTimeouts, Store, Sync, TlsMode, WallClock, Web,
    api::{Api, Mailbox, MessageRow, Role, SyncState},
    drafts::{DraftContent, Recipient, Recipients},
    outbox::{OutboxEntry, OutboxState},
    proxies::NoProxies,
    secrecy::SecretString,
};
use mail_render::parse_headers;
use mail_test_server::{FakeServer, FakeSmtp};
use mailbox::{FakeFolder, Folders, Mail};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

pub const PATIENCE: Duration = Duration::from_secs(60);
pub const NEVER: Duration = Duration::from_hours(1);
pub const ME: &str = "user@example.com";

pub struct Fixture {
    pub server: FakeServer,
    pub smtp: Arc<FakeSmtp>,
    pub folders: Folders,
    pub store: Arc<Store>,
    pub accounts: Accounts,
    pub api: Option<Api>,
    pub account: i64,
    /// Whether the outgoing server puts what it sends into the folder for sent messages.
    pub saves_itself: Arc<AtomicBool>,
    /// How long a draft in a window waits before it is uploaded.
    pub quiet: Duration,
    /// How long the outgoing server may take. If a test shortens one of them, a working server can
    /// exceed it too on a slow computer.
    pub limits: SmtpTimeouts,
    /// The first pause after the server wants a message later.
    pub pause: Duration,
    /// The pause before every message that is downloaded without being opened.
    pub ahead: Duration,
    /// For servers that messages name.
    pub web: Web,
    pub clock: WallClock,
    pub secrets: Arc<MemorySecretStore>,
    pub _dir: TempDir,
}

pub fn folder(attributes: &'static str) -> FakeFolder {
    FakeFolder {
        attributes,
        ..FakeFolder::new([])
    }
}

pub fn recipients(addresses: &[&str]) -> Recipients {
    let recipient = |address: &&str| Recipient {
        name: None,
        address: (*address).to_owned(),
        is_valid: true,
    };
    Recipients {
        list: addresses.iter().map(recipient).collect(),
        text: String::new(),
    }
}

impl Fixture {
    pub async fn new() -> Self {
        Self::with([
            ("INBOX", FakeFolder::new([1])),
            ("Drafts", folder(r"\Drafts")),
            ("Sent", folder(r"\Sent")),
            ("Trash", folder(r"\Trash")),
        ])
        .await
    }

    pub async fn with<const N: usize>(folders: [(&str, FakeFolder); N]) -> Self {
        let server = FakeServer::start().await;
        server.set_capabilities("IMAP4rev1 MOVE UIDPLUS");
        let folders = Folders::serve(&server, folders);
        let smtp = Arc::new(FakeSmtp::start().await);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets.clone(), OAuthClients::default());
        let address = |port| Server {
            host: "127.0.0.1".to_owned(),
            port,
            tls: TlsMode::Implicit,
        };
        let imap = address(server.address().port());
        let outgoing = address(smtp.address().port());
        let account = PasswordAccount::new(Provider::Other, ME, None, None, imap, outgoing);
        let password = SecretString::from("secret");
        let account = accounts.add_password(account.unwrap(), &password).await;
        let saves_itself = Arc::new(AtomicBool::new(false));
        tokio::spawn(save_sent(
            Arc::downgrade(&smtp),
            folders.clone(),
            saves_itself.clone(),
        ));
        let mut fixture = Self {
            server,
            smtp,
            folders,
            store,
            accounts,
            api: None,
            account: account.unwrap().id,
            saves_itself,
            quiet: NEVER / 20,
            limits: SmtpTimeouts::default(),
            pause: Duration::ZERO,
            ahead: NEVER,
            web: Web::new(Arc::new(NoProxies)).allowing_local(),
            clock: WallClock::default(),
            secrets,
            _dir: dir,
        };
        fixture.start();
        fixture.is_synced().await;
        fixture
    }

    /// Starts everything again, as a new process would.
    pub fn start(&mut self) {
        let connector = Connector::trusting(self.server.authority()).unwrap();
        let smtp = SmtpConnector::trusting(self.smtp.authority()).unwrap();
        let smtp = smtp.timeouts(self.limits);
        let sync = Sync::new(self.store.clone(), self.accounts.clone(), connector)
            .change_pause(Duration::ZERO)
            .draft_pace(self.quiet, self.quiet * 10)
            .send_pace(self.pause, Duration::ZERO)
            .clock(self.clock.clone());
        let intervals = Intervals {
            idle: NEVER,
            poll: NEVER,
            pass: NEVER,
            retry_first: Duration::from_millis(20),
            retry_max: Duration::from_millis(100),
            ahead: self.ahead,
            clock: NEVER,
            schedule: Duration::from_millis(20),
        };
        self.api = Some(Api::start(
            sync,
            self.accounts.clone(),
            self.store.clone(),
            smtp,
            self.web.clone(),
            intervals,
        ));
    }

    /// Ends all work wherever it is.
    pub fn kill(&mut self) {
        self.api = None;
    }

    pub fn restart(&mut self) {
        self.kill();
        self.start();
    }

    pub fn api(&self) -> &Api {
        self.api.as_ref().unwrap()
    }

    pub async fn until(&self, what: &str, mut is_done: impl AsyncFnMut() -> bool) {
        let wait = async {
            while !is_done().await {
                sleep(Duration::from_millis(5)).await;
            }
        };
        if timeout(PATIENCE, wait).await.is_err() {
            let outbox = self.api().query_outbox().await;
            let (imap, smtp) = (self.server.commands(), self.smtp.commands());
            let last = &imap[imap.len().saturating_sub(30)..];
            let left = [
                self.count("SELECT count(*) FROM outbox").await,
                self.count("SELECT count(*) FROM origin_marks").await,
                self.count("SELECT count(*) FROM drafts").await,
                self.count("SELECT count(*) FROM draft_copies").await,
            ];
            panic!("{what}: {left:?} {outbox:?} {smtp:#?} {last:#?}");
        }
    }

    pub async fn is_synced(&self) {
        self.until("sync", async || {
            let accounts = self.api().query_accounts().await.unwrap();
            accounts[0].status.state == SyncState::UpToDate
        })
        .await;
    }

    pub fn content(&self, subject: &str) -> DraftContent {
        DraftContent {
            account_id: self.account,
            to: recipients(&["a@example.com"]),
            subject: subject.to_owned(),
            html: format!("<p>Text of {subject}</p>"),
            ..DraftContent::default()
        }
    }

    pub async fn send(&self, content: DraftContent) {
        let window = self.api().open_composition(Some(self.account));
        let send = self.api().send_composition(window, content);
        send.await.unwrap();
    }

    pub async fn outbox(&self) -> Vec<OutboxEntry> {
        self.api().query_outbox().await.unwrap()
    }

    /// Waits until there is one message in the outbox, in this state.
    pub async fn is(&self, state: OutboxState) -> OutboxEntry {
        self.until(&format!("{state:?}"), async || {
            self.outbox().await.iter().any(|entry| entry.state == state)
        })
        .await;
        let mut outbox = self.outbox().await;
        assert_eq!(outbox.len(), 1, "{outbox:?}");
        outbox.remove(0)
    }

    pub async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }

    /// Waits until nothing is left to do.
    pub async fn is_done(&self) {
        self.until("done", async || {
            self.count(
                "SELECT (SELECT count(*) FROM outbox) + (SELECT count(*) FROM origin_marks)
                     + (SELECT count(*) FROM drafts) + (SELECT count(*) FROM draft_copies)",
            )
            .await
                == 0
        })
        .await;
        self.is_synced().await;
    }

    /// The subjects of what the outgoing server has accepted.
    pub fn accepted(&self) -> Vec<String> {
        let accepted = self.smtp.accepted().into_iter();
        let subject = |raw: &[u8]| parse_headers(raw).subject.unwrap_or_default();
        accepted.map(|mail| subject(&mail.message)).collect()
    }

    /// The subjects of what the server has in a folder.
    pub fn subjects(&self, folder: &str) -> Vec<String> {
        let all = self.folders.all();
        let mails = all.get(folder).map(|folder| folder.mails.values());
        let subject = |mail: &Mail| parse_headers(mail.headers.as_bytes()).subject;
        mails.into_iter().flatten().filter_map(subject).collect()
    }

    pub async fn listed(&self, role: Role) -> Vec<MessageRow> {
        let folders = self.api().query_folders(self.account).await.unwrap();
        let folder = folders.iter().find(|folder| folder.role == Some(role));
        let id = folder.unwrap().id;
        let mailbox = Mailbox::Folder { id };
        let slice = self.api().query_messages(mailbox, false, 0, 100).await;
        slice.unwrap().rows
    }

    /// Waits until the list shows the copy of the only message that was sent.
    pub async fn shows_copy(&self) {
        self.until("copy", async || self.listed(Role::Sent).await.len() == 1)
            .await;
    }

    pub async fn set_provider(&self, provider: &'static str) {
        let set = self
            .store
            .write(move |tx| Ok(tx.execute("UPDATE accounts SET provider = ?1", [provider])?));
        set.await.unwrap();
    }
}

/// Does what some servers do: saves what they send, under a Message-ID of their own like Outlook.
pub async fn save_sent(smtp: std::sync::Weak<FakeSmtp>, folders: Folders, is_on: Arc<AtomicBool>) {
    let mut saved = 0;
    while let Some(smtp) = smtp.upgrade() {
        for mail in &smtp.accepted()[saved..] {
            saved += 1;
            if is_on.load(Ordering::Relaxed) {
                let raw = String::from_utf8(mail.message.clone()).unwrap();
                let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
                let headers = headers.replace("Message-ID:", "X-Microsoft-Original-Message-ID:");
                folders.add(
                    "Sent",
                    Mail {
                        headers: format!("Message-ID: <{saved}@theirs>\r\n{headers}\r\n\r\n"),
                        body: body.to_owned(),
                        flags: r"\Seen".to_owned(),
                        ..Mail::new(0)
                    },
                );
            }
        }
        drop(smtp);
        sleep(Duration::from_millis(5)).await;
    }
}
