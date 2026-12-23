//! Sending messages, with servers that fail at every step. What counts is how often the outgoing
//! server has accepted a message.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mail_engine::{
    Accounts, Connector, Error, Intervals, MemorySecretStore, OAuthClients, PasswordAccount,
    Provider, Server, SmtpConnector, SmtpTimeouts, Store, Sync, TlsMode,
    answer::AnswerKind,
    api::{Api, Mailbox, MessageRow, Role, SyncState, Targets},
    compose::ComposeStart,
    drafts::{DraftContent, Recipient, Recipients},
    outbox::{OutboxEntry, OutboxState},
    secrecy::SecretString,
};
use mail_render::{parse_content, parse_headers};
use mail_test_server::{FakeServer, FakeSmtp, Fault, GREETING, SmtpStep, Step};
use mailbox::{FakeFolder, Folders, Mail};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(30);
const NEVER: Duration = Duration::from_hours(1);
const ME: &str = "user@example.com";

struct Fixture {
    server: FakeServer,
    smtp: Arc<FakeSmtp>,
    folders: Folders,
    store: Arc<Store>,
    accounts: Accounts,
    api: Option<Api>,
    account: i64,
    /// Whether the outgoing server puts what it sends into the folder for sent messages.
    saves_itself: Arc<AtomicBool>,
    /// How long a draft in a window waits before it is uploaded.
    quiet: Duration,
    /// The first pause after the server wants a message later.
    pause: Duration,
    _dir: TempDir,
}

fn folder(attributes: &'static str) -> FakeFolder {
    FakeFolder {
        attributes,
        ..FakeFolder::new([])
    }
}

