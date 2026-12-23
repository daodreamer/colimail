//! Writing messages, from the window to the server and back.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;

use std::{sync::Arc, time::Duration};

use mail_engine::{
    Accounts, Connector, Error, Intervals, OAuthClients, PasswordAccount, Provider, Server,
    SmtpConnector, Store, Sync, TlsMode,
    api::{Api, Mailbox, Opened, Role, SyncState, Targets},
    compose::{self, ComposeStart, Upload},
    drafts::{DraftContent, Recipient, Recipients},
    secrecy::SecretString,
};
use mail_render::parse_headers;
use mail_test_server::{FakeServer, GREETING, Step};
use mailbox::{FakeFolder, Folders, Mail};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(20);
const NEVER: Duration = Duration::from_hours(1);
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const CAPABILITIES: [&str; 3] = ["IMAP4rev1 MOVE UIDPLUS", "IMAP4rev1 UIDPLUS", "IMAP4rev1"];

struct Fixture {
    server: FakeServer,
    /// For another account, which not every test adds.
    second: FakeServer,
    folders: Folders,
    store: Arc<Store>,
    api: Api,
    account: i64,
    dir: TempDir,
}

fn folder(attributes: &'static str) -> FakeFolder {
    FakeFolder {
        attributes,
        ..FakeFolder::new([])
    }
}

impl Fixture {
    async fn new(capabilities: &str) -> Self {
        let folders = [
            ("INBOX", folder("")),
            ("Drafts", folder(r"\Drafts")),
            ("Trash", folder(r"\Trash")),
        ];
        Self::with(capabilities, folders, Duration::ZERO).await
    }

    async fn with<const N: usize>(
        capabilities: &str,
        folders: [(&str, FakeFolder); N],
        quiet: Duration,
    ) -> Self {
        let (server, second) = (FakeServer::start().await, FakeServer::start().await);
        server.set_capabilities(capabilities);
        let folders = Folders::serve(&server, folders);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(mail_engine::MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
        let address = |port| Server {
            host: "127.0.0.1".to_owned(),
            port,
            tls: TlsMode::Implicit,
        };
        let imap = address(server.address().port());
        let email = "user@example.com";
        let account = PasswordAccount::new(Provider::Other, email, None, None, imap, address(465));
        let password = SecretString::from("secret");
        let account = accounts.add_password(account.unwrap(), &password).await;
        let authorities = format!("{}{}", server.authority(), second.authority());
        let connector = Connector::trusting(&authorities).unwrap();
        let connector = connector.answer_timeout(Duration::from_millis(500));
        let sync = Sync::new(store.clone(), accounts.clone(), connector)
            .change_pause(Duration::ZERO)
            .draft_pace(quiet, quiet * 10);
        let intervals = Intervals {
            idle: NEVER,
            poll: NEVER,
            pass: NEVER,
            retry_first: Duration::from_millis(20),
            retry_max: Duration::from_millis(100),
            ahead: NEVER,
            clock: NEVER,
        };
        let api = Api::start(
            sync,
            accounts,
            store.clone(),
            SmtpConnector::new(),
            intervals,
        );
        let fixture = Self {
            server,
            second,
            folders,
            store,
            api,
            account: account.unwrap().id,
            dir,
        };
        fixture.is_synced().await;
        fixture
    }

    /// Adds an account on another server.
    async fn add_account(&self) -> i64 {
        let address = |port| Server {
            host: "127.0.0.1".to_owned(),
            port,
            tls: TlsMode::Implicit,
        };
        let imap = address(self.second.address().port());
        let email = "second@example.com";
        let account = PasswordAccount::new(Provider::Other, email, None, None, imap, address(465));
        let password = SecretString::from("secret");
        let accounts = self.api.accounts();
        let id = accounts.add_password(account.unwrap(), &password).await;
        let id = id.unwrap().id;
        self.until("the other account", async || {
            let accounts = self.api.query_accounts().await.unwrap();
            accounts[1].status.state == SyncState::UpToDate
        })
        .await;
        id
    }

    /// Waits until `is_done` returns true.
    async fn until(&self, what: &str, mut is_done: impl AsyncFnMut() -> bool) {
        let wait = async {
            while !is_done().await {
                sleep(Duration::from_millis(5)).await;
            }
        };
        if timeout(PATIENCE, wait).await.is_err() {
            let subjects = self.subjects("Drafts");
            let commands = self.server.commands();
            panic!("{what}: {subjects:?} {commands:#?}");
        }
    }

    async fn is_synced(&self) {
        self.until("sync", async || {
            let accounts = self.api.query_accounts().await.unwrap();
            accounts[0].status.state == SyncState::UpToDate
        })
        .await;
    }

    async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }

