//! Writing messages, from the window to the server and back.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;

use std::{sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mail_engine::{
    Accounts, Connector, Error, Intervals, OAuthClients, PasswordAccount, Provider, Server,
    SmtpConnector, Store, Sync, TlsMode,
    answer::AnswerKind,
    api::{Api, Mailbox, Opened, Role, SyncState, Targets},
    compose::{self, ComposeStart, SignatureView, Upload},
    drafts::{DraftContent, Recipient, Recipients},
    secrecy::SecretString,
    templates::TemplateView,
};
use mail_render::{attachment_data, parse_content, parse_headers};
use mail_test_server::{FakeServer, GREETING, Step};
use mailbox::{FakeFolder, Folders, Mail};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(60);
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
            schedule: NEVER,
        };
        let api = Api::start(
            sync,
            accounts,
            store.clone(),
            SmtpConnector::new(),
            mail_engine::Web::new(Arc::new(mail_engine::proxies::NoProxies)).allowing_local(),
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

const GIF: &[u8] = b"GIF89a\x01\0\x01\0";

/// A message with a picture in the text, two files, and metadata that must not be sent.
fn original() -> Mail {
    let part = |headers: &str, data: &[u8]| {
        format!(
            "--m\r\n{headers}\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            STANDARD.encode(data)
        )
    };
    let html = format!(
        "<html><head><style>p{{color:green}}</style></head><body onload=alert(1)>\
         <p>Quoted text</p><script>alert(2)</script><img src='cid:pic@x'>\
         <img src='data:image/gif;base64,{}'>\
         <img src='https://tracker.example/o.gif' width=1 height=1>\
         <img src='https://pictures.example/a.png' width=200>\
         <img src='http://mail.localhost/message/1'>\
         <a href='https://links.example/?a=1&amp;b=2'>link</a>\
         <a href='http://tauri.localhost/'>own</a></body></html>",
        STANDARD.encode(GIF)
    );
    let inner = "Subject: Inner\r\nFrom: i@example.com\r\n\r\nInner text\r\n";
    Mail {
        headers: "From: =?utf-8?B?5byg5LiJ?= <asks@example.com>\r\n\
                  To: user@example.com, Other <other@example.com>\r\n\
                  Cc: copy@example.com\r\nSubject: AW: Question\r\n\
                  Message-ID: <question@example.com>\r\nReferences: <root@example.com>\r\n\
                  MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n"
            .to_owned(),
        body: [
            &part("Content-Type: text/html; charset=utf-8", html.as_bytes()),
            &*part(
                "Content-Type: image/png\r\nContent-ID: <pic@x>\r\nContent-Disposition: inline",
                PNG,
            ),
            &part(
                "Content-Type: application/pdf\r\n\
                 Content-Disposition: attachment; filename=report.pdf",
                b"%PDF",
            ),
            &format!("--m\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n--m--\r\n"),
        ]
        .concat(),
        structure: r#"(("TEXT" "HTML" NIL NIL NIL "BASE64" 9 9) "MIXED")"#,
        ..Mail::new(1)
    }
}

type Parts = (
    DraftContent,
    Vec<String>,
    Vec<mail_engine::compose::DraftAttachment>,
    i64,
);

impl Fixture {
    /// Receives a message and returns its ID.
    async fn receive(&self, mail: Mail) -> i64 {
        self.folders.add("INBOX", mail);
        self.api.action_sync_now(self.account);
        self.until("the message", async || {
            !self.listed(Role::Inbox).await.is_empty()
        })
        .await;
        self.is_synced().await;
        self.listed(Role::Inbox).await[0].0
    }

    /// What a window with a draft shows: the content, the pictures, the attachments and the quote.
    async fn shown(&self, window: u32) -> (Parts, bool) {
        let start = self.api.query_composition(window).await.unwrap();
        let ComposeStart::Draft {
            content,
            pictures,
            attachments,
            quote,
            is_new,
            ..
        } = start
        else {
            panic!("{start:?}");
        };
        let pictures = pictures.into_iter().map(|picture| picture.id).collect();
        let quote = quote.map_or(0, |quote| quote.id);
        ((*content, pictures, attachments, quote), is_new)
    }

    /// Opens an answer, after the message was downloaded.
    async fn answer(&self, message: i64, kind: AnswerKind) -> (u32, Parts) {
        let window = self.api.open_answer(message, kind).await.unwrap();
        self.until("the download", async || {
            let start = self.api.query_composition(window).await.unwrap();
            !matches!(start, ComposeStart::Downloading { .. })
        })
        .await;
        let (parts, is_new) = self.shown(window).await;
        assert!(is_new);
        let state = self.api.draft_state(window).await.unwrap();
        assert_eq!((state.message_id, state.upload), (None, Upload::Waiting));
        (window, parts)
    }

    /// The only draft that the server has.
    fn uploaded(&self) -> String {
        let all = self.folders.all();
        let mut mails = all["Drafts"].mails.values();
        let mail = mails.next().unwrap();
        assert!(mails.next().is_none());
        format!("{}{}", mail.headers, mail.body)
    }
}

fn emails(recipients: &Recipients) -> Vec<&str> {
    let list = recipients.list.iter();
    list.map(|recipient| &*recipient.address).collect()
}

#[tokio::test]
async fn a_reply_quotes_the_message_and_joins_the_conversation() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let message = fixture.receive(original()).await;
    let window = api.open_answer(message, AnswerKind::Reply).await.unwrap();
    let start = api.query_composition(window).await.unwrap();
    let waiting = ComposeStart::Downloading {
        message_id: message,
    };
    assert_eq!(start, waiting, "the message was not downloaded yet");
    api.close_composition(window).await.unwrap();

    // Without a change, nothing stays.
    let (window, _) = fixture.answer(message, AnswerKind::Forward).await;
    assert_eq!(fixture.files(), 5);
    api.close_composition(window).await.unwrap();
    assert_eq!(fixture.count("SELECT count(*) FROM drafts").await, 0);
    assert_eq!(fixture.count("SELECT count(*) FROM draft_quotes").await, 0);
    assert!(fixture.listed(Role::Drafts).await.is_empty());
    assert_eq!(fixture.files(), 1, "only the message is left");

    // This works without the server.
    let before = fixture.server.commands().len();
    let (window, (content, pictures, attachments, quote)) =
        fixture.answer(message, AnswerKind::ReplyAll).await;
    assert_eq!(fixture.server.commands().len(), before);
    assert_eq!(content.account_id, fixture.account);
    assert_eq!(content.subject, "Re: Question");
    assert_eq!(
        emails(&content.to),
        ["asks@example.com", "other@example.com"]
    );
    assert_eq!(content.to.list[0].name.as_deref(), Some("张三"));
    assert_eq!(emails(&content.cc), ["copy@example.com"]);
    assert_eq!((pictures.len(), attachments.len()), (2, 0));

    let page = api.view(&format!("/quote/{quote}"), None).await;
    let page = String::from_utf8(page.body).unwrap();
    assert!(page.contains("Quoted text") && page.contains("color:green"));
    for picture in &pictures {
        assert!(page.contains(&format!("/draft/{picture}")), "{page}");
        let shown = api.view(&format!("/draft/{picture}"), None).await;
        assert_eq!(shown.status, 200);
    }
    for hidden in [
        "alert",
        "tracker.example",
        "pictures.example",
        "href=\"https",
        "localhost",
    ] {
        assert!(!page.contains(hidden), "{hidden}: {page}");
    }

    let content = DraftContent {
        html: "<p>My answer</p>".to_owned(),
        quote_intro: Some("张三 <asks@example.com> 写道：".to_owned()),
        ..content
    };
    let state = api.save_draft(window, content).await.unwrap();
    // It is with the message before the server has it.
    let conversation = api.query_conversation(message).await.unwrap();
    let ids: Vec<_> = conversation.iter().map(|row| row.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&state.message_id.unwrap()));
    let Opened::Ready { text, .. } = api.query_message(state.message_id.unwrap()).await.unwrap()
    else {
        panic!();
    };
    assert!(text.contains("My answer") && text.contains("> Quoted text"));
}