fn recipients(addresses: &[&str]) -> Recipients {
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
    async fn new() -> Self {
        Self::with([
            ("INBOX", FakeFolder::new([1])),
            ("Drafts", folder(r"\Drafts")),
            ("Sent", folder(r"\Sent")),
            ("Trash", folder(r"\Trash")),
        ])
        .await
    }

    async fn with<const N: usize>(folders: [(&str, FakeFolder); N]) -> Self {
        let server = FakeServer::start().await;
        server.set_capabilities("IMAP4rev1 MOVE UIDPLUS");
        let folders = Folders::serve(&server, folders);
        let smtp = Arc::new(FakeSmtp::start().await);
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let accounts = Accounts::new(store.clone(), secrets, OAuthClients::default());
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
            pause: Duration::ZERO,
            _dir: dir,
        };
        fixture.start();
        fixture.is_synced().await;
        fixture
    }

    /// Starts everything again, as a new process would.
    fn start(&mut self) {
        let connector = Connector::trusting(self.server.authority()).unwrap();
        let connector = connector.answer_timeout(Duration::from_millis(500));
        let smtp = SmtpConnector::trusting(self.smtp.authority()).unwrap();
        let smtp = smtp.timeouts(SmtpTimeouts {
            login: Duration::from_millis(500),
            command: Duration::from_millis(200),
            delivery: Duration::from_millis(300),
        });
        let sync = Sync::new(self.store.clone(), self.accounts.clone(), connector)
            .change_pause(Duration::ZERO)
            .draft_pace(self.quiet, self.quiet * 10)
            .send_pace(self.pause, Duration::ZERO);
        let intervals = Intervals {
            idle: NEVER,
            poll: NEVER,
            pass: NEVER,
            retry_first: Duration::from_millis(20),
            retry_max: Duration::from_millis(100),
            ahead: NEVER,
            clock: NEVER,
        };
        self.api = Some(Api::start(
            sync,
            self.accounts.clone(),
            self.store.clone(),
            smtp,
            intervals,
        ));
    }

    /// Ends all work wherever it is.
    fn kill(&mut self) {
        self.api = None;
    }

    fn restart(&mut self) {
        self.kill();
        self.start();
    }

    fn api(&self) -> &Api {
        self.api.as_ref().unwrap()
    }

    async fn until(&self, what: &str, mut is_done: impl AsyncFnMut() -> bool) {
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

    async fn is_synced(&self) {
        self.until("sync", async || {
            let accounts = self.api().query_accounts().await.unwrap();
            accounts[0].status.state == SyncState::UpToDate
        })
        .await;
    }

    fn content(&self, subject: &str) -> DraftContent {
        DraftContent {
            account_id: self.account,
            to: recipients(&["a@example.com"]),
            subject: subject.to_owned(),
            html: format!("<p>Text of {subject}</p>"),
            ..DraftContent::default()
        }
    }

    async fn send(&self, content: DraftContent) {
        let window = self.api().open_composition(Some(self.account));
        let send = self.api().send_composition(window, content);
        send.await.unwrap();
    }

    async fn outbox(&self) -> Vec<OutboxEntry> {
        self.api().query_outbox().await.unwrap()
    }

    /// Waits until there is one message in the outbox, in this state.
    async fn is(&self, state: OutboxState) -> OutboxEntry {
        self.until(&format!("{state:?}"), async || {
            self.outbox().await.iter().any(|entry| entry.state == state)
        })
        .await;
        let mut outbox = self.outbox().await;
        assert_eq!(outbox.len(), 1, "{outbox:?}");
        outbox.remove(0)
    }

    async fn count(&self, sql: &'static str) -> u32 {
        let read = self
            .store
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?));
        read.await.unwrap()
    }

    /// Waits until nothing is left to do.
    async fn is_done(&self) {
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
    fn accepted(&self) -> Vec<String> {
        let accepted = self.smtp.accepted().into_iter();
        let subject = |raw: &[u8]| parse_headers(raw).subject.unwrap_or_default();
        accepted.map(|mail| subject(&mail.message)).collect()
    }

    /// The subjects of what the server has in a folder.
    fn subjects(&self, folder: &str) -> Vec<String> {
        let all = self.folders.all();
        let mails = all.get(folder).map(|folder| folder.mails.values());
        let subject = |mail: &Mail| parse_headers(mail.headers.as_bytes()).subject;
        mails.into_iter().flatten().filter_map(subject).collect()
    }

    async fn listed(&self, role: Role) -> Vec<MessageRow> {
        let folders = self.api().query_folders(self.account).await.unwrap();
        let folder = folders.iter().find(|folder| folder.role == Some(role));
        let id = folder.unwrap().id;
        let mailbox = Mailbox::Folder { id };
        let slice = self.api().query_messages(mailbox, false, 0, 100).await;
        slice.unwrap().rows
    }

    /// Waits until the list shows the copy of the only message that was sent.
    async fn shows_copy(&self) {
        self.until("copy", async || self.listed(Role::Sent).await.len() == 1)
            .await;
    }

    async fn set_provider(&self, provider: &'static str) {
        let set = self
            .store
            .write(move |tx| Ok(tx.execute("UPDATE accounts SET provider = ?1", [provider])?));
        set.await.unwrap();
    }
}