    /// Waits until the server has everything and nothing else.
    async fn is_settled(&self) {
        self.until("settled", async || {
            self.count(
                "SELECT (SELECT count(*) FROM drafts WHERE version > uploaded_version)
                     + (SELECT count(*) FROM placements WHERE uid < 0)
                     + (SELECT count(*) FROM draft_copies c WHERE uid IS NOT NULL AND NOT EXISTS (
                         SELECT 1 FROM placements WHERE folder_id = c.folder_id AND uid = c.uid))",
            )
            .await
                == 0
        })
        .await;
        self.is_synced().await;
    }

    fn content(&self, subject: &str) -> DraftContent {
        DraftContent {
            account_id: self.account,
            subject: subject.to_owned(),
            html: format!("<p>Text of {subject}</p>"),
            ..DraftContent::default()
        }
    }

    /// The decoded subjects of what the server has in a folder.
    fn subjects(&self, folder: &str) -> Vec<String> {
        let all = self.folders.all();
        let Some(folder) = all.get(folder) else {
            return Vec::new();
        };
        let subject = |mail: &Mail| parse_headers(mail.headers.as_bytes()).subject;
        folder.mails.values().filter_map(subject).collect()
    }

    /// The messages in a folder as the list shows them.
    async fn listed(&self, role: Role) -> Vec<(i64, String)> {
        let folders = self.api.query_folders(self.account).await.unwrap();
        let folder = folders.iter().find(|folder| folder.role == Some(role));
        let mailbox = Mailbox::Folder {
            id: folder.unwrap().id,
        };
        let slice = self.api.query_messages(mailbox, false, 0, 100).await;
        let rows = slice.unwrap().rows.into_iter();
        let rows = rows.inspect(|row| assert_eq!(row.draft, role == Role::Drafts));
        rows.map(|row| (row.id, row.subject.unwrap_or_default()))
            .collect()
    }

    async fn write(&self, subject: &str) -> u32 {
        let id = self.api.open_composition(Some(self.account));
        self.api
            .save_draft(id, self.content(subject))
            .await
            .unwrap();
        id
    }

    fn files(&self) -> usize {
        let directories = std::fs::read_dir(self.dir.path().join("blobs")).unwrap();
        let count = |directory: std::fs::DirEntry| {
            std::fs::read_dir(directory.path()).map_or(0, Iterator::count)
        };
        directories.map(|directory| count(directory.unwrap())).sum()
    }
}

#[tokio::test]
async fn a_draft_is_saved_uploaded_and_replaced() {
    for capabilities in CAPABILITIES {
        let fixture = Fixture::new(capabilities).await;
        let api = &fixture.api;
        // Somebody else has marked this one, and may change their mind.
        fixture.folders.add(
            "Drafts",
            Mail {
                flags: r"\Deleted".to_owned(),
                ..Mail::new(9)
            },
        );

        let window = api.open_composition(None);
        let start = api.query_composition(window).await.unwrap();
        assert_eq!(start, ComposeStart::New { account_id: None });
        let picture = api.add_picture(window, PNG.to_vec()).await.unwrap();
        assert!(matches!(
            api.add_picture(window, b"<svg/>".to_vec()).await,
            Err(Error::NotAPicture)
        ));
        assert_eq!(
            &*api.composed_picture(&format!("/{picture}")).await.body,
            PNG
        );
        let content = DraftContent {
            to: Recipients {
                list: vec![Recipient {
                    name: Some("张三".to_owned()),
                    address: "a@example.com".to_owned(),
                    is_valid: true,
                }],
                text: "unfinis".to_owned(),
            },
            html: format!("<p>你好<img src=\"cid:{picture}\"></p>"),
            ..fixture.content("主题")
        };
        let state = api.save_draft(window, content.clone()).await.unwrap();
        assert!(state.message_id.is_some() && !state.is_detached);
        fixture.is_settled().await;
        assert_eq!(api.draft_state(window).await.unwrap().upload, Upload::Done);
        assert_eq!(fixture.subjects("Drafts"), ["Message 9", "主题"]);
        let start = api.query_composition(window).await.unwrap();
        let ComposeStart::Draft {
            content: again,
            pictures,
            ..
        } = start
        else {
            panic!("{start:?}");
        };
        assert_eq!((*again, pictures.len()), (content, 1));

        for subject in ["two", "three"] {
            let content = DraftContent {
                html: "<p>x</p>".to_owned(),
                ..fixture.content(subject)
            };
            api.save_draft(window, content).await.unwrap();
        }
        api.close_composition(window).await.unwrap();
        fixture.is_settled().await;
        assert_eq!(
            fixture.subjects("Drafts"),
            ["Message 9", "three"],
            "{capabilities}"
        );
        assert!(fixture.subjects("Trash").is_empty());
        let listed = fixture.listed(Role::Drafts).await;
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert_eq!(fixture.folders.flags("Drafts", 1), r"\Deleted");
        assert_eq!(fixture.files(), 0, "the picture is not in the text anymore");
        assert_eq!(fixture.count("SELECT count(*) FROM messages").await, 2);
        let ids: Vec<_> = {
            let all = fixture.folders.all();
            let mails = all["Drafts"].mails.values();
            let headers = mails.map(|mail| parse_headers(mail.headers.as_bytes()));
            headers.filter_map(|headers| headers.message_id).collect()
        };
        assert!(ids[1].ends_with("@example.com"));
    }
}

