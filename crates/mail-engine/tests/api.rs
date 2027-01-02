//! The interface layer against the fake server: what it reads, and the events it sends.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;

use std::{ops::RangeInclusive, sync::Arc, time::Duration};

use mail_engine::{
    Accounts, AttachmentFile, Connector, Error, Heading, Intervals, OAuthClients, PasswordAccount,
    Provider, Server, SmtpConnector, Store, Sync, TlsMode, Web,
    api::{
        Api, BlockReason, Deleted, Emptying, Event, FailedChange, FolderChoice, FolderDeletion,
        FolderDestinations, Mailbox, Mark, MessageFate, MessageRow, Opened, Person, RemotePictures,
        Role, SyncState, Targets,
    },
    arrivals::{MailTarget, NewMail, Pace},
    preferences::{FontKind, MailSound, Preferences},
    proxies::{Route, Routing, SystemProxies, Url},
    secrecy::SecretString,
};
use mail_test_server::{FakeServer, Step};
use mailbox::{FakeFolder, Folders, Mail};
use tempfile::TempDir;
use tokio::{
    sync::mpsc,
    time::{Instant, timeout},
};

const PATIENCE: Duration = Duration::from_secs(60);
const NEVER: Duration = Duration::from_hours(1);

/// Wants a proxy for one server, but does not say which.
struct Unclear;

impl SystemProxies for Unclear {
    fn route(&self, address: Url) -> Routing<'_> {
        let is_clear = address.host_str() != Some("proxied.example");
        Box::pin(async move {
            if is_clear {
                Route::Direct
            } else {
                Route::Unknown
            }
        })
    }
}

struct Fixture {
    server: FakeServer,
    folders: Folders,
    api: Api,
    account: i64,
    events: mpsc::UnboundedReceiver<Event>,
    dir: TempDir,
}

impl Fixture {
    async fn new(inbox: FakeFolder) -> Self {
        Self::with([("INBOX", inbox)]).await
    }

    async fn with<const N: usize>(folders: [(&str, FakeFolder); N]) -> Self {
        let server = FakeServer::start().await;
        server.set_capabilities("IMAP4rev1");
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
            ahead: NEVER,
            clock: NEVER,
            schedule: NEVER,
        };
        let api = Api::start(
            sync,
            accounts,
            store,
            SmtpConnector::new(),
            Web::new(Arc::new(Unclear)),
            intervals,
        );
        let (sender, events) = mpsc::unbounded_channel();
        api.events(move |event| drop(sender.send(event)));
        Self {
            server,
            folders,
            api,
            account,
            events,
            dir,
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

    async fn inbox(&self) -> Mailbox {
        let id = self.inbox_id().await;
        Mailbox::Folder { id }
    }

    async fn inbox_id(&self) -> i64 {
        let folders = self.api.query_folders(self.account).await.unwrap();
        folders
            .iter()
            .find(|folder| folder.name == "INBOX")
            .unwrap()
            .id
    }
}

fn mail_from(number: u32, address: &str) -> Mail {
    let mut mail = Mail::new(number);
    mail.headers = format!("From: Somebody <{address}>\r\n{}", mail.headers);
    mail
}

/// A report of new messages, with the times when it began and ended. They are recorded here,
/// because the test may run much later.
struct Report {
    mails: Vec<NewMail>,
    began: Instant,
    ended: Instant,
}

/// Collects the reports of new messages. Each takes a while, as when the system is slow to show it.
fn arrivals(fixture: &Fixture, pace: Pace) -> mpsc::UnboundedReceiver<Report> {
    let (sender, arrivals) = mpsc::unbounded_channel();
    fixture.api.arrivals(pace, move |mails| {
        let began = Instant::now();
        std::thread::sleep(Duration::from_millis(100));
        let ended = Instant::now();
        drop(sender.send(Report {
            mails,
            began,
            ended,
        }));
    });
    arrivals
}

fn subjects(mails: &[NewMail]) -> Vec<&str> {
    let subjects = mails.iter().map(|mail| mail.subject.as_deref().unwrap());
    subjects.collect()
}

#[tokio::test]
async fn new_messages_are_reported_once_and_together() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=25)).await;
    let pace = Pace {
        collect: Duration::from_millis(300),
        patience: NEVER,
        gap: Duration::from_millis(600),
    };
    let mut arrivals = arrivals(&fixture, pace);
    fixture.reaches(SyncState::UpToDate).await;

    // They get into the database together, however long that takes.
    let add = |fixture: &Fixture, mails: &[(u32, &str)]| {
        let mut folders = fixture.folders.all();
        let inbox = folders.get_mut("INBOX").unwrap();
        for (number, address) in mails {
            inbox.add(mail_from(*number, address));
        }
        drop(folders);
        fixture.api.action_sync_now(fixture.account);
    };
    // Those of the first sync would have been reported with it.
    add(&fixture, &[(26, "a@example.org")]);
    let report = timeout(PATIENCE, arrivals.recv()).await.unwrap().unwrap();
    let (first, reported) = (report.mails, report.ended);
    assert_eq!(subjects(&first), ["Message 26"]);
    assert_eq!(first[0].from.as_ref().unwrap().email, "a@example.org");
    let target = MailTarget::of(&first);
    assert_eq!(target.account_id, Some(fixture.account));
    let mailbox = fixture.inbox().await;
    let position = fixture
        .api
        .query_position(mailbox, true, target.message_id.unwrap());
    assert_eq!(position.await.unwrap(), Some(0));

    // The user has sent the second one from another program.
    let own = "User@Example.com";
    add(
        &fixture,
        &[(27, "b@example.org"), (28, own), (29, "c@example.org")],
    );
    let report = timeout(PATIENCE, arrivals.recv()).await.unwrap().unwrap();
    assert!(report.began - reported >= pace.gap);
    let second = report.mails;
    assert_eq!(subjects(&second), ["Message 27", "Message 29"]);
    assert_eq!(MailTarget::of(&second).message_id, None);

    tokio::time::sleep(pace.gap * 2).await;
    assert!(arrivals.try_recv().is_err());
    // This ends with the database.
    fixture.api.close().await;
    let last = timeout(PATIENCE, arrivals.recv()).await.unwrap();
    assert!(last.is_none());
}

#[test]
fn a_notification_opens_what_it_is_about() {
    let mail = |message_id, account_id| NewMail {
        message_id,
        account_id,
        from: None,
        subject: None,
    };
    let target = |mails: &[NewMail]| {
        let target = MailTarget::of(mails);
        (target.account_id, target.message_id)
    };
    assert_eq!(target(&[mail(5, 1)]), (Some(1), Some(5)));
    assert_eq!(target(&[mail(5, 1), mail(6, 1)]), (Some(1), None));
    assert_eq!(target(&[mail(5, 1), mail(6, 2)]), (None, None));
}