/// Does what some servers do: saves what they send, under a Message-ID of their own like Outlook.
async fn save_sent(smtp: std::sync::Weak<FakeSmtp>, folders: Folders, is_on: Arc<AtomicBool>) {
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

#[tokio::test]
async fn a_message_is_sent_once_and_leaves_one_copy() {
    let mut fixture = Fixture::new().await;
    fixture.quiet = Duration::ZERO;
    fixture.restart();
    let api = fixture.api();
    let content = DraftContent {
        to: recipients(&["a@example.com", "b@例子.cn"]),
        cc: recipients(&["A@example.com", "c@example.com"]),
        bcc: recipients(&["secret@example.com", "c@example.com"]),
        ..fixture.content("主题")
    };
    // The server has the draft already.
    let window = api.open_composition(None);
    api.save_draft(window, content.clone()).await.unwrap();
    fixture
        .until("draft", async || fixture.subjects("Drafts") == ["主题"])
        .await;
    api.send_composition(window, content).await.unwrap();
    assert!(api.query_composition(window).await.is_err(), "it is over");
    fixture.is_done().await;

    let accepted = fixture.smtp.accepted();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].sender, ME);
    let expected = [
        "a@example.com",
        "b@xn--fsqu00a.cn",
        "c@example.com",
        "secret@example.com",
    ];
    assert_eq!(accepted[0].recipients, expected);
    let raw = String::from_utf8(accepted[0].message.clone()).unwrap();
    assert!(!raw.contains("secret") && !raw.contains("X-Colimail"));
    let html = parse_content(raw.as_bytes()).html.unwrap();
    assert!(html.contains("<p style=\"margin:0\">Text of 主题</p>"));

    assert!(fixture.subjects("Drafts").is_empty());
    assert!(fixture.subjects("Trash").is_empty());
    assert_eq!(fixture.subjects("Sent"), ["主题"]);
    {
        let folders = fixture.folders.all();
        let copy = folders["Sent"].mails.values().next().unwrap();
        assert_eq!(copy.flags, r"\Seen");
        let headers = parse_headers(copy.headers.as_bytes());
        assert_eq!(headers.bcc[0].email, "secret@example.com");
        assert_eq!(headers.bcc.len(), 1, "c is in Cc");
        assert_eq!(headers.message_id, parse_headers(raw.as_bytes()).message_id);
    }
    fixture.shows_copy().await;
    let sent = fixture.listed(Role::Sent).await;
    assert!(!sent[0].draft);
    assert!(fixture.listed(Role::Drafts).await.is_empty());
}

#[tokio::test]
async fn servers_that_save_a_copy_themselves_get_no_other() {
    for provider in ["outlook", "gmail", "gmx", "other"] {
        let fixture = Fixture::new().await;
        fixture.set_provider(provider).await;
        fixture.saves_itself.store(true, Ordering::Relaxed);
        fixture.send(fixture.content("one")).await;
        fixture.is_done().await;
        sleep(Duration::from_millis(50)).await;
        assert_eq!(fixture.subjects("Sent"), ["one"], "{provider}");
        assert_eq!(fixture.accepted(), ["one"]);
        fixture.shows_copy().await;
    }
    // One that does not, although it always should. It is left alone.
    let fixture = Fixture::new().await;
    fixture.set_provider("outlook").await;
    fixture.send(fixture.content("one")).await;
    fixture
        .until("searched", async || {
            fixture
                .count("SELECT ifnull(max(checks), 0) FROM outbox")
                .await
                >= 2
        })
        .await;
    assert!(fixture.subjects("Sent").is_empty());
    assert!(fixture.outbox().await.is_empty(), "nobody has to care");
}

#[tokio::test]
async fn the_original_is_marked() {
    for has_keywords in [true, false] {
        let fixture = Fixture::with([
            (
                "INBOX",
                FakeFolder {
                    has_keywords,
                    ..FakeFolder::new([1, 2])
                },
            ),
            ("Drafts", folder(r"\Drafts")),
            ("Sent", folder(r"\Sent")),
        ])
        .await;
        let api = fixture.api();
        let inbox = fixture.listed(Role::Inbox).await;
        let mut answers = Vec::new();
        for (row, kind) in inbox.iter().zip([AnswerKind::Reply, AnswerKind::Forward]) {
            let window = api.open_answer(row.id, kind).await.unwrap();
            let content = async || match api.query_composition(window).await.unwrap() {
                ComposeStart::Draft { content, .. } => Some(content),
                _ => None,
            };
            fixture
                .until("download", async || content().await.is_some())
                .await;
            let content = DraftContent {
                to: recipients(&["a@example.com"]),
                quote_intro: Some("Somebody wrote:".to_owned()),
                ..*content().await.unwrap()
            };
            answers.push((window, content));
        }
        // Only now, because the fake server mixes up what two connections have opened.
        for (window, content) in answers {
            api.send_composition(window, content).await.unwrap();
        }
        fixture.is_done().await;
        assert_eq!(fixture.accepted(), ["Re: Message 2", "Fwd: Message 1"]);
        let raw = &fixture.smtp.accepted()[0].message;
        assert!(parse_content(raw).text.contains("> Text 2"));
        assert_eq!(fixture.folders.flags("INBOX", 2), r"\Answered");
        let forwarded = if has_keywords { "$Forwarded" } else { "" };
        assert_eq!(fixture.folders.flags("INBOX", 1), forwarded);
        let inbox = fixture.listed(Role::Inbox).await;
        assert!(inbox[0].answered && !inbox[1].answered);
        // The copy is in the conversation of the original.
        let conversation = api.query_conversation(inbox[0].id).await.unwrap();
        assert_eq!(conversation.len(), 2);
    }
}