#[tokio::test]
async fn an_answer_is_whole_on_the_server_and_after_it_comes_back() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let message = fixture.receive(original()).await;
    let (window, (content, ..)) = fixture.answer(message, AnswerKind::Reply).await;
    let content = DraftContent {
        html: "<p>My answer</p>".to_owned(),
        quote_intro: Some("张三 <asks@example.com> 写道：".to_owned()),
        ..content
    };
    let state = api.save_draft(window, content.clone()).await.unwrap();
    fixture.is_settled().await;
    let raw = fixture.uploaded();
    let headers = parse_headers(raw.as_bytes());
    assert_eq!(headers.in_reply_to.as_deref(), Some("question@example.com"));
    assert_eq!(
        headers.references,
        ["root@example.com", "question@example.com"]
    );
    let sent = parse_content(raw.as_bytes());
    let html = sent.html.unwrap();
    for part in [
        "<p>My answer</p>",
        "张三 &lt;asks@example.com&gt; 写道：",
        "https://links.example/?a=1&amp;b=2",
        "https://pictures.example/a.png",
        "cid:",
    ] {
        assert!(html.contains(part), "{part}: {html}");
    }
    for bad in [
        "alert",
        "tracker.example",
        ".localhost",
        "/link?",
        "/draft/",
        "data:",
        "pic@x",
    ] {
        assert!(!html.contains(bad), "{bad}: {html}");
    }
    assert_eq!(sent.attachments.len(), 2);
    for picture in &sent.attachments {
        let id = picture.content_id.as_deref().unwrap();
        assert!(html.contains(&format!("cid:{id}")), "{html}");
    }

    // The original does not matter here.
    api.close_composition(window).await.unwrap();
    fixture.is_settled().await;
    let clear = |folders: &Folders| folders.all().get_mut("INBOX").unwrap().mails.clear();
    clear(&fixture.folders);
    api.action_sync_now(fixture.account);
    fixture
        .until("the message to go", async || {
            fixture
                .count("SELECT count(*) FROM drafts WHERE origin_message_id IS NULL")
                .await
                == 1
        })
        .await;
    let (window, _) = api.open_draft(state.message_id.unwrap()).await.unwrap();
    let ((again, pictures, _, quote), is_new) = fixture.shown(window).await;
    assert_eq!((again, pictures.len(), is_new), (content.clone(), 2, false));
    let page = api.view(&format!("/quote/{quote}"), None).await.body;
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("Quoted text"));

    // On another computer, where only the server knows the draft.
    let other = Fixture::new(CAPABILITIES[0]).await;
    other.receive(original()).await;
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    let mail = Mail {
        headers: format!("{headers}\r\n\r\n"),
        body: body.to_owned(),
        ..Mail::new(1)
    };
    other.folders.add("Drafts", mail);
    other.api.action_sync_now(other.account);
    other
        .until("the draft", async || {
            !other.listed(Role::Drafts).await.is_empty()
        })
        .await;
    let draft = other.listed(Role::Drafts).await[0].0;
    let conversation = other.api.query_conversation(draft).await.unwrap();
    assert_eq!(conversation.len(), 2, "the server only tells the headers");
    let (window, _) = other.api.open_draft(draft).await.unwrap();
    other
        .until("the download", async || {
            let start = other.api.query_composition(window).await.unwrap();
            !matches!(start, ComposeStart::Downloading { .. })
        })
        .await;
    let ((read, pictures, attachments, quote), _) = other.shown(window).await;
    assert_eq!(read.quote_intro, content.quote_intro);
    assert!(read.html.contains("My answer") && !read.html.contains("Quoted"));
    assert_eq!((pictures.len(), attachments.len()), (2, 0));
    let same = other.api.view(&format!("/quote/{quote}"), None).await.body;
    let same = String::from_utf8(same).unwrap();
    let without_ids = |page: &str| {
        let parts = page.split("/draft/");
        parts
            .enumerate()
            .map(|(n, part)| if n == 0 { part } else { &part[32..] }.to_owned())
            .collect::<String>()
    };
    assert_eq!(without_ids(&same), without_ids(&page));
    // It is known again which message this answers.
    let known = "SELECT count(*) FROM drafts d JOIN messages m ON m.id = d.origin_message_id
        WHERE d.origin_kind = 'answered' AND m.message_id_header = 'question@example.com'
            AND d.in_reply_to = m.message_id_header";
    assert_eq!(other.count(known).await, 1);
}