/// People are suggested as soon as their messages are here.
#[tokio::test]
async fn people_are_suggested_until_they_are_hidden() {
    let from = |number, from: &str| Mail {
        headers: format!("Subject: x\r\nFrom: {from}\r\nMessage-ID: <{number}@x>\r\n\r\n"),
        ..Mail::new(number)
    };
    let mut inbox = FakeFolder::new([]);
    inbox.add(from(1, "Ann Lee <ann@x.example>"));
    inbox.add(from(2, "Ann Old <old@x.example>"));
    let mut fixture = Fixture::new(inbox).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = &fixture.api;
    let find = async |excluded: &[&str]| {
        let excluded = excluded.iter().map(|&address| address.to_owned()).collect();
        let found = api.query_addresses("ann".to_owned(), fixture.account, excluded);
        let mut found = found.await.unwrap();
        found.sort_by(|a, b| a.email.cmp(&b.email));
        found
    };
    let person = |name: &str, email: &str| Person {
        name: Some(name.to_owned()),
        email: email.to_owned(),
    };
    let (ann, old) = (
        person("Ann Lee", "ann@x.example"),
        person("Ann Old", "old@x.example"),
    );
    assert_eq!(find(&[]).await, [ann.clone(), old]);
    assert_eq!(find(&["OLD@x.example"]).await, std::slice::from_ref(&ann));
    let hide = api.action_hide_address("Old@x.example".to_owned());
    hide.await.unwrap();
    assert_eq!(find(&[]).await, [ann]);
}

#[tokio::test]
async fn preferences_are_kept() {
    let fixture = Fixture::new(FakeFolder::new([])).await;
    let api = &fixture.api;
    let preferences = api.query_preferences().await.unwrap();
    assert!(preferences.notify && preferences.notify_details);
    let changed = Preferences {
        notify_details: false,
        notify_sound: MailSound::Paper,
        compose_font: "SimSun".to_owned(),
        compose_font_kind: FontKind::Serif,
        compose_size: 16,
        ..preferences.clone()
    };
    api.action_change_preferences(changed.clone())
        .await
        .unwrap();
    assert_eq!(api.query_preferences().await.unwrap(), changed);

    // What no message can say is not kept either.
    let odd = Preferences {
        compose_font: "x;y".to_owned(),
        compose_size: 1000,
        ..changed
    };
    api.action_change_preferences(odd).await.unwrap();
    let kept = api.query_preferences().await.unwrap();
    assert!(!kept.notify_details);
    assert_eq!(kept.notify_sound, MailSound::Paper);
    assert_eq!(
        (kept.compose_font, kept.compose_font_kind, kept.compose_size),
        ("Arial".to_owned(), FontKind::SansSerif, 14)
    );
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
    let inbox_id = fixture.inbox_id().await;
    let first = fixture
        .api
        .query_messages(inbox, false, 0, 10)
        .await
        .unwrap();
    assert_eq!((first.offset, first.rows.len(), first.total), (0, 10, 25));
    let mut all = first.rows.clone();
    for offset in [10, 20] {
        let slice = fixture
            .api
            .query_messages(inbox, false, offset, 10)
            .await
            .unwrap();
        assert_eq!((slice.offset, slice.total), (offset, 25));
        all.extend(slice.rows);
    }
    assert_eq!(all.len(), 25);
    let ids = fixture
        .api
        .query_message_ids(inbox, false, 0, 1000)
        .await
        .unwrap();
    assert_eq!(ids, all.iter().map(|row| row.id).collect::<Vec<_>>());
    let tail = fixture
        .api
        .query_message_ids(inbox, false, 23, 1000)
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

    // There is only one inbox, so all of them together are the same.
    let together = fixture.api.query_messages(Mailbox::Inboxes, false, 10, 10);
    let slice = fixture.api.query_messages(inbox, false, 10, 10);
    assert_eq!(together.await.unwrap(), slice.await.unwrap());
    let together = fixture
        .api
        .query_message_ids(Mailbox::Inboxes, false, 0, 1000);
    assert_eq!(together.await.unwrap(), ids);

    let api = fixture.api.clone();
    let search = async |query: &str, account| {
        let found = api.query_search(query.to_owned(), account).await;
        let found = found.unwrap();
        assert!(!found.has_more);
        found.ids
    };
    let found = search("message 7", None).await;
    let rows = fixture
        .api
        .query_rows(found, "message 7".to_owned())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject.as_deref(), Some("Message 7"));
    assert_eq!(rows[0].account_id, fixture.account);
    let subject = rows[0].matches.as_ref().map(|found| &found.subject[..]);
    assert_eq!(subject, Some(&[[0, 7], [8, 9]][..]));
    let found = search("message", Some(fixture.account)).await;
    assert_eq!(found, ids);
    let rows = fixture
        .api
        .query_rows(vec![ids[4], 999, ids[2]], String::new())
        .await;
    let rows: Vec<_> = rows.unwrap().iter().map(|row| row.id).collect();
    assert_eq!(rows, [ids[4], ids[2]]);
    assert!(search("message", Some(999)).await.is_empty());

    // New mail is reported with its folder.
    fixture.folders.add("INBOX", Mail::new(26));
    fixture.api.action_sync_now(fixture.account);
    // Events of the first sync can still be on their way.
    loop {
        if let Event::Changed {
            folders,
            messages: Some(ids),
            ..
        } = fixture.next_event().await
            && folders.contains(&inbox_id)
            && let [found] = search("message 26", None).await[..]
            && ids.contains(&found)
        {
            break;
        }
    }
}

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Serves a message with HTML, a picture that it shows, one that it does not, and a program.
#[tokio::test]
async fn messages_are_served_as_isolated_pages() {
    let part = |headers: &str, body: &str| format!("--b\r\n{headers}\r\n\r\n{body}\r\n");
    let picture = |id: &str| {
        let headers = format!(
            "Content-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
             Content-Disposition: inline; filename={id}.png\r\nContent-ID: <{id}@x>"
        );
        part(&headers, PNG)
    };
    let html = "<script>alert(1)</script><p>Hello</p><img src=cid:one@x>\
                <img src=http://127.0.0.1:9/x.png><a href=https://example.com/>x</a>";
    let mut inbox = FakeFolder::new([]);
    inbox.add(Mail {
        headers: "Subject: Page\r\nMIME-Version: 1.0\r\n\
                  Content-Type: multipart/related; boundary=b\r\n\r\n"
            .to_owned(),
        body: [
            part("Content-Type: text/html", html),
            picture("one"),
            picture("two"),
            part(
                "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.exe",
                "MZ",
            ),
            "--b--\r\n".to_owned(),
        ]
        .concat(),
        ..Mail::new(1)
    });
    let mut fixture = Fixture::new(inbox).await;
    fixture.reaches(SyncState::UpToDate).await;
    let inbox = fixture.inbox().await;
    let api = fixture.api.clone();
    let id = api.query_messages(inbox, false, 0, 1).await.unwrap().rows[0].id;
    assert_eq!(api.view(&format!("/message/{id}"), None).await.status, 404);
    let (attachments, remote_pictures) = loop {
        if let Opened::Ready {
            attachments,
            remote_pictures,
            has_html: true,
            ..
        } = api.query_message(id).await.unwrap()
        {
            break (attachments, remote_pictures);
        }
        fixture.next_event().await;
    };
    assert_eq!(remote_pictures, RemotePictures::Shown);
    let seen: Vec<_> = attachments
        .iter()
        .map(|a| (a.filename.as_deref().unwrap(), a.is_inline, a.is_viewable))
        .collect();
    let expected = [
        ("one.png", true, true),
        ("two.png", false, true),
        ("a.exe", false, false),
    ];
    assert_eq!(seen, expected);

    let page = api.view(&format!("/message/{id}"), None).await;
    assert_eq!(
        (page.status, page.content_type),
        (200, "text/html; charset=utf-8")
    );
    let page = String::from_utf8(page.body).unwrap();
    let picture = format!("/picture/{}", attachments[0].id);
    assert!(page.contains(&picture) && !page.contains("alert"), "{page}");
    assert!(!page.contains("/remote/"));
    let page = api.view(&format!("/message/{id}"), Some("remote")).await;
    let page = String::from_utf8(page.body).unwrap();
    let own = format!("/remote/{id}");
    let remote = page.split(&*own).nth(1).unwrap().split(['?', '"']).nth(1);

    // Printing it is the same, with something above it.
    let print = async |id, is_plain, remote| {
        let heading = Heading {
            subject: "<Page>".to_owned(),
            lines: vec![("To".to_owned(), "a@x.example".to_owned())],
        };
        let page = api.print_page(id, is_plain, remote, heading).await;
        page.map(|page| String::from_utf8(page.body).unwrap())
    };
    let page = print(id, false, false).await.unwrap();
    assert!(page.contains("<h1>&lt;Page&gt;</h1>") && page.contains(&picture));
    assert!(!page.contains("alert") && !page.contains("/remote/"));
    assert!(print(id, false, true).await.unwrap().contains("/remote/"));
    let page = print(id, true, true).await.unwrap();
    assert!(page.contains("Hello") && !page.contains("<img"), "{page}");
    assert!(print(999, false, false).await.is_err());

    let shown = api.view(&picture, None).await;
    assert_eq!((shown.status, shown.content_type), (200, "image/png"));
    let program = format!("/picture/{}", attachments[2].id);
    for (path, query) in [
        // This computer is not reachable for messages.
        (&*own, remote),
        (&*own, None),
        ("/remote", remote),
        // Only pictures are served.
        (&*program, None),
        ("/message/999", None),
        ("/message/x", None),
        ("/", None),
    ] {
        assert_eq!(api.view(path, query).await.status, 404, "{path}");
    }
    let file = api.attachment(attachments[2].id).await.unwrap();
    assert_eq!(file.data, b"MZ");

    // Several at once, in the order in which they are wanted.
    let ids = vec![attachments[2].id, attachments[1].id];
    let read = async |ids: &[i64]| api.attachments(id, ids.to_vec()).await;
    let several = |files: Vec<AttachmentFile>| -> Vec<_> {
        let file = |file: AttachmentFile| (file.attachment.filename.unwrap(), file.data);
        files.into_iter().map(file).collect()
    };
    let files = several(read(&ids).await.unwrap());
    assert_eq!(files[0], ("a.exe".to_owned(), b"MZ".to_vec()));
    assert_eq!(files[1].0, "two.png");
    assert_eq!(files[1].1, api.attachment(ids[1]).await.unwrap().data);
    // Those of other messages do not count, and nothing is there twice.
    let list = api.attachment_list(id + 1, ids.clone()).await;
    assert!(matches!(list, Err(Error::MessageNotFound)));
    let twice = read(&[ids[0], ids[0]]).await;
    assert!(matches!(twice, Err(Error::MessageNotFound)));

    // The file of the message is lost. The server still has it.
    let lose = || {
        let blobs = fixture.dir.path().join("blobs");
        let mut directories = vec![blobs];
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    directories.push(path);
                } else {
                    std::fs::remove_file(path).unwrap();
                }
            }
        }
    };
    lose();
    assert_eq!(several(read(&ids).await.unwrap()), files);
    // Without it, the reason is said, and which files they are is still known.
    lose();
    for command in ["LOGIN", "UID FETCH"] {
        fixture.server.always(command, [Step::Disconnect]);
    }
    let error = read(&ids).await.unwrap_err();
    assert_eq!(error.code(), "server_unreachable");
    assert_eq!(api.attachment_list(id, ids).await.unwrap().len(), 2);
}