/// Before the end of the message, a failure is certain, and the message is sent as soon as that is
/// over. After the end, nobody can know, and it is never sent again by itself.
#[tokio::test]
async fn whatever_fails_a_message_is_never_sent_twice() {
    let before = [
        SmtpStep::Greeting,
        SmtpStep::Ehlo,
        SmtpStep::Auth,
        SmtpStep::Mail,
        SmtpStep::Rcpt,
        SmtpStep::Data,
        SmtpStep::Body,
    ];
    // More than fits into the buffers, so that `Body` really happens in the middle.
    let long = "<p>Text</p>".repeat(200_000);
    let mut fixture = Fixture::new().await;
    let mut expected = Vec::new();
    for step in before {
        for fault in [
            Fault::Drop,
            Fault::Hang,
            Fault::Reply("451 4.3.0 later".to_owned()),
        ] {
            let subject = format!("{step:?} {fault:?}");
            // Without a connection from before, which would leave the first steps out.
            fixture.restart();
            fixture.smtp.fail(step, fault, 2);
            let html = if step == SmtpStep::Body {
                &long
            } else {
                "<p>x</p>"
            };
            fixture
                .send(DraftContent {
                    html: html.to_owned(),
                    ..fixture.content(&subject)
                })
                .await;
            fixture.is_done().await;
            expected.push(subject);
            assert_eq!(fixture.accepted(), expected);
            assert_eq!(fixture.subjects("Sent"), expected);
        }
        fixture.restart();
        fixture
            .smtp
            .fail(step, Fault::Reply("550 5.7.1 never".to_owned()), 1);
        let subject = format!("{step:?} refused");
        fixture.send(fixture.content(&subject)).await;
        let entry = fixture.is(OutboxState::Failed).await;
        assert!(entry.code.is_some(), "{entry:?}");
        assert_eq!(fixture.accepted(), expected);
        fixture.api().action_retry_sending(entry.id).await.unwrap();
        fixture.is_done().await;
        expected.push(subject);
        assert_eq!(fixture.accepted(), expected);
    }
}

