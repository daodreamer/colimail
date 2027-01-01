//! Runs what users do with private content everywhere, and looks for it in the log files and in the
//! export. This is a test binary of its own, because the log is that of the whole process.

#[path = "support/outbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::{
    fs,
    io::{Cursor, Read},
    panic::{AssertUnwindSafe, resume_unwind},
    sync::Arc,
    time::Duration,
};

use futures_util::FutureExt;
use mail_engine::{
    SecretStore, Web,
    api::{ApiError, Mailbox, Mark, MessageRow, Opened, SyncState, Targets},
    outbox::OutboxState,
    preferences::Preferences,
    proxies::NoProxies,
    setup::{Encryption, PasswordInput, ServerSettings},
    unsubscribe::UnsubscribeState,
};
use mail_log::{Logger, export, replace_panic_hook};
use mail_proto::web::testing::FakeNames;
use mail_store::{MemorySecretStore, USER_SESSION};
use mail_test_server::{FakeSupabase, FakeWeb, Fault, SmtpStep, Step, UserFault, WebAnswer};
use user_session::{GoogleLogin, Server, UserSession};
use zip::ZipArchive;

use support::{
    mailbox::{FakeFolder, Mail},
    *,
};

/// A word that only has characters that logs may contain, so that no filter helps.
const MARKER: &str = "Zebra";

fn marked_mail() -> Mail {
    Mail {
        headers: format!(
            "Subject: {MARKER} subject\r\nFrom: {MARKER} name <{MARKER}@example.com>\r\n\
             Message-ID: <{MARKER}@example.com>\r\n\r\n"
        ),
        body: format!("{MARKER} text\r\n"),
        ..Mail::new(1)
    }
}

/// How servers explain a refusal, with a code that they have made up.
fn refusal() -> [Step; 1] {
    [Step::finish(
        "NO [ZEBRA] Zebra user@example.com is not allowed",
    )]
}

/// Signs in to Colimail itself, with every kind of trouble. Returns the codes.
async fn use_user_session(logged: impl Fn(&str) -> bool) -> [String; 2] {
    const EMAIL: &str = "zebra-user@example.com";
    let server = FakeSupabase::start().await;
    let secrets = Arc::new(MemorySecretStore::default());
    let address = Server::new(&server.url(), FakeSupabase::KEY);
    let session = UserSession::new(address, Arc::clone(&secrets) as _);
    let refusal = |status| {
        let body = r#"{"code":"zebra","message":"zebra-user@example.com is unknown"}"#;
        UserFault::Reply(status, body.to_owned())
    };
    let sign_in = async || {
        server.pass_minute();
        session.request_code(EMAIL, "en").await.unwrap();
        let code = server.code(EMAIL).unwrap();
        let typed = code.as_str().into();
        session
            .sign_in_with_code(EMAIL, &typed, "en")
            .await
            .unwrap();
        code
    };

    session
        .request_code("zebra@exa_mple", "en")
        .await
        .unwrap_err();
    server.fail(refusal(400));
    session.request_code(EMAIL, "en").await.unwrap_err();
    let wrong = "Zebra".into();
    let result = session.sign_in_with_code(EMAIL, &wrong, "en").await;
    result.unwrap_err();
    let login = GoogleLogin {
        id_token: "secret-zebra".into(),
        access_token: "secret-zebra".into(),
        nonce: "secret-zebra".into(),
    };
    let login = async { Ok::<_, user_session::Error>(login) };
    session.sign_in_with_google(login, "en").await.unwrap_err();

    server.set_lifetime(60);
    let first = sign_in().await;
    for fault in [refusal(400), refusal(503), UserFault::Lose] {
        server.fail(fault);
        session.access_token().await.unwrap_err();
    }
    session.access_token().await.unwrap();
    // The refresh before the sign-out fails, and nobody waits for that.
    server.fail(refusal(500));
    session.sign_out().await.unwrap();
    let reported = async {
        while !logged("the server was not told") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, reported).await.unwrap();
    let second = sign_in().await;
    server.end_sessions();
    session.access_token().await.unwrap_err();
    secrets.set(USER_SESSION, b"secret-zebra").unwrap();
    session.status().await.unwrap();
    [first, second]
}

