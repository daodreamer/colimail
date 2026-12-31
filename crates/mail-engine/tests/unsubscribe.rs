//! Leaving mailing lists: when a request is sent, that it is sent once, and what is remembered.

#[path = "support/outbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::sync::Arc;

use mail_engine::{
    Error, Web,
    api::{Event, Mailbox, Opened, Role, Targets},
    proxies::NoProxies,
    unsubscribe::{UnsubscribeState, UnsubscribeView, UnsubscribeWay},
};
use mail_proto::web::testing::FakeNames;
use mail_test_server::{FakeWeb, WebAnswer};
use tokio::{sync::mpsc, time::timeout};

use support::{
    mailbox::{FakeFolder, Mail},
    *,
};

const HOST: &str = "list.example";

/// What differs between the messages here.
struct Letter {
    subject: &'static str,
    from: &'static str,
    list: &'static str,
    results: &'static str,
    post: &'static str,
    date: &'static str,
}

const LETTER: Letter = Letter {
    subject: "first",
    from: "News <News@Shop.example>",
    list: "news.shop.example",
    results: "dkim=pass header.d=shop.example; dmarc=pass",
    post: "List-Unsubscribe=One-Click",
    date: "01-Jan-2024 00:00:00 +0000",
};

impl Letter {
    fn mail(&self, port: u16) -> Mail {
        let Self {
            subject,
            from,
            list,
            results,
            post,
            date,
        } = self;
        Mail {
            headers: format!(
                "Authentication-Results: mx.example; {results}\r\n\
                 DKIM-Signature: v=1; d=shop.example; s=k; b=abc;\r\n \
                 h=from:list-unsubscribe:list-unsubscribe-post\r\n\
                 Subject: {subject}\r\nFrom: {from}\r\nMessage-ID: <{subject}@shop.example>\r\n\
                 List-Id: News <{list}>\r\n\
                 List-Unsubscribe: <https://{HOST}:{port}/leave/{subject}>,\r\n \
                 <mailto:leave@shop.example?subject=bye>\r\n\
                 List-Unsubscribe-Post: {post}\r\n\r\n"
            ),
            date,
            ..Mail::new(0)
        }
    }
}

struct Lists {
    fixture: Fixture,
    server: FakeWeb,
    names: Arc<FakeNames>,
    events: mpsc::UnboundedReceiver<Event>,
}

impl Lists {
    async fn with(letters: &[Letter]) -> Self {
        let server = FakeWeb::start(&[HOST]).await;
        let mut inbox = FakeFolder::new([]);
        for letter in letters {
            inbox.add(letter.mail(server.port()));
        }
        let folders = [("INBOX", inbox), ("Junk", folder(r"\Junk"))];
        let mut fixture = Fixture::with(folders).await;
        let names = FakeNames::knowing(HOST, "127.0.0.1");
        fixture.web = Web::with(&names, NoProxies).trusting(server.authority());
        let (_, events) = mpsc::unbounded_channel();
        let mut this = Self {
            fixture,
            server,
            names,
            events,
        };
        this.restart();
        this.fixture.is_synced().await;
        this
    }

    fn restart(&mut self) {
        self.fixture.restart();
        self.listen();
    }

    fn listen(&mut self) {
        let (sender, events) = mpsc::unbounded_channel();
        let api = self.fixture.api();
        api.events(move |event| drop(sender.send(event)));
        self.events = events;
    }

    /// Waits until a request has ended.
    async fn ended(&mut self) -> i64 {
        let wait = async {
            loop {
                let event = self.events.recv().await.unwrap();
                if let Event::UnsubscribeEnded { message_id } = event {
                    return message_id;
                }
            }
        };
        timeout(PATIENCE, wait).await.unwrap()
    }

    async fn id(&self, subject: &str) -> i64 {
        for role in [Role::Inbox, Role::Junk] {
            let rows = self.fixture.listed(role).await;
            let is_it = |row: &&_| {
                let row: &mail_engine::api::MessageRow = row;
                row.subject.as_deref() == Some(subject)
            };
            if let Some(row) = rows.iter().find(is_it) {
                return row.id;
            }
        }
        panic!("{subject} is not there");
    }

    async fn view(&self, message_id: i64) -> Option<UnsubscribeView> {
        let mut view = None;
        self.fixture
            .until("message", async || {
                match self.fixture.api().query_message(message_id).await.unwrap() {
                    Opened::Ready { unsubscribe, .. } => view = Some(unsubscribe.map(|it| *it)),
                    Opened::Downloading => {}
                }
                view.is_some()
            })
            .await;
        view.unwrap()
    }