#[tokio::test]
async fn an_unknown_result_is_found_out_or_left_to_the_user() {
    // The server has sent it, and that can be seen.
    for fault in [
        Fault::LoseAnswer,
        Fault::Delay(Duration::from_secs(2)),
        Fault::AcceptWith("nonsense".to_owned()),
    ] {
        let fixture = Fixture::new().await;
        fixture.saves_itself.store(true, Ordering::Relaxed);
        fixture.smtp.fail(SmtpStep::End, fault, 1);
        fixture.send(fixture.content("one")).await;
        fixture.is_done().await;
        assert_eq!(fixture.accepted(), ["one"]);
        assert_eq!(fixture.subjects("Sent"), ["one"]);
    }

    // Nothing can be seen, whether it was sent or not.
    let unknown = async |fault: Fault| {
        let fixture = Fixture::new().await;
        fixture.smtp.fail(SmtpStep::End, fault, 1);
        fixture.send(fixture.content("one")).await;
        let entry = fixture.is(OutboxState::Unknown).await;
        fixture
            .until("searched", async || {
                fixture
                    .count("SELECT ifnull(max(checks), 0) FROM outbox")
                    .await
                    >= 2
            })
            .await;
        // Not by a new connection either, and nothing can be done with the draft.
        fixture.api().reconnect();
        fixture.is_synced().await;
        assert_eq!(fixture.is(OutboxState::Unknown).await.id, entry.id);
        let draft = fixture.listed(Role::Drafts).await[0].id;
        let open = fixture.api().open_draft(draft).await;
        assert!(matches!(open, Err(Error::DraftSending)), "{open:?}");
        let targets = Targets::Messages {
            ids: vec![draft],
            mailbox: None,
        };
        let delete = fixture.api().action_delete(targets, true).await;
        assert!(matches!(delete, Err(Error::DraftSending)), "{delete:?}");
        let remove = fixture.api().action_remove_account(fixture.account).await;
        assert!(matches!(remove, Err(Error::OutboxInUse)), "{remove:?}");
        (fixture, entry.id)
    };

    // The user wants it to be sent again.
    let (fixture, id) = unknown(Fault::Drop).await;
    assert!(fixture.accepted().is_empty());
    fixture.api().action_retry_sending(id).await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one"]);

    // The user knows that it was sent.
    let (fixture, id) = unknown(Fault::LoseAnswer).await;
    fixture.api().action_confirm_sent(id).await.unwrap();
    let again = fixture.api().action_retry_sending(id).await;
    assert!(matches!(again, Err(Error::OutboxChanged)));
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one"]);
    assert_eq!(
        fixture.subjects("Sent"),
        ["one"],
        "the copy is still needed"
    );

    // The user changes it. It must not look like the first one.
    let (fixture, id) = unknown(Fault::LoseAnswer).await;
    let draft = fixture.api().take_back(id).await.unwrap();
    assert!(fixture.api().take_back(id).await.is_err());
    let (window, is_new) = fixture.api().open_draft(draft).await.unwrap();
    assert!(is_new);
    let send = fixture
        .api()
        .send_composition(window, fixture.content("two"));
    send.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one", "two"]);
    let ids: Vec<_> = fixture
        .smtp
        .accepted()
        .iter()
        .map(|mail| parse_headers(&mail.message).message_id)
        .collect();
    assert_ne!(ids[0], ids[1]);
}

/// Ends everything at a random moment, again and again.
#[tokio::test]
async fn nothing_is_lost_or_sent_twice_if_the_process_is_killed() {
    let mut fixture = Fixture::new().await;
    let rounds = 60;
    let mut sent_later = 0;
    for round in 0..rounds {
        // Some servers are slow at one step.
        let step = [
            SmtpStep::Mail,
            SmtpStep::Data,
            SmtpStep::Body,
            SmtpStep::End,
            SmtpStep::End,
        ][round % 5];
        let slow = Duration::from_millis(20);
        fixture.smtp.fail(step, Fault::Delay(slow), 1);
        let subject = format!("m{round}");
        fixture.send(fixture.content(&subject)).await;
        for _ in 0..3 {
            sleep(Duration::from_millis(fastrand::u64(0..40))).await;
            fixture.kill();
            // It is somewhere, with its text.
            let drafts = fixture.count("SELECT count(*) FROM drafts").await as usize;
            let accepted = fixture.accepted();
            assert!(drafts + accepted.len() > round, "{subject} is lost");
            fixture.start();
        }
        // Without the user, it is either sent or unknown.
        let is_over = async || {
            let entries = fixture.outbox().await;
            entries.iter().all(|e| e.state == OutboxState::Unknown)
        };
        fixture.until("over", is_over).await;
        let copies = |fixture: &Fixture| {
            let accepted = fixture.accepted();
            accepted.iter().filter(|s| **s == subject).count()
        };
        assert!(copies(&fixture) <= 1, "{subject} was sent twice");
        for entry in fixture.outbox().await {
            // The user looks into the mailbox of the recipient.
            if copies(&fixture) == 0 {
                sent_later += 1;
                fixture.api().action_retry_sending(entry.id).await.unwrap();
            } else {
                fixture.api().action_confirm_sent(entry.id).await.unwrap();
            }
        }
        fixture.until("sent", async || copies(&fixture) == 1).await;
    }
    fixture.is_done().await;
    let all: Vec<_> = (0..rounds).map(|round| format!("m{round}")).collect();
    let mut accepted = fixture.accepted();
    accepted.sort_by_key(|subject| subject[1..].parse::<usize>().unwrap());
    assert_eq!(accepted, all);
    let mut copies = fixture.subjects("Sent");
    copies.sort_by_key(|subject| subject[1..].parse::<usize>().unwrap());
    assert_eq!(copies, all, "one copy each");
    println!("{sent_later} of {rounds} were not sent by themselves");
}