#[tokio::test(flavor = "multi_thread")]
async fn neither_logs_nor_the_export_have_private_content() {
    // The new hook does not say what is wrong if this fails.
    if let Err(panic) = AssertUnwindSafe(run()).catch_unwind().await {
        let message = panic.downcast_ref::<String>();
        eprintln!("{}", message.map_or("", String::as_str));
        resume_unwind(panic);
    }
}

async fn run() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    replace_panic_hook();
    Logger::start(&logs).unwrap().install();

    let logged = |text: &str| {
        mail_log::flush(PATIENCE);
        let log = fs::read_to_string(logs.join("colimail-000001.log")).unwrap();
        log.contains(text)
    };

    let web = FakeWeb::start(&["zebra.example"]).await;
    let mut inbox = FakeFolder::new([]);
    inbox.add(marked_mail());
    // An advertisement, and one that cannot be read.
    for (number, body) in [(2, "30% off! Buy now with code ZEBRA30."), (3, "")] {
        inbox.add(Mail {
            headers: format!(
                "Subject: {MARKER} sale: 30% off everything\r\n\
                 From: {MARKER} shop <{MARKER}-shop@example.com>\r\n\
                 List-Unsubscribe: <mailto:{MARKER}@example.com>\r\n\
                 Message-ID: <{MARKER}-{number}@example.com>\r\n\r\n"
            ),
            body: format!("{body}\r\n"),
            ..Mail::new(number)
        });
    }
    let mut other = FakeFolder::new([]);
    other.add(Mail {
        headers: format!(
            "Authentication-Results: mx; dkim=pass header.d=zebra.example\r\n\
             DKIM-Signature: d=zebra.example; s=k; b=x; h=List-Unsubscribe:List-Unsubscribe-Post\r\n\
             Subject: {MARKER} news\r\nFrom: {MARKER} <{MARKER}-list@zebra.example>\r\n\
             List-Id: <{MARKER}.example>\r\n\
             List-Unsubscribe: <https://zebra.example:{}/{MARKER}?{MARKER}-token>\r\n\
             List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\n",
            web.port()
        ),
        ..Mail::new(1)
    });
    let mut fixture = Fixture::with([
        ("INBOX", inbox),
        ("Zebra folder", other),
        ("Drafts", folder(r"\Drafts")),
        ("Sent", folder(r"\Sent")),
        ("Trash", folder(r"\Trash")),
    ])
    .await;
    let account = fixture.account;

    // Searching, also for what the search engine could take for its own language.
    for query in ["Zebra", "\"Zebra", "Zebra* NEAR(", "from:Zebra@example.com"] {
        fixture
            .api()
            .query_search(query.to_owned(), None)
            .await
            .unwrap();
    }

    // Suggesting people, which finds the senders of the messages there.
    let find = fixture
        .api()
        .query_addresses("Zebra".to_owned(), account, Vec::new());
    assert_eq!(find.await.unwrap().len(), 3);
    let hide = fixture
        .api()
        .action_hide_address("Zebra@example.com".to_owned());
    hide.await.unwrap();

    // Reading a message that the server does not hand out at first.
    let folders = fixture.api().query_folders(account).await.unwrap();
    let id_of = |name: &str| folders.iter().find(|f| f.name == name).unwrap().id;
    let (inbox, other) = (id_of("INBOX"), id_of("Zebra folder"));
    let mailbox = Mailbox::Folder { id: inbox };
    let slice = fixture.api().query_messages(mailbox, false, 0, 10);
    let slice = slice.await.unwrap().rows;
    let id_of = |start: &str| {
        let mut rows = slice.iter();
        let is_it = |row: &&MessageRow| row.subject.as_deref().unwrap().starts_with(start);
        rows.find(is_it).unwrap().id
    };
    let (message, sale) = (id_of("Zebra subject"), id_of("Zebra sale"));
    fixture.api().query_message(message).await.unwrap();

    // Sorting messages, also older ones and with a mistake of the database, and correcting that.
    let preferences = Preferences {
        sort_promotions: true,
        ..Preferences::default()
    };
    let change = fixture.api().action_change_preferences(preferences);
    change.await.unwrap();
    fixture.api().query_message(sale).await.unwrap();
    let is_promotion =
        async |fixture: &Fixture| fixture.api().query_promotions().await.unwrap().messages == 1;
    fixture
        .until("promotion", async || is_promotion(&fixture).await)
        .await;
    let targets = || Targets::Messages {
        ids: vec![sale],
        mailbox: None,
    };
    for is_wanted in [false, true] {
        let sort = fixture.api().action_sort(targets(), is_wanted);
        assert_eq!(sort.await.unwrap().senders, ["zebra-shop@example.com"]);
    }
    fixture.api().action_undo(None).await.unwrap().unwrap();
    // Learning that nobody reads what a sender writes, also with a mistake of the database.
    let learn = fixture.store.write(|tx| {
        Ok(tx.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON learned_senders
             BEGIN SELECT RAISE(ABORT, 'Zebra user@example.com'); END;
             DELETE FROM sorted_senders;
             INSERT INTO dealings (message_id, account_id, address, is_look, at)
             SELECT 1000 + value, (SELECT min(id) FROM accounts), 'zebra-shop@example.com', 0,
                 value * 86400 FROM json_each('[1, 2, 3, 4]')",
        )?)
    });
    learn.await.unwrap();
    fixture
        .api()
        .action_shown(sale, 9000, false, true)
        .await
        .unwrap();
    fixture
        .until("error while learning", async || {
            logged("cannot sort the messages of a sender")
        })
        .await;
    let repair = fixture
        .store
        .write(|tx| Ok(tx.execute_batch("DROP TRIGGER broken")?));
    repair.await.unwrap();
    let break_it = fixture.store.write(|tx| {
        Ok(tx.execute_batch(
            "UPDATE messages SET kind_rules = 0;
             DELETE FROM settings WHERE key = 'sorting.rules';
             CREATE TRIGGER broken BEFORE UPDATE OF kind ON messages
             BEGIN SELECT RAISE(ABORT, 'Zebra user@example.com'); END",
        )?)
    });
    break_it.await.unwrap();
    fixture.restart();
    fixture
        .until("error while sorting", async || {
            logged("cannot sort older messages")
        })
        .await;
    let repair = fixture
        .store
        .write(|tx| Ok(tx.execute_batch("DROP TRIGGER broken")?));
    repair.await.unwrap();
    fixture.restart();
    fixture
        .until("sorted", async || {
            let sql = "SELECT count(*) FROM settings WHERE key = 'sorting.rules'";
            fixture.count(sql).await == 1
        })
        .await;

    // Leaving a mailing list, with every kind of failure.
    let names = FakeNames::knowing("zebra.example", "127.0.0.1");
    let reachable = Web::with(&names, NoProxies).trusting(web.authority());
    fixture.web = Web::with(&names, NoProxies);
    fixture.restart();
    let mailbox = Mailbox::Folder { id: other };
    let slice = fixture.api().query_messages(mailbox, false, 0, 10);
    let news = slice.await.unwrap().rows[0].id;
    let state = async |fixture: &Fixture| match fixture.api().query_message(news).await.unwrap() {
        Opened::Ready { unsubscribe, .. } => Some(unsubscribe.unwrap().state),
        Opened::Downloading => None,
    };
    let leave = async |fixture: &Fixture, code: Option<&str>| {
        fixture
            .until("news", async || state(fixture).await.is_some())
            .await;
        fixture.api().action_unsubscribe(news).await.unwrap();
        fixture
            .until("unsubscribed", async || {
                match state(fixture).await.unwrap() {
                    UnsubscribeState::Failed { error } => Some(&*error.code) == code,
                    UnsubscribeState::Requested { .. } => code.is_none(),
                    _ => false,
                }
            })
            .await;
    };
    leave(&fixture, Some("unsubscribe_unsafe")).await;
    fixture.web = Web::with(&names, NoProxies).allowing_local();
    fixture.restart();
    leave(&fixture, Some("unsubscribe_unreachable")).await;
    fixture.web = reachable;
    fixture.restart();
    web.answer(WebAnswer::Drop);
    leave(&fixture, Some("unsubscribe_unanswered")).await;
    web.answer(WebAnswer::Status(404, "x-zebra: Zebra\r\n"));
    leave(&fixture, Some("unsubscribe_refused")).await;
    leave(&fixture, None).await;
    assert_eq!(web.requests().len(), 3);

    // Changes that the server refuses.
    fixture.server.always("UID STORE", refusal());
    let targets = Targets::Messages {
        ids: vec![message],
        mailbox: None,
    };
    let mark = fixture.api().action_mark(targets, Mark::Flagged, true);
    mark.await.unwrap();
    fixture.server.always("RENAME", refusal());
    let rename = fixture.api().action_rename_folder(other, "Zebra again");
    rename.await.unwrap();
    fixture
        .until("refused changes", async || {
            fixture.api().query_failures().await.unwrap().len() == 2
        })
        .await;

    // A login that is refused while an account is added.
    let address = |port| ServerSettings {
        host: "127.0.0.1".to_owned(),
        port,
        tls: Encryption::Implicit,
    };
    let input = PasswordInput {
        email: "Zebra-2@example.com".to_owned(),
        display_name: Some(MARKER.to_owned()),
        login_name: None,
        password: "Zebra-secret".into(),
        imap: address(fixture.server.address().port()),
        smtp: address(fixture.smtp.address().port()),
        check_outgoing: true,
    };
    let answer = "NO [AUTHENTICATIONFAILED] Zebra-2@example.com is unknown";
    for command in ["LOGIN", "AUTHENTICATE"] {
        fixture.server.once(command, [Step::finish(answer)]);
    }
    let added = fixture.api().action_add_password_account(input).await;
    let error = ApiError::from(added.unwrap_err());
    assert_eq!(error.code, "login_refused");
    assert!(error.server_text.unwrap().contains(MARKER));

    // Sending, with every kind of answer.
    let refused = |code: u16| Fault::Reply(format!("{code} Zebra a@example.com"));
    for step in [SmtpStep::Rcpt, SmtpStep::End] {
        fixture.smtp.fail(step, refused(550), 1);
        fixture.send(fixture.content("Zebra refused")).await;
        let entry = fixture.is(OutboxState::Failed).await;
        fixture.api().action_retry_sending(entry.id).await.unwrap();
        fixture.is_done().await;
    }
    let lost = Fault::AcceptWith("Zebra".to_owned());
    fixture.smtp.fail(SmtpStep::End, lost, 1);
    fixture.server.always("APPEND", refusal());
    fixture.send(fixture.content("Zebra unknown")).await;
    let entry = fixture.is(OutboxState::Unknown).await;
    fixture.api().action_confirm_sent(entry.id).await.unwrap();
    let entry = fixture.is(OutboxState::Uncopied).await;
    fixture.api().action_dismiss_copy(entry.id).await.unwrap();

    // A draft with a file, which the server does not take.
    let window = fixture.api().open_composition(Some(account));
    let file = fixture.api().start_file(window, "Zebra.pdf", 5).unwrap();
    fixture
        .api()
        .add_file_part(window, &file, 0, b"Zebra")
        .unwrap();
    fixture.api().finish_file(window, &file).await.unwrap();
    let draft = fixture.content("Zebra draft");
    fixture.api().save_draft(window, draft).await.unwrap();
    let missing = dir.path().join("Zebra.txt");
    fixture
        .api()
        .offer_files(window, vec![missing])
        .await
        .unwrap();
    // Then it is uploaded at once.
    fixture.api().close_composition(window).await.unwrap();
    fixture
        .until("refused draft", async || logged("cannot upload a draft"))
        .await;

    // The IMAP parser panics on this and quotes it.
    let answer = "* OK [ALERT]\u{4e2d}Zebra user@example.com";
    let broken = [Step::line(answer), Step::finish("OK done")];
    let commands = fixture.server.commands();
    let lists = commands.iter().filter(|c| c.starts_with("LIST")).count();
    fixture.server.once("LIST", broken);
    fixture.api().action_sync_now(account);
    // It is asked again after the panic.
    fixture.server.received("LIST", lists + 2).await;
    fixture.is_synced().await;

    // A database that explains what is wrong with a value.
    let break_it = fixture.store.write(|tx| {
        Ok(tx.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON placements
             BEGIN SELECT RAISE(ABORT, 'Zebra user@example.com'); END",
        )?)
    });
    break_it.await.unwrap();
    fixture.folders.add("INBOX", marked_mail());
    fixture.api().action_sync_now(account);
    let state = async |fixture: &Fixture| {
        let accounts = fixture.api().query_accounts().await.unwrap();
        accounts[0].status.state
    };
    fixture
        .until("database error", async || logged("SQLite code"))
        .await;
    let repair = fixture
        .store
        .write(|tx| Ok(tx.execute_batch("DROP TRIGGER broken")?));
    repair.await.unwrap();

    // A login that is refused.
    let answer = "NO [AUTHENTICATIONFAILED] Zebra user@example.com";
    for command in ["LOGIN", "AUTHENTICATE"] {
        fixture.server.always(command, [Step::finish(answer)]);
    }
    fixture.restart();
    fixture
        .until("refused login", async || {
            state(&fixture).await == SyncState::LoginRequired
        })
        .await;

    let codes = use_user_session(logged).await;

    for file in ["mail.db", "master-key"] {
        fs::write(dir.path().join(file), MARKER).unwrap();
    }
    let archive = export(&logs, "about this").unwrap();
    let mut archive = ZipArchive::new(Cursor::new(archive)).unwrap();
    let mut exported = String::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        exported += &file.name().unwrap();
        file.read_to_string(&mut exported).unwrap();
    }
    let log = fs::read_to_string(logs.join("colimail-000001.log")).unwrap();
    assert!(exported.ends_with(&log));
    for expected in [
        "account added",
        "the account is up to date",
        "the interface got an error code=\"login_refused\"",
        "a change was given up",
        "cannot change a folder",
        "message sent",
        "left a mailing list",
        "sorting older messages",
        "code=\"unsubscribe_refused\"",
        "the server answered with status 404",
        "a message was not sent",
        "a sent message has no copy",
        "cannot upload a draft",
        "panicked at imap-proto-",
        "SQLite code",
        "login refused",
        "(unknown code)",
        "the user signed in",
        "the user signed out",
        "the session was refreshed",
        "cannot refresh the session",
        "the server has ended the session",
        "the saved session is unusable",
        "the server was not told that a session has ended",
    ] {
        assert!(log.contains(expected), "{expected:?} is not in\n{log}");
    }
    // Nothing needed the last filter, which would hide a mistake here.
    assert!(!log.contains("(removed)"), "{log}");
    let path = dir.path().display().to_string();
    for private in [
        "zebra",
        "example",
        "secret",
        "127.0.0.1",
        &path.to_lowercase(),
        &codes[0],
        &codes[1],
    ] {
        let mut lines = exported.lines();
        let line = lines.find(|line| line.to_lowercase().contains(private));
        assert!(line.is_none(), "{private}: {line:?}");
    }
}