/// Whichever command it happens in, the draft is there once, and always somewhere.
#[tokio::test]
async fn drafts_survive_lost_answers() {
    for capabilities in CAPABILITIES {
        for command in [
            "APPEND",
            "SELECT",
            "UID SEARCH",
            "UID FETCH",
            "UID STORE",
            "UID EXPUNGE",
            "EXPUNGE",
        ] {
            for arrives in [true, false] {
                let fixture = Fixture::new(capabilities).await;
                let window = fixture.write("one").await;
                fixture.is_settled().await;
                // During the second upload, and while the first version is deleted.
                for _ in 0..2 {
                    let folders = fixture.folders.clone();
                    fixture.server.once_with(command, move |command| {
                        if arrives {
                            let _ = match command {
                                _ if command.starts_with("APPEND") => folders.append(command),
                                _ if command.contains("EXPUNGE") => folders.expunge(command),
                                _ if command.contains("STORE") => folders.store(command),
                                _ => Vec::new(),
                            };
                        }
                        vec![Step::Disconnect]
                    });
                }
                let content = fixture.content("two");
                fixture.api.save_draft(window, content).await.unwrap();
                fixture.is_settled().await;
                let case = format!("{capabilities}, {command}, {arrives}");
                assert_eq!(fixture.subjects("Drafts"), ["two"], "{case}");
                assert_eq!(fixture.listed(Role::Drafts).await.len(), 1, "{case}");

                fixture.api.discard_composition(window).await.unwrap();
                fixture.is_settled().await;
                assert!(fixture.subjects("Drafts").is_empty(), "{case}");
                assert!(fixture.listed(Role::Drafts).await.is_empty(), "{case}");
            }
        }
    }
}

#[tokio::test]
async fn drafts_wait_for_a_pause_and_for_the_server() {
    let folders = [("INBOX", folder("")), ("Drafts", folder(r"\Drafts"))];
    let fixture = Fixture::with(CAPABILITIES[0], folders, NEVER / 20).await;
    let api = &fixture.api;
    let window = fixture.write("one").await;
    sleep(Duration::from_millis(100)).await;
    assert!(
        fixture.subjects("Drafts").is_empty(),
        "the user is still writing"
    );
    assert_eq!(
        api.draft_state(window).await.unwrap().upload,
        Upload::Waiting
    );
    assert_eq!(fixture.listed(Role::Drafts).await.len(), 1);

    fixture.server.always(GREETING, [Step::Disconnect]);
    fixture.server.once("SELECT", [Step::Disconnect]);
    api.close_composition(window).await.unwrap();
    fixture
        .until("offline", async || {
            let accounts = api.query_accounts().await.unwrap();
            accounts[0].status.state == SyncState::Retrying
        })
        .await;
    let message = fixture.listed(Role::Drafts).await[0].0;
    let (window, is_new) = api.open_draft(message).await.unwrap();
    assert!(is_new);
    api.save_draft(window, fixture.content("two"))
        .await
        .unwrap();
    api.close_composition(window).await.unwrap();
    fixture.server.always(GREETING, [Step::line("* OK ready")]);
    fixture.is_settled().await;
    assert_eq!(fixture.subjects("Drafts"), ["two"]);
}