#[tokio::test]
async fn messages_wait_for_the_connection_and_keep_their_order() {
    let mut fixture = Fixture::new().await;
    fixture
        .smtp
        .fail(SmtpStep::Greeting, Fault::Drop, 1_000_000);
    fixture.server.always(GREETING, [Step::Disconnect]);
    for subject in ["one", "two", "three"] {
        fixture.send(fixture.content(subject)).await;
    }
    fixture
        .until("reason", async || {
            let outbox = fixture.outbox().await;
            let code = Some("outgoing_unreachable");
            outbox.len() == 3 && outbox.iter().all(|entry| entry.code.as_deref() == code)
        })
        .await;
    assert_eq!(fixture.api().count_unsent().await.unwrap(), 3);
    // Before it is sent, a message can be taken back and changed.
    let id = fixture.outbox().await[1].id;
    let draft = fixture.api().take_back(id).await.unwrap();
    let (window, _) = fixture.api().open_draft(draft).await.unwrap();
    fixture.kill();
    mail_engine::compose::recover(&fixture.store).await.unwrap();
    fixture.start();
    assert_eq!(fixture.outbox().await.len(), 2);
    assert!(fixture.api().query_composition(window).await.is_err());

    fixture.smtp.recover();
    fixture.server.always(GREETING, [Step::line("* OK ready")]);
    fixture
        .until("sent", async || fixture.accepted() == ["one", "three"])
        .await;
    fixture
        .until("draft", async || fixture.subjects("Drafts") == ["two"])
        .await;
}

#[tokio::test]
async fn one_message_that_fails_does_not_block_the_others() {
    let mut fixture = Fixture::new().await;
    fixture.pause = Duration::from_secs(1);
    fixture.restart();
    fixture
        .smtp
        .reject("later@example.com", "451 4.7.1 greylisted");
    fixture
        .send(DraftContent {
            to: recipients(&["later@example.com"]),
            ..fixture.content("one")
        })
        .await;
    fixture.send(fixture.content("two")).await;
    fixture
        .until("two", async || fixture.accepted() == ["two"])
        .await;
    fixture.smtp.accept_all();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["two", "one"]);
}

#[tokio::test]
async fn nobody_gets_a_message_that_was_refused_for_some() {
    let fixture = Fixture::new().await;
    fixture.smtp.reject("typo@example.com", "550 5.1.1 unknown");
    let content = DraftContent {
        to: recipients(&["a@example.com", "typo@example.com"]),
        ..fixture.content("one")
    };
    fixture.send(content.clone()).await;
    let entry = fixture.is(OutboxState::Failed).await;
    assert_eq!(entry.code.as_deref(), Some("recipients_refused"));
    assert_eq!(entry.rejected.len(), 1);
    assert_eq!(entry.rejected[0].address, "typo@example.com");
    assert!(entry.rejected[0].server_text.contains("unknown"));
    assert!(fixture.accepted().is_empty());

    // The draft can be opened from its folder, which takes it out of the outbox.
    let draft = fixture.listed(Role::Drafts).await[0].id;
    let (window, _) = fixture.api().open_draft(draft).await.unwrap();
    assert!(fixture.outbox().await.is_empty());
    let ComposeStart::Draft { content: again, .. } =
        fixture.api().query_composition(window).await.unwrap()
    else {
        panic!();
    };
    assert_eq!(*again, content);
    let corrected = fixture.content("one");
    let send = fixture.api().send_composition(window, corrected);
    send.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one"]);
}