#[tokio::test]
async fn forwarding_takes_the_files_along() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let message = fixture.receive(original()).await;
    let (window, (content, pictures, attachments, _)) =
        fixture.answer(message, AnswerKind::Forward).await;
    assert_eq!(content.subject, "Fwd: Re: Question");
    assert!(content.to.list.is_empty() && content.cc.list.is_empty());
    let names: Vec<_> = attachments.iter().map(|a| a.name.as_deref()).collect();
    assert_eq!(names, [Some("report.pdf"), Some("Inner.eml")]);
    assert_eq!(pictures.len(), 2);

    let content = DraftContent {
        html: "<p>See below</p>".to_owned(),
        quote_intro: Some("From: 张三".to_owned()),
        ..content
    };
    api.save_draft(window, content.clone()).await.unwrap();
    fixture.is_settled().await;
    let raw = fixture.uploaded();
    let headers = parse_headers(raw.as_bytes());
    assert_eq!((headers.in_reply_to, headers.references.len()), (None, 0));
    let sent = parse_content(raw.as_bytes());
    let file = |name: &str| {
        let named = |a: &&mail_render::Attachment| a.filename.as_deref() == Some(name);
        sent.attachments.iter().find(named).unwrap()
    };
    let data = |name: &str| attachment_data(raw.as_bytes(), &file(name).path).unwrap();
    assert_eq!(data("report.pdf"), b"%PDF");
    assert_eq!(file("Inner.eml").mime_type, "message/rfc822");
    let inner = data("Inner.eml");
    assert_eq!(parse_content(&inner).text.trim(), "Inner text");

    // Files can be left out one by one, and what is quoted too.
    let content = DraftContent {
        removed_files: vec![attachments[0].id.clone(), pictures[0].clone()],
        ..content
    };
    api.save_draft(window, content.clone()).await.unwrap();
    let ((_, pictures, attachments, _), _) = fixture.shown(window).await;
    assert_eq!((pictures.len(), attachments.len()), (2, 1));
    let content = DraftContent {
        html: format!("<p>Edited <img src=\"cid:{}\"></p>", pictures[0]),
        quote_intro: None,
        ..content
    };
    api.save_draft(window, content.clone()).await.unwrap();
    let ((.., quote), _) = fixture.shown(window).await;
    assert_ne!(quote, 0, "it can come back while the window is open");
    api.close_composition(window).await.unwrap();
    fixture.is_settled().await;
    let sent = parse_content(fixture.uploaded().as_bytes());
    assert!(!sent.html.unwrap().contains("Quoted text"));
    assert_eq!(sent.attachments.len(), 2);
    assert_eq!(fixture.count("SELECT count(*) FROM draft_quotes").await, 0);
    assert_eq!(fixture.files(), 3, "the original, a picture and a file");
}