#[tokio::test]
async fn a_refused_draft_stays_here_and_says_why() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    fixture
        .server
        .always("APPEND", [Step::finish("NO [OVERQUOTA] full")]);
    let window = fixture.write("one").await;
    fixture
        .until("refused", async || {
            let state = fixture.api.draft_state(window).await.unwrap();
            state.upload == Upload::Refused && state.code.as_deref() == Some("server_error")
        })
        .await;
    assert_eq!(fixture.listed(Role::Drafts).await.len(), 1);
    let appends = |fixture: &Fixture| {
        let commands = fixture.server.commands();
        commands
            .iter()
            .filter(|command| command.starts_with("APPEND"))
            .count()
    };
    sleep(Duration::from_millis(100)).await;
    assert_eq!(appends(&fixture), 1, "not again and again");

    let folders = fixture.folders.clone();
    fixture
        .server
        .always_with("APPEND", move |command| folders.append(command));
    fixture
        .api
        .save_draft(window, fixture.content("two"))
        .await
        .unwrap();
    fixture.is_settled().await;
    assert_eq!(fixture.subjects("Drafts"), ["two"]);
}

#[tokio::test]
async fn a_folder_for_drafts_is_created() {
    let fixture = Fixture::with(CAPABILITIES[0], [("INBOX", folder(""))], Duration::ZERO).await;
    fixture.write("one").await;
    fixture.is_settled().await;
    assert_eq!(fixture.subjects("Drafts"), ["one"]);
    assert_eq!(fixture.listed(Role::Drafts).await.len(), 1);

    // Also if the message was written before the first sync.
    let fixture = Fixture::with(CAPABILITIES[0], [("INBOX", folder(""))], Duration::ZERO).await;
    let forget = |tx: &mail_store::Transaction<'_>| Ok(tx.execute("DELETE FROM folders", [])?);
    fixture.store.write(forget).await.unwrap();
    let window = fixture.write("one").await;
    fixture.api.close_composition(window).await.unwrap();
    assert_eq!(fixture.api.query_stray_drafts().await.unwrap().len(), 1);
    fixture.api.action_sync_now(fixture.account);
    fixture
        .until("folder", async || fixture.subjects("Drafts") == ["one"])
        .await;

    let fixture = Fixture::with(CAPABILITIES[0], [("INBOX", folder(""))], Duration::ZERO).await;
    fixture
        .server
        .always("CREATE", [Step::finish("NO not allowed")]);
    let window = fixture.write("one").await;
    fixture
        .until("no folder", async || {
            fixture.api.draft_state(window).await.unwrap().upload == Upload::NoFolder
        })
        .await;
    let strays = fixture.api.query_stray_drafts().await.unwrap();
    assert_eq!((strays.len(), &*strays[0].subject), (1, "one"));
    fixture.api.close_composition(window).await.unwrap();
    assert!(
        fixture
            .api
            .open_draft(strays[0].message_id)
            .await
            .unwrap()
            .1
    );
}

fn foreign() -> Mail {
    Mail {
        headers: "Subject: theirs\r\nMessage-ID: <theirs@example.com>\r\nBcc: c@example.com\r\n\
                  Content-Type: multipart/mixed; boundary=x\r\n\r\n"
            .to_owned(),
        body: "--x\r\nContent-Type: text/html\r\n\r\n<b onclick=x>Hi</b>\r\n--x\r\n\
               Content-Type: application/pdf; name=a.pdf\r\n\
               Content-Disposition: attachment; filename=a.pdf\r\n\r\n%PDF\r\n--x--\r\n"
            .to_owned(),
        flags: r"\Draft".to_owned(),
        ..Mail::new(0)
    }
}