#[tokio::test]
async fn a_refused_login_stops_sending_but_not_the_account() {
    let mut fixture = Fixture::new().await;
    fixture.smtp.answer_logins("535 5.7.139 SMTP is turned off");
    fixture.send(fixture.content("one")).await;
    fixture.send(fixture.content("two")).await;
    fixture
        .until("failed", async || {
            let outbox = fixture.outbox().await;
            let is_failed = |entry: &OutboxEntry| {
                entry.code.as_deref() == Some("outgoing_login_refused")
                    && entry.server_text.as_deref().unwrap().contains("turned off")
            };
            outbox.len() == 2 && outbox.iter().all(is_failed)
        })
        .await;
    let logins = fixture.smtp.commands().into_iter();
    let logins = logins.filter(|command| command.starts_with("AUTH")).count();
    assert!(logins <= 2, "{logins} attempts can lock the account");
    let accounts = fixture.api().query_accounts().await.unwrap();
    assert_eq!(accounts[0].status.state, SyncState::UpToDate);

    fixture.smtp.answer_logins("235 2.7.0 welcome");
    for entry in fixture.outbox().await {
        fixture.api().action_retry_sending(entry.id).await.unwrap();
    }
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one", "two"]);

    // Without a valid login, messages wait for the user to log in.
    fixture.kill();
    let forget = fixture
        .store
        .write(|tx| Ok(tx.execute("UPDATE accounts SET state = 'login_required'", [])?));
    forget.await.unwrap();
    fixture.start();
    fixture.send(fixture.content("three")).await;
    fixture
        .until("waiting", async || {
            let outbox = fixture.outbox().await;
            outbox.len() == 1 && outbox[0].code.as_deref() == Some("login_required")
        })
        .await;
    let imap = Server {
        host: "127.0.0.1".to_owned(),
        port: fixture.server.address().port(),
        tls: TlsMode::Implicit,
    };
    let smtp = Server {
        port: fixture.smtp.address().port(),
        ..imap.clone()
    };
    let settings = PasswordAccount::new(Provider::Other, ME, None, None, imap, smtp).unwrap();
    let change = fixture
        .accounts
        .change_password_account(fixture.account, settings, None);
    change.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one", "two", "three"]);
}

#[tokio::test]
async fn a_failed_copy_never_sends_a_message_again() {
    // The answer is lost, whether the copy has arrived or not.
    for arrives in [true, false] {
        let fixture = Fixture::new().await;
        let folders = fixture.folders.clone();
        fixture.server.once_with("APPEND", move |command| {
            if command.contains("\"Sent\"") && arrives {
                folders.append(command);
            }
            vec![Step::Disconnect]
        });
        // Only the copy uses the command, because the draft was never uploaded.
        fixture.send(fixture.content("one")).await;
        fixture.is_done().await;
        assert_eq!(fixture.subjects("Sent"), ["one"], "{arrives}");
        assert_eq!(fixture.accepted(), ["one"]);
    }

    let fixture = Fixture::new().await;
    fixture
        .server
        .always("APPEND", [Step::finish("NO [OVERQUOTA] full")]);
    fixture.send(fixture.content("one")).await;
    let entry = fixture.is(OutboxState::Uncopied).await;
    assert_eq!(entry.code.as_deref(), Some("server_error"));
    assert_eq!(fixture.api().count_unsent().await.unwrap(), 0);
    let folders = fixture.folders.clone();
    fixture
        .server
        .always_with("APPEND", move |command| folders.append(command));
    fixture.api().action_retry_sending(entry.id).await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.subjects("Sent"), ["one"]);
    assert_eq!(fixture.accepted(), ["one"]);

    // There is no folder.
    let folders = [("INBOX", folder("")), ("Drafts", folder(r"\Drafts"))];
    let fixture = Fixture::with(folders).await;
    fixture.send(fixture.content("one")).await;
    fixture.is_done().await;
    assert_eq!(fixture.subjects("Sent"), ["one"]);
    fixture.shows_copy().await;

    let folders = [("INBOX", folder("")), ("Drafts", folder(r"\Drafts"))];
    let fixture = Fixture::with(folders).await;
    fixture
        .server
        .always("CREATE", [Step::finish("NO not allowed")]);
    fixture.send(fixture.content("one")).await;
    let entry = fixture.is(OutboxState::Uncopied).await;
    assert_eq!(entry.code.as_deref(), Some("no_sent_folder"));
    fixture.api().action_dismiss_copy(entry.id).await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one"]);
}