#[tokio::test]
async fn drafts_cannot_be_answered() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let window = fixture.write("one").await;
    let state = fixture.api.draft_state(window).await.unwrap();
    let answer = fixture
        .api
        .open_answer(state.message_id.unwrap(), AnswerKind::Reply);
    assert!(matches!(answer.await, Err(Error::DraftUnavailable)));
}

/// Each account has its own signature. The editor marks it in the text, and the mark is not sent.
#[tokio::test]
async fn signatures_are_kept_and_sent_without_their_marks() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let signature = |account_id, html: &str| SignatureView {
        account_id,
        html: html.to_owned(),
        in_new: true,
        in_answers: false,
    };
    assert!(api.query_signatures().await.unwrap().is_empty());
    let mine = signature(fixture.account, "<p>Ann</p>");
    for signature in [
        signature(fixture.account, "old"),
        mine.clone(),
        signature(99, "x"),
    ] {
        api.action_set_signature(signature).await.unwrap();
    }
    assert_eq!(api.query_signatures().await.unwrap(), [mine]);
    let long = signature(fixture.account, &"a".repeat(70_000));
    let refused = api.action_set_signature(long).await;
    assert!(matches!(refused, Err(Error::SignatureTooLong)));

    // This is the digest of what is in it.
    let marked = "<div data-signature=\"2be79a67\"><p>Ann</p></div>";
    let window = api.open_composition(Some(fixture.account));
    let content = |html: String| DraftContent {
        account_id: fixture.account,
        html,
        ..DraftContent::default()
    };
    let blank = content(format!("<p></p>{marked}"));
    api.save_draft(window, blank).await.unwrap();
    let is_empty = "SELECT is_empty FROM drafts";
    assert_eq!(fixture.count(is_empty).await, 1);
    let changed = content(format!("<p></p>{}", marked.replace("Ann", "Anna")));
    api.save_draft(window, changed).await.unwrap();
    assert_eq!(fixture.count(is_empty).await, 0);
    let written = content(format!("<p>Hi</p>{marked}"));
    api.save_draft(window, written).await.unwrap();
    api.close_composition(window).await.unwrap();
    fixture.is_settled().await;
    // The draft on the server still has it, for whoever continues it.
    let uploaded = parse_content(fixture.uploaded().as_bytes());
    assert!(uploaded.html.unwrap().contains(marked));
}