    async fn state(&self, message_id: i64) -> UnsubscribeState {
        self.view(message_id).await.unwrap().state
    }

    async fn ask(&self, message_id: i64) {
        let ask = self.fixture.api().action_unsubscribe(message_id);
        ask.await.unwrap();
    }

    fn paths(&self) -> Vec<String> {
        let requests = self.server.requests();
        let path = |request: &String| request.split(' ').nth(1).unwrap().to_owned();
        requests.iter().map(path).collect()
    }
}

fn is_requested(state: &UnsubscribeState, expected: bool) -> bool {
    matches!(state, UnsubscribeState::Requested { again, .. } if *again == expected)
}

fn failure(state: UnsubscribeState) -> String {
    match state {
        UnsubscribeState::Failed { error } => error.code,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_clicks_send_one_request() {
    let mut lists = Lists::with(&[LETTER]).await;
    let id = lists.id("first").await;
    let view = lists.view(id).await.unwrap();
    assert_eq!(view.way, UnsubscribeWay::OneClick);
    assert_eq!(view.link.target, HOST);
    assert_eq!(view.state, UnsubscribeState::Ready);
    // Reading the message has not even looked for the server.
    assert_eq!(lists.names.asked(), [""; 0]);

    // The second click comes at the same time, the third while the server thinks about it.
    lists.server.answer(WebAnswer::Hold(202));
    tokio::join!(lists.ask(id), lists.ask(id));
    lists.server.received(1).await;
    assert_eq!(lists.state(id).await, UnsubscribeState::Sending);
    lists.ask(id).await;
    lists.server.release();
    assert_eq!(lists.ended().await, id);
    assert!(is_requested(&lists.state(id).await, false));

    // The fourth one comes after the answer.
    lists.ask(id).await;
    assert_eq!(lists.ended().await, id);
    assert_eq!(lists.paths(), ["/leave/first"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn accepted_requests_are_remembered_for_the_list() {
    let mut lists = Lists::with(&[
        LETTER,
        Letter {
            subject: "second",
            ..LETTER
        },
        Letter {
            subject: "other-list",
            list: "offers.shop.example",
            ..LETTER
        },
        Letter {
            subject: "other-sender",
            from: "b@shop.example",
            ..LETTER
        },
        // Later than the request, whenever this test runs.
        Letter {
            subject: "later",
            date: "01-Jan-2100 00:00:00 +0000",
            ..LETTER
        },
    ])
    .await;
    let (first, second) = (lists.id("first").await, lists.id("second").await);
    let later = lists.id("later").await;
    let others = [lists.id("other-list").await, lists.id("other-sender").await];
    lists.view(first).await;
    lists.ask(first).await;
    lists.ended().await;

    let requested = lists.state(first).await;
    assert!(is_requested(&requested, false));
    lists.restart();
    assert_eq!(lists.state(first).await, requested);
    assert_eq!(lists.state(second).await, requested);
    for other in others {
        assert_eq!(lists.state(other).await, UnsubscribeState::Ready);
    }
    // Whoever sends more can be asked again.
    assert!(is_requested(&lists.state(later).await, true));
    lists.ask(second).await;
    lists.ended().await;
    assert_eq!(lists.paths(), ["/leave/first"]);
    lists.ask(later).await;
    lists.ended().await;
    assert!(is_requested(&lists.state(later).await, false));
    lists.ask(later).await;
    lists.ended().await;
    assert_eq!(lists.paths(), ["/leave/first", "/leave/later"]);

    // Nothing is left of an account that is removed.
    let count = "SELECT count(*) FROM unsubscriptions";
    assert_eq!(lists.fixture.count(count).await, 1);
    let account = lists.fixture.account;
    let remove = lists.fixture.api().action_remove_account(account);
    remove.await.unwrap();
    assert_eq!(lists.fixture.count(count).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_shown_and_not_repeated() {
    let mut lists = Lists::with(&[LETTER]).await;
    let id = lists.id("first").await;
    lists.view(id).await;
    let answers = [
        (WebAnswer::Status(302, "location: /x\r\n"), "refused"),
        (WebAnswer::Status(404, ""), "refused"),
        (WebAnswer::Status(503, "retry-after: 0\r\n"), "refused"),
        (WebAnswer::Drop, "unanswered"),
    ];
    let mut count = 0;
    for (answer, code) in answers {
        lists.server.answer(answer);
        lists.ask(id).await;
        lists.ended().await;
        let state = lists.state(id).await;
        assert_eq!(failure(state), format!("unsubscribe_{code}"));
        count += 1;
        assert_eq!(lists.paths().len(), count);
    }
    // Neither a sync nor a new start sends it again, and a failure is no success afterwards.
    let account = lists.fixture.account;
    lists.fixture.api().action_sync_now(account);
    lists.restart();
    lists.fixture.is_synced().await;
    assert_eq!(lists.state(id).await, UnsubscribeState::Ready);
    assert_eq!(lists.paths().len(), count);
    // The user can.
    lists.ask(id).await;
    lists.ended().await;
    assert!(is_requested(&lists.state(id).await, false));
    assert_eq!(lists.paths().len(), count + 1);
}

/// The process ends after the server has received the request, and before its answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_was_cut_off_is_neither_repeated_nor_a_success() {
    let mut lists = Lists::with(&[LETTER]).await;
    let id = lists.id("first").await;
    lists.view(id).await;
    lists.fixture.kill();

    let process = tokio::runtime::Runtime::new().unwrap();
    {
        let _inside = process.enter();
        lists.fixture.start();
    }
    let api = lists.fixture.api().clone();
    lists.server.answer(WebAnswer::Hold(200));
    let ask = process.spawn(async move { api.action_unsubscribe(id).await });
    ask.await.unwrap().unwrap();
    lists.server.received(1).await;
    lists.fixture.kill();
    process.shutdown_background();
    lists.server.release();

    lists.fixture.start();
    lists.listen();
    lists.fixture.is_synced().await;
    assert_eq!(lists.state(id).await, UnsubscribeState::Ready);
    assert_eq!(lists.paths().len(), 1);
    lists.ask(id).await;
    lists.ended().await;
    assert!(is_requested(&lists.state(id).await, false));
    assert_eq!(lists.paths().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_messages_that_can_be_trusted_offer_it() {
    let lists = Lists::with(&[
        LETTER,
        Letter {
            subject: "unsigned",
            results: "dkim=none; dmarc=pass",
            ..LETTER
        },
        Letter {
            subject: "no-post",
            post: "no",
            ..LETTER
        },
        Letter {
            subject: "unconfirmed",
            results: "dkim=pass header.d=shop.example; dmarc=fail",
            ..LETTER
        },
        Letter {
            subject: "disguised",
            from: "\"bank@bank.example\" <news@shop.example>",
            ..LETTER
        },
    ])
    .await;
    let api = lists.fixture.api();
    let refused = async |id| {
        let error = api.action_unsubscribe(id).await.unwrap_err();
        assert!(matches!(error, Error::UnsubscribeUnavailable), "{error}");
    };
    let first = lists.id("first").await;
    let error = api.action_unsubscribe(first).await.unwrap_err();
    assert!(matches!(error, Error::NotDownloaded), "{error}");
    for subject in ["unsigned", "no-post"] {
        let id = lists.id(subject).await;
        let view = lists.view(id).await.unwrap();
        assert_eq!(view.way, UnsubscribeWay::Mail, "{subject}");
        assert!(view.link.is_mail);
        assert_eq!(view.link.address, "mailto:leave@shop.example?subject=bye");
        refused(id).await;
    }
    // Trusting the sender is about pictures. It could still be somebody else.
    let trust = api.action_trust_sender("news@shop.example".to_owned());
    trust.await.unwrap();
    for subject in ["unconfirmed", "disguised"] {
        let id = lists.id(subject).await;
        assert_eq!(lists.view(id).await, None, "{subject}");
        refused(id).await;
    }

    assert!(lists.view(first).await.is_some());
    let inbox = lists.fixture.listed(Role::Inbox).await;
    assert_eq!(inbox.len(), 5);
    let folders = api.query_folders(lists.fixture.account).await.unwrap();
    let inbox = folders.iter().find(|it| it.role == Some(Role::Inbox));
    let targets = Targets::Messages {
        ids: vec![first],
        mailbox: Some(Mailbox::Folder {
            id: inbox.unwrap().id,
        }),
    };
    api.action_junk(targets, true).await.unwrap();
    assert_eq!(lists.view(first).await, None);
    refused(first).await;
    assert!(lists.server.requests().is_empty());
    assert_eq!(lists.names.asked(), [""; 0]);
}