#[tokio::test]
async fn pictures_that_the_proxy_keeps_away_are_reported() {
    let mut fixture = Fixture::new(FakeFolder::new([])).await;
    let address = Some("https%3A%2F%2Fproxied%2Eexample%2Fa%2Epng");
    let view = fixture.api.view("/remote/7", address).await;
    assert_eq!(view.status, 404);
    loop {
        let event = timeout(PATIENCE, fixture.events.recv()).await.unwrap();
        if let Event::PicturesFailed { message_id, error } = event.unwrap() {
            assert_eq!((message_id, &*error.code), (7, "proxy_unknown"));
            break;
        }
    }
}

/// The user is only asked about the pictures of suspicious messages, and can trust their senders.
#[tokio::test]
async fn pictures_of_suspicious_messages_are_blocked() {
    let mail = |number: u32, results: &str, from: &str, picture: &str| Mail {
        headers: format!(
            "{results}Subject: Message {number}\r\nFrom: {from}\r\nMIME-Version: 1.0\r\n\
             Content-Type: text/html\r\n\r\n"
        ),
        body: format!("<p>Hello</p><img src=https://a.example/x.png {picture}>\r\n"),
        ..Mail::new(number)
    };
    let failed = "Authentication-Results: mx.example; dmarc=fail\r\n";
    let passed = "Authentication-Results: mx.example; dmarc=pass\r\n";
    let mut inbox = FakeFolder::new([]);
    inbox.add(mail(1, passed, "News <news@x.example>", ""));
    inbox.add(mail(2, failed, "Shop <Shop@X.example>", ""));
    inbox.add(mail(3, "", "\"b@bank.example\" <c@x.example>", ""));
    inbox.add(mail(4, failed, "Shop <shop@x.example>", "width=1"));
    inbox.add(Mail {
        flags: r"\Draft".to_owned(),
        ..mail(5, "", "Me <user@example.com>", "")
    });
    let mut junk = FakeFolder::new([]);
    junk.add(mail(6, passed, "Shop <shop@x.example>", ""));
    let mut fixture = Fixture::with([("INBOX", inbox), ("Junk", junk)]).await;
    fixture.reaches(SyncState::UpToDate).await;

    let folders = fixture.api.query_folders(fixture.account).await.unwrap();
    let mut ids = std::collections::HashMap::new();
    for folder in folders {
        let mailbox = Mailbox::Folder { id: folder.id };
        let slice = fixture.api.query_messages(mailbox, false, 0, 10).await;
        for row in slice.unwrap().rows {
            ids.insert(row.subject.unwrap(), row.id);
        }
    }
    let api = fixture.api.clone();
    let mut pictures = async |number: u32| {
        let id = ids[&format!("Message {number}")];
        loop {
            match api.query_message(id).await.unwrap() {
                Opened::Ready {
                    remote_pictures, ..
                } => return remote_pictures,
                Opened::Downloading => drop(fixture.next_event().await),
            }
        }
    };
    let blocked = |reason, sender: Option<&str>| RemotePictures::Blocked {
        reason,
        sender: sender.map(str::to_owned),
    };
    let shop = blocked(BlockReason::Unconfirmed, Some("shop@x.example"));
    assert_eq!(pictures(1).await, RemotePictures::Shown);
    assert_eq!(pictures(2).await, shop);
    assert_eq!(
        pictures(3).await,
        blocked(BlockReason::Disguised, Some("c@x.example"))
    );
    // It only has a tracking pixel.
    assert_eq!(pictures(4).await, RemotePictures::None);
    assert_eq!(pictures(5).await, blocked(BlockReason::Default, None));
    assert_eq!(pictures(6).await, blocked(BlockReason::Junk, None));

    for address in ["Shop@x.example", "shop@x.example"] {
        api.action_trust_sender(address.to_owned()).await.unwrap();
    }
    assert_eq!(
        api.query_trusted_senders().await.unwrap(),
        ["shop@x.example"]
    );
    assert_eq!(pictures(2).await, RemotePictures::Shown);
    assert_eq!(pictures(6).await, blocked(BlockReason::Junk, None));

    let preferences = Preferences {
        show_pictures: false,
        ..api.query_preferences().await.unwrap()
    };
    api.action_change_preferences(preferences).await.unwrap();
    assert_eq!(
        pictures(1).await,
        blocked(BlockReason::Default, Some("news@x.example"))
    );
    assert_eq!(pictures(2).await, RemotePictures::Shown);

    let address = "shop@x.example".to_owned();
    api.action_distrust_sender(address).await.unwrap();
    assert!(api.query_trusted_senders().await.unwrap().is_empty());
    assert_eq!(pictures(2).await, shop);
}