/// All accounts share them, and one that was deleted stays deleted.
#[tokio::test]
async fn templates_are_kept_until_they_are_deleted() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    assert!(api.query_templates().await.unwrap().is_empty());
    let link = |address: &str| format!("<p><a href=\"{address}\">x</a></p>");
    let old = link("http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom%2F");
    let first = api.action_add_template("  One\n two ", old).await.unwrap();
    // Neither a name nor a text has to be there only once, and the text can be empty.
    let second = api.action_add_template("One two", String::new()).await;
    let second = second.unwrap();
    let view = |id, name: &str, html: &str| TemplateView {
        id,
        name: name.to_owned(),
        html: html.to_owned(),
    };
    let mine = view(first, "One two", &link("https://example.com/"));
    let all = api.query_templates().await.unwrap();
    assert_eq!(all, [mine.clone(), view(second, "One two", "")]);

    let changed = view(second, "Other", "<p>Hi</p>");
    api.action_change_template(changed.clone()).await.unwrap();
    for (name, html) in [(" \n", "x"), ("", "x")] {
        let refused = api.action_add_template(name, html.to_owned()).await;
        assert!(matches!(refused, Err(Error::TemplateUnnamed)));
        let refused = api.action_change_template(view(first, name, html)).await;
        assert!(matches!(refused, Err(Error::TemplateUnnamed)));
    }
    let long = "a".repeat(70_000);
    for (name, html) in [("a", &*long), (&*long, "")] {
        let refused = api.action_change_template(view(first, name, html)).await;
        assert!(matches!(refused, Err(Error::TemplateTooLong)));
    }
    let all = api.query_templates().await.unwrap();
    assert_eq!(all, [mine.clone(), changed.clone()]);

    for _ in 0..2 {
        api.action_delete_template(second).await.unwrap();
    }
    let gone = api.action_change_template(changed).await;
    assert!(matches!(gone, Err(Error::TemplateGone)));
    assert!(api.action_add_template("New", String::new()).await.unwrap() > second);
    assert_eq!(api.query_templates().await.unwrap()[0], mine);
}