#[tokio::test]
async fn only_whole_messages_are_sent() {
    let fixture = Fixture::new().await;
    let api = fixture.api();
    let window = api.open_composition(None);
    let empty = DraftContent {
        to: Recipients::default(),
        ..fixture.content("one")
    };
    let result = api.send_composition(window, empty).await;
    assert!(matches!(result, Err(Error::NoRecipients)), "{result:?}");
    let mut typo = recipients(&["a@example.com", "张三@example.com"]);
    for text in ["", "b@exam"] {
        text.clone_into(&mut typo.text);
        let content = DraftContent {
            cc: typo.clone(),
            ..fixture.content("two")
        };
        let result = api.send_composition(window, content).await;
        assert!(matches!(result, Err(Error::InvalidRecipients)));
        typo.list.truncate(1);
    }
    // The window goes on with what was written.
    let ComposeStart::Draft { content, .. } = api.query_composition(window).await.unwrap() else {
        panic!();
    };
    assert_eq!(content.subject, "two");
    assert!(fixture.outbox().await.is_empty());
    let send = api.send_composition(window, fixture.content("two"));
    send.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["two"]);
}

#[derive(Clone, Default)]
struct Recorder(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Recorder {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Servers like to repeat addresses and parts of the message when they refuse it.
#[tokio::test]
async fn logs_say_nothing_about_messages() {
    let recorder = Recorder::default();
    let writer = recorder.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // Everything runs in this thread, except for the database.
    let _guard = tracing::subscriber::set_default(subscriber);
    let fixture = Fixture::new().await;
    for step in [
        SmtpStep::Mail,
        SmtpStep::Rcpt,
        SmtpStep::Data,
        SmtpStep::End,
    ] {
        for code in [451, 550] {
            let reply = format!("{code} private a@example.com");
            fixture.smtp.fail(step, Fault::Reply(reply), 1);
        }
        fixture.send(fixture.content("private")).await;
        let entry = fixture.is(OutboxState::Failed).await;
        fixture.api().action_retry_sending(entry.id).await.unwrap();
        fixture.is_done().await;
    }
    fixture
        .server
        .always("APPEND", [Step::finish("NO private a@example.com")]);
    fixture
        .smtp
        .fail(SmtpStep::End, Fault::AcceptWith("private".to_owned()), 1);
    fixture.send(fixture.content("private")).await;
    let entry = fixture.is(OutboxState::Unknown).await;
    fixture.api().action_confirm_sent(entry.id).await.unwrap();
    fixture.is(OutboxState::Uncopied).await;

    let log = String::from_utf8(recorder.0.lock().unwrap().clone()).unwrap();
    for expected in ["message sent", "was not sent", "has no copy"] {
        assert!(log.contains(expected), "{expected:?} is not in\n{log}");
    }
    for private in ["private", "@example.com", "secret"] {
        let line = log.lines().find(|line| line.contains(private));
        assert!(line.is_none(), "{line:?}");
    }
}