#[tokio::test]
async fn messages_are_downloaded_in_the_background() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=2)).await;
    fixture.reaches(SyncState::UpToDate).await;
    let inbox = fixture.inbox().await;
    let rows = fixture
        .api
        .query_messages(inbox, false, 0, 10)
        .await
        .unwrap()
        .rows;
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
    // The event of the first sync can still be on its way.
    let (text, has_html) = loop {
        if let Event::Changed {
            messages: Some(ids),
            ..
        } = fixture.next_event().await
            && ids.contains(&newest)
            && let Opened::Ready { text, has_html, .. } =
                fixture.api.query_message(newest).await.unwrap()
        {
            break (text, has_html);
        }
    };
    assert_eq!((text.trim(), has_html), ("Text 2", false));
    let page = fixture
        .api
        .query_messages(inbox, false, 0, 10)
        .await
        .unwrap();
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

#[tokio::test]
async fn conversations_are_listed_and_opened() {
    let mail = |number: u32, headers: &str| Mail {
        headers: format!(
            "Subject: Message {number}\r\nMessage-ID: <{number}@example.com>\r\n{headers}\r\n"
        ),
        ..Mail::new(number)
    };
    let mut inbox = FakeFolder::new([]);
    inbox.add(mail(1, ""));
    inbox.add(mail(2, ""));
    inbox.add(mail(3, "In-Reply-To: <1@example.com>\r\n"));
    inbox.add(mail(
        4,
        "References: <0@example.com>\r\n <3@example.com>\r\n",
    ));
    let mut fixture = Fixture::new(inbox).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = &fixture.api;
    let inbox = fixture.inbox().await;
    let slice = api.query_messages(inbox, true, 0, 10).await.unwrap();
    assert_eq!((slice.rows.len(), slice.total), (2, 2));
    let mut sizes: Vec<_> = slice.rows.iter().map(|row| row.thread_size).collect();
    sizes.sort();
    assert_eq!(sizes, [1, 3]);
    let ids = api.query_message_ids(inbox, true, 0, 10).await.unwrap();
    let threads: Vec<_> = slice.rows.iter().map(|row| row.thread_id).collect();
    assert_eq!(ids, threads);

    let row = slice.rows.iter().find(|row| row.thread_size == 3).unwrap();
    let conversation = api.query_conversation(row.id).await.unwrap();
    let mut subjects: Vec<_> = conversation
        .iter()
        .map(|message| message.subject.as_deref().unwrap())
        .collect();
    subjects.sort_unstable();
    assert_eq!(subjects, ["Message 1", "Message 3", "Message 4"]);
    assert!(conversation.iter().all(|m| m.thread_id == row.thread_id));
    assert!(api.query_conversation(999).await.unwrap().is_empty());

    // What was chosen in the list, or among what was found.
    let chosen = vec![row.thread_id, 999];
    let missing = api.query_missing(Some(inbox), true, chosen).await;
    assert_eq!(missing.unwrap(), [999]);
    let missing = api.query_missing(None, false, vec![row.id, 999]).await;
    assert_eq!(missing.unwrap(), [999]);
}