/// Drafts can contain internal addresses that the browser has copied out of a message.
#[tokio::test]
async fn old_drafts_and_signatures_get_real_links() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let link = |address: &str| format!("<p><a href=\"{address}\">x</a></p>");
    let old = link("http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom%2F");
    let real = link("https://example.com/");
    let signature = SignatureView {
        account_id: fixture.account,
        html: old.clone(),
        in_new: true,
        in_answers: true,
    };
    api.action_set_signature(signature).await.unwrap();
    assert_eq!(api.query_signatures().await.unwrap()[0].html, real);

    let window = api.open_composition(Some(fixture.account));
    let content = DraftContent {
        account_id: fixture.account,
        html: old.clone(),
        ..DraftContent::default()
    };
    api.save_draft(window, content).await.unwrap();
    let kept = "SELECT count(*) FROM drafts WHERE body_html LIKE '%mail.localhost%'";
    assert_eq!(fixture.count(kept).await, 1);
    let start = api.query_composition(window).await.unwrap();
    let ComposeStart::Draft { content, .. } = start else {
        panic!();
    };
    assert_eq!(content.html, real);
    api.close_composition(window).await.unwrap();
    fixture.is_settled().await;
    let uploaded = parse_content(fixture.uploaded().as_bytes());
    assert!(uploaded.html.unwrap().contains(&real));
}

/// The link can come from anybody, so it only fills in what the user sees, and nothing is kept
/// unless they go on.
#[tokio::test]
async fn links_start_messages() {
    let fixture = Fixture::new(CAPABILITIES[0]).await;
    let api = &fixture.api;
    let link = "mailto:Ann%20%3Cann@x.example%3E,wrong?cc=c@x.example&bcc=d@x.example&subject=A%20B\
                &body=One%0ATwo%20%3Cb%3E&attach=C:%5Ca.txt";
    let window = api.open_link(link, Some(fixture.account)).await.unwrap();
    let start = api.query_composition(window).await.unwrap();
    let ComposeStart::Draft {
        content,
        is_new,
        origin,
        quote,
        attachments,
        is_raw,
        ..
    } = start
    else {
        panic!();
    };
    assert!(is_new && !is_raw && origin.is_none() && quote.is_none() && attachments.is_empty());
    let emails = |line: &Recipients| {
        let list = line.list.iter();
        list.map(|it| (it.address.clone(), it.is_valid))
            .collect::<Vec<_>>()
    };
    let valid = |address: &str| (address.to_owned(), true);
    assert_eq!(content.account_id, fixture.account);
    assert_eq!(emails(&content.to)[0], valid("ann@x.example"));
    assert_eq!(content.to.list[0].name.as_deref(), Some("Ann"));
    assert_eq!(emails(&content.cc), [valid("c@x.example")]);
    assert_eq!(emails(&content.bcc), [valid("d@x.example")]);
    assert_eq!(content.subject, "A B");
    assert_eq!(content.html, "<p>One</p><p>Two &lt;b&gt;</p>");
    api.close_composition(window).await.unwrap();
    assert_eq!(fixture.count("SELECT count(*) FROM drafts").await, 0);
    assert_eq!(fixture.count("SELECT count(*) FROM outbox").await, 0);

    for link in [
        "https://x.example",
        &format!("mailto:?body={}", "a".repeat(70_000)),
    ] {
        let opened = api.open_link(link, None).await;
        assert!(matches!(opened, Err(Error::UnsafeLink)));
    }
}

/// Whoever ends the application wants to know whether it is worth waiting for them.
#[tokio::test]
async fn drafts_that_still_have_to_be_uploaded_are_counted() {
    let folders = [("INBOX", folder("")), ("Drafts", folder(r"\Drafts"))];
    let fixture = Fixture::with(CAPABILITIES[0], folders, NEVER).await;
    let api = &fixture.api;
    let go_on = Arc::new(tokio::sync::Notify::new());
    let (wait, answer) = (go_on.clone(), fixture.folders.clone());
    fixture.server.once_with("APPEND", move |command| {
        let mut steps = vec![Step::Until(wait.clone())];
        steps.extend(answer.append(command));
        steps
    });

    let window = api.open_composition(None);
    api.save_draft(window, fixture.content("one"))
        .await
        .unwrap();
    // The window still shows it.
    assert_eq!(api.count_uploading().await.unwrap(), 0);
    api.close_composition(window).await.unwrap();
    assert_eq!(api.count_uploading().await.unwrap(), 1);
    go_on.notify_one();
    fixture
        .until("the upload", async || {
            api.count_uploading().await.unwrap() == 0
        })
        .await;
    assert_eq!(fixture.subjects("Drafts"), ["one"]);
}