#[tokio::test]
async fn drafts_of_other_programs_can_be_continued() {
    for capabilities in [
        "IMAP4rev1 MOVE UIDPLUS",
        "IMAP4rev1",
        "IMAP4rev1 MOVE UIDPLUS X-GM-EXT-1",
    ] {
        let mut drafts = folder(r"\Drafts");
        let is_gmail = capabilities.contains("GM");
        drafts.add(Mail {
            gmail_id: is_gmail.then_some(7),
            ..foreign()
        });
        let folders = [
            ("INBOX", folder("")),
            ("Drafts", drafts),
            ("Trash", folder(r"\Trash")),
        ];
        let fixture = Fixture::with(capabilities, folders, Duration::ZERO).await;
        let api = &fixture.api;
        let message = fixture.listed(Role::Drafts).await[0].0;
        let open = async || {
            let (window, _) = api.open_draft(message).await.unwrap();
            loop {
                match api.query_composition(window).await.unwrap() {
                    ComposeStart::Downloading { message_id } => assert_eq!(message_id, message),
                    ComposeStart::New { .. } => panic!(),
                    start @ ComposeStart::Draft { .. } => return (window, start),
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        let (window, start) = open().await;
        assert_eq!(
            api.open_draft(message).await.unwrap(),
            (window, false),
            "only one window"
        );
        let ComposeStart::Draft {
            content,
            attachments,
            is_raw,
            is_foreign,
            ..
        } = start
        else {
            panic!();
        };
        assert!(is_raw && is_foreign && content.html.contains("onclick"));
        assert_eq!(content.bcc.list[0].address, "c@example.com");
        assert_eq!(attachments[0].name.as_deref(), Some("a.pdf"));

        // Nothing happens to it by looking.
        api.close_composition(window).await.unwrap();
        fixture.is_settled().await;
        assert_eq!(fixture.count("SELECT count(*) FROM drafts").await, 0);
        assert_eq!(fixture.files(), 1, "only the downloaded message");

        let (window, _) = open().await;
        api.save_draft(window, fixture.content("ours"))
            .await
            .unwrap();
        api.close_composition(window).await.unwrap();
        fixture.is_settled().await;
        assert_eq!(fixture.subjects("Drafts"), ["ours"], "{capabilities}");
        fixture
            .until("trash", async || {
                fixture.listed(Role::Trash).await.len() == 1
            })
            .await;
        assert_eq!(fixture.subjects("Trash"), ["theirs"], "{capabilities}");
        let body = fixture.folders.all()["Drafts"]
            .mails
            .values()
            .next()
            .unwrap()
            .body
            .clone();
        assert!(body.contains("a.pdf"), "the attachment is still there");

        // Our own versions are deleted for good, also at Gmail.
        let (window, _) = open().await;
        api.save_draft(window, fixture.content("ours again"))
            .await
            .unwrap();
        fixture.is_settled().await;
        assert_eq!(fixture.subjects("Drafts"), ["ours again"]);
        assert_eq!(fixture.subjects("Trash"), ["theirs"]);
        api.discard_composition(window).await.unwrap();
        fixture.is_settled().await;
        assert!(fixture.subjects("Drafts").is_empty());
        assert_eq!(fixture.subjects("Trash"), ["theirs"]);
    }
}

#[tokio::test]
async fn changes_of_others_never_replace_what_was_written_here() {
    let fixture = Fixture::with(
        CAPABILITIES[0],
        [("INBOX", folder("")), ("Drafts", folder(r"\Drafts"))],
        Duration::from_secs(1),
    )
    .await;
    let api = &fixture.api;
    let window = fixture.write("one").await;
    fixture.is_settled().await;
    {
        let mut all = fixture.folders.all();
        let drafts = all.get_mut("Drafts").unwrap();
        drafts.mails.clear();
        drafts.add(foreign());
    }
    api.action_sync_now(fixture.account);
    fixture
        .until("detached", async || {
            api.draft_state(window).await.unwrap().is_detached
        })
        .await;
    assert_eq!(
        fixture.subjects("Drafts"),
        ["theirs"],
        "nothing was changed here"
    );
    assert_eq!(fixture.listed(Role::Drafts).await.len(), 2);
    api.save_draft(window, fixture.content("two"))
        .await
        .unwrap();
    api.close_composition(window).await.unwrap();
    fixture.is_settled().await;
    assert_eq!(fixture.subjects("Drafts"), ["theirs", "two"]);
    assert_eq!(fixture.listed(Role::Drafts).await.len(), 2);
}

#[tokio::test]
async fn untouched_and_discarded_messages_leave_nothing() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let window = api.open_composition(Some(fixture.account));
    api.query_composition(window).await.unwrap();
    api.close_composition(window).await.unwrap();
    api.close_composition(window).await.unwrap();
    let window = api.open_composition(Some(fixture.account));
    api.add_picture(window, PNG.to_vec()).await.unwrap();
    // The application is killed.
    compose::recover(&fixture.store).await.unwrap();
    mail_engine::Bodies::new(fixture.store.clone())
        .clean()
        .await
        .unwrap();
    assert_eq!(fixture.count("SELECT count(*) FROM drafts").await, 0);
    assert_eq!(fixture.files(), 0);
    assert!(fixture.listed(Role::Drafts).await.is_empty());
    assert_eq!(fixture.count("SELECT count(*) FROM messages").await, 0);
    assert!(matches!(
        api.save_draft(99, fixture.content("x")).await,
        Err(Error::MessageNotFound)
    ));
}

#[tokio::test]
async fn unsent_drafts_can_be_read_but_not_lost_from_the_list() {
    let folders = [
        ("INBOX", folder("")),
        ("Drafts", folder(r"\Drafts")),
        ("Trash", folder(r"\Trash")),
    ];
    let fixture = Fixture::with(CAPABILITIES[0], folders, NEVER / 20).await;
    let api = &fixture.api;
    let window = api.open_composition(None);
    let picture = api.add_picture(window, PNG.to_vec()).await.unwrap();
    let content = DraftContent {
        html: format!("<p>Hello <img src=\"cid:{picture}\"></p>"),
        ..fixture.content("one")
    };
    api.save_draft(window, content).await.unwrap();
    let message = fixture.listed(Role::Drafts).await[0].0;
    let opened = api.query_message(message).await.unwrap();
    assert!(matches!(opened, Opened::Ready { text, has_html: true, .. } if text == "Hello"));
    let page = api.view(&format!("/message/{message}"), None).await;
    let page = String::from_utf8(page.body).unwrap();
    assert!(page.contains(&format!("/draft/{picture}")), "{page}");
    assert_eq!(api.view(&format!("/draft/{picture}"), None).await.body, PNG);

    let target = || Targets::Messages {
        ids: vec![message],
        mailbox: None,
    };
    let deleted = api.action_delete(target(), true).await;
    assert!(matches!(deleted, Err(Error::DraftOpen)));
    assert!(matches!(
        api.action_remove_account(fixture.account).await,
        Err(Error::DraftOpen)
    ));
    fixture.server.always("APPEND", [Step::finish("NO full")]);
    api.close_composition(window).await.unwrap();
    let archived = api.action_archive(target()).await;
    assert!(matches!(
        archived,
        Err(Error::NoArchive | Error::DraftUnsent)
    ));
    let asked = api.action_delete(target(), false).await.unwrap();
    assert_eq!(asked, mail_engine::api::Deleted::Confirm { messages: 1 });
    api.action_delete(target(), true).await.unwrap();
    assert!(fixture.listed(Role::Drafts).await.is_empty());
    api.action_remove_account(fixture.account).await.unwrap();
    assert_eq!(fixture.files(), 0);
}

#[tokio::test]
async fn a_draft_moves_to_another_account() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let second = &fixture.second;
    let folders = [("INBOX", folder("")), ("Drafts", folder(r"\Drafts"))];
    let second_folders = Folders::serve(second, folders);
    let account = fixture.add_account().await;
    let window = fixture.write("one").await;
    fixture.is_settled().await;
    // The old one stays until the new one is there.
    second.always("APPEND", [Step::finish("NO full")]);
    let content = DraftContent {
        account_id: account,
        ..fixture.content("two")
    };
    let save = fixture.api.save_draft(window, content.clone());
    save.await.unwrap();
    second.received("APPEND", 1).await;
    fixture.api.action_sync_now(fixture.account);
    sleep(Duration::from_millis(100)).await;
    assert_eq!(fixture.subjects("Drafts"), ["one"]);
    assert!(fixture.listed(Role::Drafts).await.is_empty());

    let served = second_folders.clone();
    second.always_with("APPEND", move |command| served.append(command));
    let content = DraftContent {
        subject: "three".to_owned(),
        ..content
    };
    fixture.api.save_draft(window, content).await.unwrap();
    fixture
        .until("moved", async || {
            fixture.subjects("Drafts").is_empty() && second_folders.all()["Drafts"].mails.len() == 1
        })
        .await;
}