/// Outside of the inbox, the recipients of the user's own messages are shown.
#[tokio::test]
async fn rows_say_who_a_message_is_for() {
    let mail = |number: u32, headers: &str| Mail {
        headers: format!(
            "Subject: Message {number}\r\nMessage-ID: <{number}@example.com>\r\n{headers}\r\n"
        ),
        ..Mail::new(number)
    };
    let mut inbox = FakeFolder::new([]);
    // From the user to themselves, and from somebody else.
    inbox.add(mail(
        1,
        "From: User@Example.com\r\nTo: user@example.com\r\n",
    ));
    inbox.add(mail(
        2,
        "From: a@x.org\r\nTo: user@example.com\r\nCc: b@x.org\r\n",
    ));
    let mut sent = FakeFolder::new([]);
    // With an address that this program does not know, and to more people than a row names.
    sent.add(mail(
        3,
        "From: alias@x.org\r\nTo: One <1@x.org>, 2@x.org,\r\n 3@x.org, 4@x.org\r\n\
         Cc: 5@x.org\r\nBcc: hidden@x.org\r\nReferences: <2@example.com>\r\n",
    ));
    let mut work = FakeFolder::new([]);
    work.add(mail(4, "From: user@example.com\r\nTo: c@x.org\r\n"));
    work.add(mail(5, "From: d@x.org\r\n"));
    let mut fixture = Fixture::with([("INBOX", inbox), ("Sent", sent), ("Work", work)]).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = &fixture.api;
    let folders = api.query_folders(fixture.account).await.unwrap();
    let rows = async |name: &str| {
        let id = folders.iter().find(|f| f.name == name).unwrap().id;
        let slice = api.query_messages(Mailbox::Folder { id }, false, 0, 10);
        slice.await.unwrap().rows
    };
    let outgoing = |rows: &[MessageRow]| -> Vec<_> { rows.iter().map(|r| r.is_outgoing).collect() };

    let inbox = rows("INBOX").await;
    assert_eq!(outgoing(&inbox), [false, false]);
    let sent = rows("Sent").await;
    assert_eq!(outgoing(&sent), [true]);
    let names = |people: &[Person]| -> Vec<_> { people.iter().map(|p| p.email.clone()).collect() };
    assert_eq!(names(&sent[0].to), ["1@x.org", "2@x.org", "3@x.org"]);
    assert_eq!(sent[0].to[0].name.as_deref(), Some("One"));
    assert_eq!((sent[0].to_count, sent[0].cc_count), (4, 1));
    let work = rows("Work").await;
    let mut kinds: Vec<_> = work.iter().map(|r| (r.to_count, r.is_outgoing)).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, [(0, false), (1, true)]);

    // A search and a conversation are of no folder.
    let note = inbox.iter().find(|r| r.from[0].email != "a@x.org").unwrap();
    let found = api
        .query_rows(vec![note.id, sent[0].id], String::new())
        .await
        .unwrap();
    assert_eq!(outgoing(&found), [true, true]);
    let conversation = api.query_conversation(sent[0].id).await.unwrap();
    let mut kinds: Vec<_> = conversation.iter().map(|r| (r.id, r.is_outgoing)).collect();
    kinds.sort_unstable();
    let received = inbox.iter().find(|r| r.id != note.id).unwrap();
    let mut expected = [(received.id, false), (sent[0].id, true)];
    expected.sort_unstable();
    assert_eq!(kinds, expected);

    // The message itself has all of them.
    let recipients = loop {
        match api.query_message(sent[0].id).await.unwrap() {
            Opened::Ready { recipients, .. } => break recipients,
            Opened::Downloading => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    assert_eq!(names(&recipients.to).len(), 4);
    assert_eq!(names(&recipients.cc), ["5@x.org"]);
    assert_eq!(names(&recipients.bcc), ["hidden@x.org"]);
}

#[tokio::test]
async fn marks_reach_the_server_or_are_reported() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=5)).await;
    fixture.reaches(SyncState::UpToDate).await;
    let mailbox = fixture.inbox().await;
    let api = fixture.api.clone();
    let rows = async || {
        let slice = api.query_messages(mailbox, true, 0, 10).await;
        slice.unwrap().rows
    };
    let first = rows().await[0].clone();
    let conversation = || Targets::Conversations {
        ids: vec![first.thread_id],
        mailbox,
    };
    api.action_mark(conversation(), Mark::Seen, true)
        .await
        .unwrap();
    assert!(rows().await[0].seen);
    assert_eq!(
        api.query_folders(fixture.account).await.unwrap()[0].unread,
        4
    );
    fixture.server.received("UID STORE", 1).await;

    // The server refuses from here on.
    fixture
        .server
        .always("UID STORE", [Step::finish("NO [NOPERM] read-only")]);
    let ids = rows().await.iter().map(|row| row.id).collect();
    api.action_mark(
        Targets::Messages { ids, mailbox: None },
        Mark::Flagged,
        true,
    )
    .await
    .unwrap();
    let is_failure = |event: &Event| match event {
        Event::Changed { accounts, .. } => !accounts.is_empty(),
        Event::DownloadFailed { .. }
        | Event::PicturesFailed { .. }
        | Event::UnsubscribeEnded { .. } => false,
    };
    // Other changes of the account, such as its status, can be reported before that.
    let failures = loop {
        let event = fixture.next_event().await;
        let failures = api.query_failures().await.unwrap();
        if is_failure(&event) && !failures.is_empty() {
            break failures;
        }
    };
    assert_eq!(failures.len(), 1);
    let change = FailedChange::Mark {
        mark: Mark::Flagged,
        value: true,
    };
    assert_eq!(failures[0].change, change);
    assert_eq!(
        (failures[0].messages, failures[0].code.as_str()),
        (5, "server_error")
    );
    assert!(rows().await.iter().all(|row| !row.flagged));

    let folders = fixture.folders.clone();
    fixture
        .server
        .always_with("UID STORE", move |command| folders.store(command));
    api.action_retry_failure(failures[0].id).await.unwrap();
    assert!(api.query_failures().await.unwrap().is_empty());
    assert!(rows().await.iter().all(|row| row.flagged));
}

/// The question is about certain messages, not about later ones.
#[tokio::test]
async fn everything_is_read_that_the_user_was_asked_about() {
    let mut inbox = FakeFolder::new(1..=25);
    inbox.set_flags(3, r"\Seen");
    let lists = FakeFolder {
        // Other messages than in the inbox.
        mails: (31..=34).map(|uid| (uid, Mail::new(uid))).collect(),
        uid_next: Some(35),
        ..FakeFolder::new([])
    };
    let mut fixture = Fixture::with([("INBOX", inbox), ("Lists", lists)]).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = fixture.api.clone();
    let mailbox = fixture.inbox().await;
    let expired = api.query_read_all(mailbox).await.unwrap();
    let asked = api.query_read_all(mailbox).await.unwrap();
    assert_eq!(asked.messages, 24);
    let Error::Cancelled = api.action_read_all(expired.id).await.unwrap_err() else {
        panic!("only the last question can be answered");
    };

    let (sender, mut numbers) = mpsc::unbounded_channel();
    api.unread(Duration::ZERO, move |count| {
        let _ = sender.send(count);
    });
    fixture.folders.add("INBOX", Mail::new(26));
    api.action_sync_now(fixture.account);
    tells(&mut numbers, &api, 25).await;
    api.action_read_all(asked.id).await.unwrap();
    // The icons as well.
    tells(&mut numbers, &api, 1).await;
    let rows = api.query_messages(mailbox, false, 0, 50).await.unwrap();
    let unread: Vec<_> = rows.rows.iter().filter(|row| !row.seen).collect();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].subject.as_deref(), Some("Message 26"));
    let list = api.query_folders(fixture.account).await.unwrap();
    let lists = list.iter().find(|folder| folder.name == "Lists").unwrap();
    assert_eq!(lists.unread, 4, "another folder");
    let Error::Cancelled = api.action_read_all(asked.id).await.unwrap_err() else {
        panic!("it was answered already");
    };

    let folders = fixture.folders.clone();
    let reached = async {
        while (1..=25).any(|uid| folders.flags("INBOX", uid) != r"\Seen") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, reached).await.expect("the server has it");
    assert_eq!(folders.flags("INBOX", 26), "");

    // Nothing is unread, or there is no such folder.
    let lists = Mailbox::Folder { id: lists.id };
    let asked = api.query_read_all(lists).await.unwrap();
    assert_eq!(asked.messages, 4);
    let gone = api.query_read_all(Mailbox::Folder { id: 999 }).await;
    assert_eq!(gone.unwrap().messages, 0);
    let asked = api.query_read_all(Mailbox::Inboxes).await.unwrap();
    assert_eq!(asked.messages, 1);
}

/// What the user is told before the trash is emptied, and what is left afterwards.
#[tokio::test]
async fn the_trash_is_emptied_after_a_question() {
    let bin = |attributes, uids: RangeInclusive<u32>| FakeFolder {
        attributes,
        mails: uids.clone().map(|uid| (uid, Mail::new(uid))).collect(),
        uid_next: Some(uids.end() + 1),
        ..FakeFolder::new([])
    };
    let folders = [
        ("INBOX", FakeFolder::new(1..=2)),
        ("Trash", bin(r"\Trash", 11..=14)),
        ("Spam", bin(r"\Junk", 21..=23)),
    ];
    let mut fixture = Fixture::with(folders).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = fixture.api.clone();
    let folder = async |role: Role| {
        let list = api.query_folders(fixture.account).await.unwrap();
        let found = list.into_iter().find(|folder| folder.role == Some(role));
        found.unwrap()
    };
    let (trash, junk) = (folder(Role::Trash).await, folder(Role::Junk).await);
    assert_eq!((trash.messages, junk.messages), (4, 3));
    let inbox = folder(Role::Inbox).await;
    let Error::FolderUnavailable = api.query_empty(inbox.id).await.unwrap_err() else {
        panic!("the inbox can be emptied");
    };
    let expired = api.query_empty(junk.id).await.unwrap();
    let asked = api.query_empty(trash.id).await.unwrap();
    let expected = Emptying {
        id: asked.id,
        messages: 4,
        kept: 0,
        has_older: false,
    };
    assert_eq!(asked, expected);
    let Error::Cancelled = api.action_empty(expired.id).await.unwrap_err() else {
        panic!("only the last question can be answered");
    };
    api.action_empty(asked.id).await.unwrap();
    let done = async {
        while folder(Role::Trash).await.messages > 0 || !fixture.folders.numbers("Trash").is_empty()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(PATIENCE, done).await.expect("it is empty");
    assert_eq!(fixture.folders.numbers("Spam"), [21, 22, 23]);
    assert_eq!(folder(Role::Junk).await.messages, 3);
    assert_eq!(folder(Role::Inbox).await.messages, 2);
}

/// What the folder pane shows for all inboxes together.
async fn unread_in_folder_pane(api: &Api) -> u32 {
    let mut sum = 0;
    for account in api.query_accounts().await.unwrap() {
        let folders = api.query_folders(account.id).await.unwrap();
        let inboxes = folders.iter().filter(|f| f.role == Some(Role::Inbox));
        sum += inboxes.map(|folder| folder.unread).sum::<u32>();
    }
    sum
}

/// Waits until this number was told, and checks that the folder pane has the same.
async fn tells(numbers: &mut mpsc::UnboundedReceiver<u32>, api: &Api, expected: u32) {
    while timeout(PATIENCE, numbers.recv()).await.unwrap().unwrap() != expected {}
    assert_eq!(unread_in_folder_pane(api).await, expected);
}

#[tokio::test]
async fn the_number_of_unread_messages_is_that_of_the_folder_pane() {
    let with_role = |attributes, uids| FakeFolder {
        attributes,
        ..FakeFolder::new(uids)
    };
    let mut inbox = FakeFolder::new(1..=6);
    inbox.set_flags(6, r"\Seen");
    let mut fixture = Fixture::with([
        ("INBOX", inbox),
        // Unread messages in other folders do not count.
        ("Archive", with_role(r"\Archive", 1..=2)),
        ("Trash", with_role(r"\Trash", 1..=1)),
        ("Lists", FakeFolder::new(1..=3)),
    ])
    .await;
    let api = fixture.api.clone();
    let (sender, mut numbers) = mpsc::unbounded_channel();
    let telling = api.unread(Duration::ZERO, move |count| {
        let _ = sender.send(count);
    });
    tells(&mut numbers, &api, 5).await;
    fixture.reaches(SyncState::UpToDate).await;

    let mailbox = fixture.inbox().await;
    let rows = api
        .query_messages(mailbox, false, 0, 10)
        .await
        .unwrap()
        .rows;
    let of = |position: usize| Targets::Messages {
        ids: vec![rows[position].id],
        mailbox: Some(mailbox),
    };
    let mark = async |position, value| {
        let marked = api.action_mark(of(position), Mark::Seen, value).await;
        marked.unwrap();
    };
    mark(1, true).await;
    tells(&mut numbers, &api, 4).await;
    mark(1, false).await;
    tells(&mut numbers, &api, 5).await;
    api.action_archive(of(2)).await.unwrap();
    tells(&mut numbers, &api, 4).await;
    api.action_delete(of(3), false).await.unwrap();
    tells(&mut numbers, &api, 3).await;

    // A new message, and one that was read with another program.
    fixture.folders.add("INBOX", mail_from(7, "a@example.org"));
    api.action_sync_now(fixture.account);
    tells(&mut numbers, &api, 4).await;
    let id = fixture.folders.all()["INBOX"].mails.keys().copied().max();
    let id = id.unwrap();
    fixture
        .folders
        .all()
        .get_mut("INBOX")
        .unwrap()
        .set_flags(id, r"\Seen");
    api.action_sync_now(fixture.account);
    tells(&mut numbers, &api, 3).await;

    api.action_remove_account(fixture.account).await.unwrap();
    tells(&mut numbers, &api, 0).await;
    api.close().await;
    timeout(PATIENCE, telling).await.unwrap().unwrap();
}

/// A long sync must not draw icons all the time.
#[tokio::test]
async fn while_much_changes_the_number_is_only_told_sometimes() {
    let mut fixture = Fixture::new(FakeFolder::new(1..=100)).await;
    let counter = |pause| {
        let (sender, numbers) = mpsc::unbounded_channel();
        fixture.api.unread(pause, move |count| {
            let _ = sender.send(count);
        });
        numbers
    };
    let (mut always, mut seldom) = (counter(Duration::ZERO), counter(NEVER));
    let api = fixture.api.clone();
    // It would have been told all of this.
    tells(&mut always, &api, 100).await;
    timeout(PATIENCE, seldom.recv()).await.unwrap().unwrap();
    let mailbox = fixture.inbox().await;
    fixture.reaches(SyncState::UpToDate).await;
    let rows = api
        .query_messages(mailbox, false, 0, 10)
        .await
        .unwrap()
        .rows;
    for (position, row) in rows.iter().enumerate() {
        let ids = vec![row.id];
        let target = Targets::Messages { ids, mailbox: None };
        api.action_mark(target, Mark::Seen, true).await.unwrap();
        let left = 99 - u32::try_from(position).unwrap();
        tells(&mut always, &api, left).await;
    }
    assert!(seldom.try_recv().is_err());
}

#[tokio::test]
async fn conversations_are_moved_and_deleted() {
    let reply = Mail {
        headers: "Subject: Message 2\r\nMessage-ID: <2@example.com>\r\n\
                  In-Reply-To: <1@example.com>\r\n\r\n"
            .to_owned(),
        ..Mail::new(2)
    };
    let mut inbox = FakeFolder::new([1, 3]);
    inbox.mails.insert(2, reply);
    let trash = FakeFolder {
        attributes: r"\Trash",
        ..FakeFolder::new([])
    };
    let mut fixture = Fixture::with([("INBOX", inbox), ("Trash", trash)]).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = fixture.api.clone();
    let inbox = fixture.inbox().await;
    let folders = api.query_folders(fixture.account).await.unwrap();
    let id = folders.iter().find(|f| f.name == "Trash").unwrap().id;
    let trash = Mailbox::Folder { id };
    let threads = async |mailbox| {
        let slice = api.query_messages(mailbox, true, 0, 10).await.unwrap();
        let rows = slice.rows.iter();
        rows.map(|row| (row.thread_size, row.thread_id))
            .collect::<Vec<_>>()
    };
    let mut conversations = threads(inbox).await;
    conversations.sort_unstable();
    let ids = vec![conversations[1].1];
    let targets = |mailbox| Targets::Conversations {
        ids: ids.clone(),
        mailbox,
    };
    let deleted = api.action_delete(targets(inbox), false).await.unwrap();
    assert_eq!(deleted, Deleted::Done);
    assert_eq!(threads(inbox).await.len(), 1);
    assert_eq!(threads(trash).await.len(), 1);

    let question = api.action_delete(targets(trash), false).await.unwrap();
    assert_eq!(question, Deleted::Confirm { messages: 2 });
    assert_eq!(threads(trash).await.len(), 1, "nothing has happened yet");
    api.action_delete(targets(trash), true).await.unwrap();
    assert!(threads(trash).await.is_empty());

    let error = api.action_archive(targets(inbox)).await;
    assert!(error.is_ok(), "there is nothing left of it");
    let left = Targets::Conversations {
        ids: vec![conversations[0].1],
        mailbox: inbox,
    };
    let error = api.action_archive(left).await.unwrap_err();
    assert_eq!(error.code(), "no_archive");
}

#[tokio::test]
async fn folders_are_changed_at_once() {
    let trash = FakeFolder {
        attributes: r"\Trash",
        ..FakeFolder::new([])
    };
    let folders = [
        ("INBOX", FakeFolder::new([])),
        ("Trash", trash),
        ("Work", FakeFolder::new([])),
        ("Work/A", FakeFolder::new([])),
    ];
    let mut fixture = Fixture::with(folders).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = fixture.api.clone();
    let account = fixture.account;
    let folder = async |name: &str| {
        let folders = api.query_folders(account).await.unwrap();
        folders.into_iter().find(|folder| folder.name == name)
    };
    for (name, can_change, can_contain) in [
        ("INBOX", false, true),
        ("Trash", false, false),
        ("Work", true, true),
    ] {
        let folder = folder(name).await.unwrap();
        assert_eq!(folder.can_change, can_change, "{name}");
        assert_eq!(folder.can_contain, can_contain, "{name}");
    }

    fixture
        .server
        .once("RENAME", [Step::finish("NO [NOPERM] no")]);
    let work = folder("Work").await.unwrap().id;
    let new = api.action_create_folder(account, Some(work), "Neu");
    let new = new.await.unwrap();
    api.action_rename_folder(work, "Büro").await.unwrap();
    let shown = folder("Büro/Neu").await.unwrap();
    assert_eq!(
        (shown.id, shown.path),
        (new, vec!["Büro".into(), "Neu".into()])
    );
    let error = api.action_create_folder(account, Some(work), "A").await;
    assert_eq!(error.unwrap_err().code(), "folder_exists");

    // An event reports that it was refused.
    let failure = loop {
        if let Some(failure) = api.query_failures().await.unwrap().pop() {
            break failure;
        }
        fixture.next_event().await;
    };
    let change = FailedChange::RenameFolder {
        name: "Work".to_owned(),
        new_name: "Büro".to_owned(),
    };
    assert_eq!((failure.change, failure.messages), (change, 0));
    assert!(folder("Work/Neu").await.is_some());

    // The same with another place. It is only offered where it is possible.
    let (inbox, inner) = (
        folder("INBOX").await.unwrap().id,
        folder("Work/A").await.unwrap().id,
    );
    let destinations = api.query_folder_destinations(inner).await.unwrap();
    let expected = FolderDestinations {
        top: true,
        top_folder: None,
        folders: vec![inbox, new],
    };
    assert_eq!(destinations, expected);
    let error = api.action_move_folder(work, Some(inner)).await;
    assert_eq!(error.unwrap_err().code(), "folder_protected");
    let id = failure.id;
    api.action_dismiss_failure(id).await.unwrap();
    fixture
        .server
        .once("RENAME", [Step::finish("NO [NOPERM] no")]);
    api.action_move_folder(inner, None).await.unwrap();
    assert_eq!(folder("A").await.unwrap().id, inner);
    let failure = loop {
        if let Some(failure) = api.query_failures().await.unwrap().pop() {
            break failure;
        }
        fixture.next_event().await;
    };
    let change = FailedChange::MoveFolder {
        name: "A".to_owned(),
    };
    assert_eq!(failure.change, change);
    assert!(folder("Work/A").await.is_some());

    let deletion = api.query_folder_deletion(work).await.unwrap();
    assert_eq!(
        deletion,
        FolderDeletion {
            subfolders: 2,
            messages: MessageFate::Trash
        }
    );
    api.action_delete_folder(work, false).await.unwrap();
    assert_eq!(api.query_folders(account).await.unwrap().len(), 2);
    let error = api.query_folder_deletion(work).await.unwrap_err();
    assert_eq!(error.code(), "folder_not_found");
}

/// Only search results say where a message is, and that follows what the user does at once.
#[tokio::test]
async fn found_messages_say_which_folders_they_are_in() {
    // The first one is the same message in both.
    let folders = [
        ("INBOX", FakeFolder::new(1..=2)),
        ("Trash", FakeFolder::new([])),
        ("Work", FakeFolder::new([1])),
    ];
    let mut fixture = Fixture::with(folders).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = fixture.api.clone();
    let folders = api.query_folders(fixture.account).await.unwrap();
    let id = |name: &str| folders.iter().find(|f| f.name == name).unwrap().id;
    let (inbox, trash, work) = (id("INBOX"), id("Trash"), id("Work"));
    let find = async |query: &str| {
        let found = api.query_search(query.to_owned(), None).await.unwrap().ids;
        assert_eq!(found.len(), 1, "{query}");
        found[0]
    };
    let (both, one) = (find("message 1").await, find("message 2").await);
    let places = async |id| {
        let rows = api.query_rows(vec![id], String::new()).await.unwrap();
        assert_eq!(rows.len(), 1);
        rows[0].folders.clone()
    };
    let sorted = |mut ids: Vec<i64>| {
        ids.sort_unstable();
        ids
    };
    assert_eq!(places(both).await, sorted(vec![inbox, work]));
    assert_eq!(places(one).await, [inbox]);

    let list = api.query_messages(Mailbox::Inboxes, false, 0, 10).await;
    let list = list.unwrap().rows;
    assert_eq!(list.len(), 2);
    let conversation = api.query_conversation(both).await.unwrap();
    assert!(!conversation.is_empty());
    let mut others = list.iter().chain(&conversation);
    assert!(others.all(|row| row.folders.is_empty()));

    let within = |id, folder| Targets::Messages {
        ids: vec![id],
        mailbox: Some(Mailbox::Folder { id: folder }),
    };
    // Whether the server knows of it yet makes no difference.
    api.action_move(within(one, inbox), work).await.unwrap();
    assert_eq!(places(one).await, [work]);
    let undone = api.query_undo().await.unwrap();
    api.action_undo(Some(undone.id)).await.unwrap().unwrap();
    assert_eq!(places(one).await, [inbox]);
    let deleted = api.action_delete(within(both, inbox), false).await;
    assert_eq!(deleted.unwrap(), Deleted::Done);
    assert_eq!(places(both).await, sorted(vec![trash, work]));
}

/// Like at GMX, where no folder says that it is the archive.
#[tokio::test]
async fn folders_can_be_chosen_for_something() {
    let folders = [
        ("INBOX", FakeFolder::new(1..=3)),
        ("Bin", FakeFolder::new([])),
        ("Old", FakeFolder::new([])),
        ("Paper", FakeFolder::new([])),
    ];
    let mut fixture = Fixture::with(folders).await;
    fixture.reaches(SyncState::UpToDate).await;
    let api = fixture.api.clone();
    let account = fixture.account;
    let folder = async |name: &str| {
        let folders = api.query_folders(account).await.unwrap();
        folders.into_iter().find(|f| f.name == name).unwrap()
    };
    let (bin, old, paper) = (
        folder("Bin").await.id,
        folder("Old").await.id,
        folder("Paper").await.id,
    );
    let choice = async |role| {
        let choices = api.query_folder_choices(account).await.unwrap();
        assert_eq!(choices.len(), 5);
        choices.into_iter().find(|c| c.role == role).unwrap()
    };
    let nothing = FolderChoice {
        role: Role::Archive,
        chosen: None,
        found: None,
    };
    assert_eq!(choice(Role::Archive).await, nothing);
    assert_eq!(choice(Role::Trash).await.found, Some(bin), "by its name");

    let inbox = fixture.inbox().await;
    let rows = async |mailbox| {
        let slice = api.query_messages(mailbox, false, 0, 10).await.unwrap();
        slice.rows.iter().map(|row| row.id).collect::<Vec<_>>()
    };
    let targets = |id: i64, mailbox| Targets::Messages {
        ids: vec![id],
        mailbox: Some(mailbox),
    };
    let ids = rows(inbox).await;
    let error = api.action_archive(targets(ids[0], inbox)).await;
    assert_eq!(error.unwrap_err().code(), "no_archive");

    // The interface hears of it, and everything uses the folder at once. The changes of the first
    // sync are not reported here.
    let (sender, mut events) = mpsc::unbounded_channel();
    api.events(move |event| drop(sender.send(event)));
    let choose = api.action_choose_folder(account, Role::Archive, Some(old));
    choose.await.unwrap();
    let is_reported = |event: &Event| match event {
        Event::Changed { folders, .. } => folders.contains(&old),
        Event::DownloadFailed { .. }
        | Event::PicturesFailed { .. }
        | Event::UnsubscribeEnded { .. } => false,
    };
    while !is_reported(&timeout(PATIENCE, events.recv()).await.unwrap().unwrap()) {}
    assert_eq!(folder("Old").await.role, Some(Role::Archive));
    api.action_archive(targets(ids[0], inbox)).await.unwrap();
    assert_eq!(rows(Mailbox::Folder { id: old }).await, [ids[0]]);

    let choose = api.action_choose_folder(account, Role::Trash, Some(paper));
    choose.await.unwrap();
    let deleted = api.action_delete(targets(ids[1], inbox), false).await;
    assert_eq!(deleted.unwrap(), Deleted::Done);
    let trash = Mailbox::Folder { id: paper };
    assert_eq!(rows(trash).await, [ids[1]]);
    let question = api.action_delete(targets(ids[1], trash), false).await;
    assert_eq!(question.unwrap(), Deleted::Confirm { messages: 1 });

    // Listing the folders again changes nothing about it.
    api.action_sync_now(account);
    fixture.server.received("LIST", 2).await;
    fixture.reaches(SyncState::UpToDate).await;
    assert_eq!(folder("Old").await.role, Some(Role::Archive));
    assert_eq!(folder("Paper").await.role, Some(Role::Trash));
    assert_eq!(folder("Bin").await.role, None);
    assert!(folder("Bin").await.can_change);
    assert_eq!(fixture.folders.numbers("Old").len(), 1);
    assert_eq!(fixture.folders.numbers("Paper").len(), 1);

    let choose = api.action_choose_folder(account, Role::Junk, Some(old));
    assert_eq!(choose.await.unwrap_err().code(), "folder_protected");
    let choose = api.action_choose_folder(account, Role::Trash, None);
    choose.await.unwrap();
    assert_eq!(folder("Bin").await.role, Some(Role::Trash));
    assert_eq!(folder("Paper").await.role, None);
}
