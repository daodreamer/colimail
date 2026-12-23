//! IMAP connections against a server that misbehaves on command.

use std::{
    future::{pending, ready},
    net::TcpListener,
    sync::Arc,
    time::Duration,
};

use mail_proto::{
    ErrorKind,
    imap::{
        Connection, Connector, Copied, Flag, FolderRole, ImapError, ImapSession, Item, Login,
        ServerAddress, TlsMode, UidSet,
    },
    secrecy::SecretString,
};
use mail_test_server::{FakeServer, GREETING, Step, give_up, pass_time};
use tokio::{
    sync::Notify,
    time::{Instant, sleep, timeout},
};

/// How long the connections in these tests wait for an answer. No computer is too slow for that.
/// Tests that need the limit move the clock.
const PATIENCE: Duration = Duration::from_hours(1);

fn address(server: &FakeServer, tls: TlsMode) -> ServerAddress {
    ServerAddress {
        host: "127.0.0.1".to_owned(),
        port: server.address().port(),
        tls,
    }
}

fn password(password: &str) -> Login {
    Login::Password {
        user: "user@example.com".to_owned(),
        password: SecretString::from(password),
    }
}

fn token() -> Login {
    Login::AccessToken {
        user: "user@example.com".to_owned(),
        token: SecretString::from("token"),
    }
}

async fn connect_with(server: &FakeServer, login: &Login) -> Result<Connection, ImapError> {
    let connector = Connector::trusting(server.authority()).unwrap();
    let address = address(server, TlsMode::Implicit);
    connector
        .answer_timeout(PATIENCE)
        .connect(&address, login)
        .await
}

async fn connect(server: &FakeServer) -> Connection {
    connect_with(server, &password("secret")).await.unwrap()
}

/// `Connection` does not implement `Debug`, which `unwrap_err` needs.
async fn connect_error(server: &FakeServer, login: &Login) -> ImapError {
    match connect_with(server, login).await {
        Ok(_) => panic!("connected"),
        Err(error) => error,
    }
}

fn uids(uids: &[u32]) -> UidSet {
    UidSet::from_uids(uids.iter().copied()).unwrap()
}

#[tokio::test]
async fn password_login_uses_what_the_server_offers() {
    // `\0user@example.com\0pä"ss` and the same for XOAUTH2, in base64.
    const PLAIN: &str = "AHVzZXJAZXhhbXBsZS5jb20AcMOkInNz";
    const XOAUTH2: &str = "dXNlcj11c2VyQGV4YW1wbGUuY29tAWF1dGg9QmVhcmVyIHRva2VuAQE=";

    let password = password("pä\"ss");
    for (capabilities, login, expected) in [
        (
            "AUTH=PLAIN SASL-IR",
            &password,
            format!("AUTHENTICATE PLAIN {PLAIN}"),
        ),
        ("AUTH=PLAIN", &password, "AUTHENTICATE PLAIN".to_owned()),
        (
            "IDLE",
            &password,
            r#"LOGIN "user@example.com" "pä\"ss""#.to_owned(),
        ),
        (
            "AUTH=XOAUTH2 SASL-IR",
            &token(),
            format!("AUTHENTICATE XOAUTH2 {XOAUTH2}"),
        ),
    ] {
        let server = FakeServer::start().await;
        server.set_capabilities(&format!("IMAP4rev1 {capabilities}"));
        let connection = connect_with(&server, login).await.unwrap();
        assert!(connection.is_usable());
        assert_eq!(server.commands(), ["CAPABILITY", &expected, "CAPABILITY"]);
    }
}

#[tokio::test]
async fn credentials_are_not_sent_if_the_server_cannot_use_them() {
    for (capabilities, login) in [
        ("LOGINDISABLED", password("secret")),
        ("AUTH=PLAIN", token()),
    ] {
        let server = FakeServer::start().await;
        server.set_capabilities(&format!("IMAP4rev1 {capabilities}"));
        let error = connect_error(&server, &login).await;
        assert!(matches!(error, ImapError::Unsupported(_)), "{error}");
        assert_eq!(error.kind(), ErrorKind::Permanent);
        assert_eq!(server.commands(), ["CAPABILITY"]);
    }

    let server = FakeServer::start().await;
    let error = connect_error(&server, &password("a\r\nb")).await;
    assert!(matches!(error, ImapError::InvalidInput));
    assert_eq!(server.commands(), ["CAPABILITY"]);
}

#[tokio::test]
async fn login_errors_are_classified() {
    for (answer, kind) in [
        (
            "NO [AUTHENTICATIONFAILED] Invalid credentials",
            ErrorKind::LoginRequired,
        ),
        (
            "NO [ALERT] Please log in via your web browser",
            ErrorKind::LoginRequired,
        ),
        ("NO LOGIN failed.", ErrorKind::LoginRequired),
        (
            "NO [UNAVAILABLE] Temporary authentication failure.",
            ErrorKind::Retry,
        ),
        (
            "NO [ALERT] Too many simultaneous connections. (Failure)",
            ErrorKind::Retry,
        ),
        ("BAD Command Argument Error. 11", ErrorKind::Permanent),
    ] {
        for capabilities in ["IDLE", "AUTH=PLAIN SASL-IR"] {
            let server = FakeServer::start().await;
            server.set_capabilities(&format!("IMAP4rev1 {capabilities}"));
            server.always("LOGIN", [Step::finish(answer)]);
            server.always("AUTHENTICATE", [Step::finish(answer)]);
            let error = connect_error(&server, &password("secret")).await;
            assert_eq!(error.kind(), kind, "{answer}: {error}");
        }
    }
}

/// XOAUTH2 reports an error in a challenge, and only ends the command after an empty answer.
#[tokio::test]
async fn refused_access_token_requires_a_new_login() {
    let server = FakeServer::start().await;
    server.set_capabilities("IMAP4rev1 AUTH=XOAUTH2 SASL-IR");
    server.once(
        "AUTHENTICATE",
        [
            Step::line("+ eyJzdGF0dXMiOiI0MDAifQ=="),
            Step::Read,
            Step::finish("NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)"),
        ],
    );
    let error = connect_error(&server, &token()).await;
    let ImapError::LoginRefused(refusal) = &error else {
        panic!("{error}");
    };
    assert_eq!(refusal.code(), Some("AUTHENTICATIONFAILED"));
    assert_eq!(refusal.text(), "Invalid credentials (Failure)");
    assert_eq!(error.kind(), ErrorKind::LoginRequired);
}

#[tokio::test]
async fn failures_before_the_login_can_be_retried() {
    let server = FakeServer::start().await;
    let login = password("secret");
    let steps: [(Vec<Step>, &str); 4] = [
        (Step::bye("[UNAVAILABLE] too busy").into(), "closed"),
        (vec![Step::Disconnect], "lost"),
        (vec![Step::Stall], "in time"),
        (vec![Step::Wait(PATIENCE * 3)], "in time"),
    ];
    for (steps, expected) in steps {
        server.once(GREETING, steps);
        let start = Instant::now();
        let error = give_up(server.is_waiting(), connect_error(&server, &login)).await;
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(error.kind(), ErrorKind::Retry, "{error}");
        assert!(start.elapsed() < PATIENCE * 3);
    }

    // The port was free a moment ago.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let mut address = ServerAddress {
        host: "127.0.0.1".to_owned(),
        port: port.unwrap().port(),
        tls: TlsMode::Implicit,
    };
    let connector = Connector::new().unwrap();
    let Err(error) = connector.connect(&address, &login).await else {
        panic!("connected to a closed port");
    };
    assert!(matches!(error, ImapError::Network(_)), "{error}");
    address.host = "does-not-exist.invalid".to_owned();
    let Err(error) = connector.connect(&address, &login).await else {
        panic!("connected to a host that does not exist");
    };
    assert_eq!(error.kind(), ErrorKind::Retry, "{error}");
}

#[tokio::test]
async fn nothing_is_sent_to_a_server_with_an_untrusted_certificate() {
    let server = FakeServer::start().await;
    let other = FakeServer::start().await;
    for connector in [Connector::new(), Connector::trusting(other.authority())] {
        let address = address(&server, TlsMode::Implicit);
        let connector = connector.unwrap();
        let Err(error) = connector.connect(&address, &password("secret")).await else {
            panic!("accepted the certificate");
        };
        assert!(matches!(error, ImapError::Certificate), "{error}");
    }
    assert!(server.commands().is_empty());
}

#[tokio::test]
async fn starttls_comes_before_the_login_or_there_is_none() {
    let server = FakeServer::start_plain().await;
    let connector = Connector::trusting(server.authority()).unwrap();
    let address = address(&server, TlsMode::StartTls);
    let login = password("secret");
    connector.connect(&address, &login).await.unwrap();
    let names: Vec<_> = server
        .commands()
        .iter()
        .map(|command| command.split(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["STARTTLS", "CAPABILITY", "LOGIN", "CAPABILITY"]);

    for steps in [
        [Step::finish("BAD unknown command")],
        [Step::finish("NO not today")],
    ] {
        server.once("STARTTLS", steps);
        let Err(error) = connector.connect(&address, &login).await else {
            panic!("connected without TLS");
        };
        assert!(matches!(error, ImapError::Unsupported(_)), "{error}");
    }
    // An attacker could claim this to keep the client from using TLS.
    server.once(GREETING, [Step::line("* PREAUTH welcome")]);
    assert!(connector.connect(&address, &login).await.is_err());
    assert_eq!(server.commands().len(), 6, "no more logins");
}

/// Answers that an attacker sends ahead of the encryption must not count afterwards.
#[tokio::test]
async fn plain_text_before_starttls_is_discarded() {
    let server = FakeServer::start_plain().await;
    let injected = "OK go\r\n* CAPABILITY IMAP4rev1 AUTH=INJECTED";
    server.once("STARTTLS", [Step::finish(injected)]);
    let connector = Connector::trusting(server.authority()).unwrap();
    let address = address(&server, TlsMode::StartTls);
    let connection = connector.connect(&address, &password("secret")).await;
    assert!(!connection.unwrap().capabilities().has("AUTH=INJECTED"));
}

#[tokio::test]
async fn folders_are_listed_with_their_roles() {
    let server = FakeServer::start().await;
    server.once(
        "LIST",
        [
            Step::line(r#"* LIST (\HasNoChildren) "/" "INBOX""#),
            Step::line(r#"* LIST (\HasChildren \Noselect) "/" "[Gmail]""#),
            Step::line(r#"* LIST (\All \HasNoChildren) "/" "[Gmail]/All Mail""#),
            Step::line(r#"* LIST (\HasNoChildren \Important) "/" "[Gmail]/Important""#),
            Step::line("* LIST (\\Sent) \"/\" {9}\r\nSent \"1\" "),
            Step::line(r#"* LIST () "\\" "a \"b\" \\c""#),
            Step::line("* LIST () \"/\" {3}\r\na\\b"),
            Step::line(r#"* LIST (\NonExistent) "/" Gone"#),
            Step::line(r#"* LIST () NIL &ZeVnLIqe-"#),
            Step::finish("OK done"),
        ],
    );
    let mut connection = connect(&server).await;
    let folders = connection.list_folders().await.unwrap();
    let summary: Vec<_> = folders
        .iter()
        .map(|folder| (&*folder.name, folder.role, folder.selectable))
        .collect();
    assert_eq!(
        summary,
        [
            ("INBOX", Some(FolderRole::Inbox), true),
            ("[Gmail]", None, false),
            ("[Gmail]/All Mail", Some(FolderRole::All), true),
            ("[Gmail]/Important", None, true),
            ("Sent \"1\" ", Some(FolderRole::Sent), true),
            (r#"a "b" \c"#, None, true),
            (r"a\b", None, true),
            ("Gone", None, false),
            ("&ZeVnLIqe-", None, true),
        ]
    );
    assert_eq!(folders[0].delimiter.as_deref(), Some("/"));
    assert_eq!(folders[5].delimiter.as_deref(), Some(r"\"));
    assert_eq!(folders[8].delimiter, None);
}

#[tokio::test]
async fn selecting_reports_the_state_of_the_folder() {
    let server = FakeServer::start().await;
    server.set_capabilities("IMAP4rev1 CONDSTORE");
    server.once(
        "SELECT",
        [
            Step::line("* 7 EXISTS"),
            Step::line("* OK [UIDVALIDITY 4294967295] x"),
            Step::line("* OK [UIDNEXT 10] x"),
            Step::line("* OK [HIGHESTMODSEQ 9223372036854775807] x"),
            Step::finish("OK [READ-WRITE] done"),
        ],
    );
    server.once(
        "SELECT",
        [Step::line("* 0 EXISTS"), Step::finish("OK done")],
    );
    let mut connection = connect(&server).await;
    let selected = connection.select(r#"a "b""#).await.unwrap();
    assert_eq!(selected.exists, 7);
    assert_eq!(selected.uid_validity, u32::MAX);
    assert_eq!(selected.uid_next, Some(10));
    assert_eq!(selected.highest_modseq, Some(i64::MAX as u64));
    assert_eq!(
        server.commands().last().unwrap(),
        r#"SELECT "a \"b\"" (CONDSTORE)"#
    );

    let error = connection.select("INBOX").await.unwrap_err();
    assert!(matches!(error, ImapError::Unsupported(_)), "{error}");
}

#[tokio::test]
async fn fetched_messages_are_matched_by_uid() {
    let server = FakeServer::start().await;
    server.once(
        "UID FETCH",
        [
            // Out of order, with sequence numbers that look like the UIDs of others.
            Step::line(
                "* 5 FETCH (UID 9 FLAGS (\\Seen $Label) INTERNALDATE \" 1-Jan-1970 00:00:05 +0000\" RFC822.SIZE 77 BODY[HEADER.FIELDS (\"SUBJECT\" FROM)] {19}\r\nSubject: \"a\" \\b\r\n\r\n X-GM-MSGID 1278455344230334865)",
            ),
            Step::line("* 9 FETCH (UID 5 BODY[] {4}\r\na\r\nb X-NEW (1 2))"),
            // News about messages that nobody asked for, and without saying which.
            Step::line(r"* 1 FETCH (UID 1 FLAGS (\Deleted))"),
            Step::line(r"* 5 FETCH (FLAGS ())"),
            Step::line("* 12 EXISTS"),
            Step::line(r"* 5 FETCH (UID 9 FLAGS (\Flagged \Draft) MODSEQ (12))"),
            Step::finish("OK done"),
        ],
    );
    let mut connection = connect(&server).await;
    let items = [Item::Flags, Item::Headers, Item::Body];
    let messages = connection.fetch(&uids(&[5, 7, 9]), &items).await.unwrap();
    assert_eq!(
        server.commands().last().unwrap(),
        "UID FETCH 5,7,9 (UID FLAGS BODY.PEEK[HEADER.FIELDS \
         (SUBJECT FROM TO CC MESSAGE-ID IN-REPLY-TO REFERENCES X-COLIMAIL-DRAFT \
         X-MICROSOFT-ORIGINAL-MESSAGE-ID)] BODY.PEEK[])"
    );

    let [first, second] = &messages[..] else {
        panic!("{messages:?}");
    };
    assert_eq!(first.uid, 5);
    assert_eq!(first.body.as_deref(), Some(&b"a\r\nb"[..]));
    assert_eq!(first.flags, None);

    assert_eq!(second.uid, 9);
    let flags = second.flags.unwrap();
    assert!(flags.flagged && flags.draft && !flags.seen, "{flags:?}");
    assert_eq!(second.received_at, Some(5));
    assert_eq!(second.size, Some(77));
    assert_eq!(second.modseq, Some(12));
    assert_eq!(second.gmail_message_id, Some(1_278_455_344_230_334_865));
    assert_eq!(
        second.headers.as_deref(),
        Some(&b"Subject: \"a\" \\b\r\n\r\n"[..])
    );
    assert_eq!(second.has_attachments, None);
}

#[tokio::test]
async fn searching_returns_only_the_uids_in_question() {
    let server = FakeServer::start().await;
    let answer = [Step::line("* SEARCH 9 3 4 9"), Step::finish("OK done")];
    server.once("UID SEARCH", answer);
    server.once("UID SEARCH", [Step::finish("OK done")]);
    let mut connection = connect(&server).await;
    let set = UidSet::starting_at(4);
    assert_eq!(connection.existing_uids(&set).await.unwrap(), [4, 9]);
    assert!(connection.existing_uids(&set).await.unwrap().is_empty());
}

#[tokio::test]
async fn flags_are_set_and_removed() {
    let server = FakeServer::start().await;
    // Other changes can be reported in between.
    let answer = [
        Step::line("* 3 FETCH (FLAGS (\\Seen))"),
        Step::finish("OK done"),
    ];
    server.always("UID STORE", answer);
    let mut connection = connect(&server).await;
    let set = UidSet::from_uids([3, 4, 9]).unwrap();
    for (flag, value) in [(Flag::Seen, true), (Flag::Flagged, false)] {
        connection.set_flag(&set, flag, value).await.unwrap();
    }
    let commands = server.commands();
    let expected = [
        r"UID STORE 3:4,9 +FLAGS.SILENT (\Seen)",
        r"UID STORE 3:4,9 -FLAGS.SILENT (\Flagged)",
    ];
    assert_eq!(commands[commands.len() - 2..], expected);
}

#[tokio::test]
async fn moves_report_the_new_uids() {
    let server = FakeServer::start().await;
    let mut connection = connect(&server).await;
    let set = UidSet::from_uids([3, 4, 9]).unwrap();
    let copied = |uids: &[(u32, u32)]| {
        Some(Copied {
            uid_validity: 7,
            uids: uids.to_vec(),
        })
    };
    // Moves report it before the end, also in parts, and copies at the end.
    for (steps, expected) in [
        (
            vec![
                Step::line("* OK [COPYUID 7 3:4 21:22] x"),
                Step::line("* 3 EXPUNGE"),
                Step::line("* OK [COPYUID 7 9 30] x"),
                Step::finish("OK done"),
            ],
            copied(&[(3, 21), (4, 22), (9, 30)]),
        ),
        (
            vec![Step::finish("OK [COPYUID 7 3:4,9 5,6,8] done")],
            copied(&[(3, 5), (4, 6), (9, 8)]),
        ),
        (vec![Step::finish("OK done")], None),
        // These cannot be true.
        (vec![Step::finish("OK [COPYUID 7 3:4 5] done")], None),
        (
            vec![Step::finish("OK [COPYUID 7 1:4294967295 1:4294967295] x")],
            None,
        ),
    ] {
        server.once("UID MOVE", steps.clone());
        server.once("UID COPY", steps);
        let moved = connection.move_to(&set, "A \"b\"").await.unwrap();
        assert_eq!(moved, expected);
        assert_eq!(connection.copy_to(&set, "x").await.unwrap(), expected);
    }
    let commands = server.commands();
    assert!(commands.contains(&r#"UID MOVE 3:4,9 "A \"b\"""#.to_owned()));

    server.set_capabilities("IMAP4rev1");
    let mut connection = connect(&server).await;
    let error = connection.move_to(&set, "x").await.unwrap_err();
    assert!(matches!(error, ImapError::Unsupported(_)));
}

/// EXPUNGE deletes everything that is marked, whoever has marked it.
#[tokio::test]
async fn only_the_chosen_messages_are_deleted() {
    let server = FakeServer::start().await;
    server.always("UID STORE", [Step::finish("OK done")]);
    server.always("UID EXPUNGE", [Step::finish("OK done")]);
    let set = UidSet::from_uids([3, 4]).unwrap();
    let mut connection = connect(&server).await;
    let start = server.commands().len();
    connection.delete(&set).await.unwrap();
    let expected = [r"UID STORE 3:4 +FLAGS.SILENT (\Deleted)", "UID EXPUNGE 3:4"];
    assert_eq!(server.commands()[start..], expected);

    server.set_capabilities("IMAP4rev1");
    let mut connection = connect(&server).await;
    for (answer, end) in [("OK done", None), ("NO not now", Some(()))] {
        let found = [Step::line("* SEARCH 2 4 8"), Step::finish("OK done")];
        server.once("UID SEARCH DELETED", found);
        server.once("EXPUNGE", [Step::finish(answer)]);
        let start = server.commands().len();
        assert_eq!(connection.delete(&set).await.err().map(drop), end);
        let mut expected = vec![
            "UID SEARCH DELETED",
            r"UID STORE 2,8 -FLAGS.SILENT (\Deleted)",
            r"UID STORE 3:4 +FLAGS.SILENT (\Deleted)",
            "EXPUNGE",
            r"UID STORE 2,8 +FLAGS.SILENT (\Deleted)",
        ];
        // They would look deleted in other programs.
        expected.extend(end.map(|()| r"UID STORE 3:4 -FLAGS.SILENT (\Deleted)"));
        assert_eq!(server.commands()[start..], expected);
    }
}

/// Taking any of these for an empty answer would lose mail: sync would move its cursor past
/// messages it never saw, or delete everything the server did not list.
#[tokio::test]
async fn failed_commands_are_never_empty_results() {
    let partial = || Step::line("* 1 FETCH (UID 1 FLAGS ())");
    let failures: [(Vec<Step>, ErrorKind); 8] = [
        (
            vec![partial(), Step::finish("NO failed")],
            ErrorKind::Permanent,
        ),
        (vec![Step::finish("BAD failed")], ErrorKind::Permanent),
        (vec![Step::finish("NO [INUSE] busy")], ErrorKind::Retry),
        (vec![partial(), Step::Disconnect], ErrorKind::Retry),
        (vec![partial(), Step::Close], ErrorKind::Retry),
        (Step::bye("maintenance").into(), ErrorKind::Retry),
        (vec![partial(), Step::Stall], ErrorKind::Retry),
        (vec![Step::line("* ((( nonsense")], ErrorKind::Permanent),
    ];
    for (steps, kind) in failures {
        for command in [
            "UID FETCH",
            "UID SEARCH",
            "UID STORE",
            "UID MOVE",
            "CREATE",
            "RENAME",
            "DELETE",
            "SUBSCRIBE",
            "LIST",
            "SELECT",
        ] {
            let server = FakeServer::start().await;
            server.once(command, steps.clone());
            let mut connection = connect(&server).await;
            let set = UidSet::starting_at(1);
            let work = async {
                match command {
                    "UID FETCH" => connection.fetch(&set, &[Item::Flags]).await.err(),
                    "UID SEARCH" => connection.existing_uids(&set).await.err(),
                    "UID STORE" => connection.set_flag(&set, Flag::Seen, true).await.err(),
                    "UID MOVE" => connection.move_to(&set, "x").await.err(),
                    "CREATE" => connection.create_folder("x").await.err(),
                    "RENAME" => connection.rename_folder("x", "y").await.err(),
                    "DELETE" => connection.delete_folder("x").await.err(),
                    "SUBSCRIBE" => connection.subscribe("x", true).await.err(),
                    "LIST" => connection.list_folders().await.err(),
                    _ => connection.select("INBOX").await.err(),
                }
            };
            let error = if matches!(steps.last(), Some(Step::Stall)) {
                give_up(server.is_waiting(), work).await
            } else {
                work.await
            };
            let error = error.unwrap_or_else(|| panic!("{command} succeeded after {steps:?}"));
            assert_eq!(error.kind(), kind, "{command}, {steps:?}: {error}");

            // Only a command that the server ended itself leaves the connection usable.
            let refused = matches!(error, ImapError::Refused(_));
            assert_eq!(connection.is_usable(), refused, "{steps:?}");
            assert_eq!(connection.noop().await.is_ok(), refused, "{steps:?}");
        }
    }
}

#[tokio::test]
async fn slow_answers_are_fine_as_long_as_data_arrives() {
    let server = FakeServer::start().await;
    let pause = || Step::Wait(PATIENCE / 2);
    server.once(
        "UID FETCH",
        [
            Step::Raw(b"* 1 FETCH (UID 1 BODY[] {6}\r\nab".to_vec()),
            pause(),
            Step::Raw(b"cd".to_vec()),
            pause(),
            Step::Raw(b"ef)\r\n".to_vec()),
            pause(),
            Step::finish("OK done"),
        ],
    );
    let mut connection = connect(&server).await;
    let start = Instant::now();
    let (uids, items) = (uids(&[1]), [Item::Body]);
    let (messages, ()) = tokio::join!(connection.fetch(&uids, &items), async {
        for _ in 0..3 {
            server.is_waiting().await;
            pass_time(PATIENCE / 2).await;
        }
    });
    let messages = messages.unwrap();
    assert!(start.elapsed() > PATIENCE);
    assert_eq!(messages[0].body.as_deref(), Some(&b"abcdef"[..]));
}

/// The rest of the first answer must not be taken for that of the second command.
#[tokio::test]
async fn cancelled_command_makes_the_connection_unusable() {
    let server = FakeServer::start().await;
    let late = Arc::new(Notify::new());
    server.once(
        "UID SEARCH",
        [
            Step::Until(late.clone()),
            Step::line("* SEARCH 1"),
            Step::finish("OK done"),
        ],
    );
    let mut connection = connect(&server).await;
    let set = UidSet::starting_at(1);
    tokio::select! {
        _ = connection.existing_uids(&set) => panic!("there is no answer yet"),
        () = server.received("UID SEARCH", 1) => late.notify_one(),
    }
    assert!(!connection.is_usable());
    let commands = server.commands().len();
    let error = connection.existing_uids(&set).await.unwrap_err();
    assert!(matches!(error, ImapError::ConnectionLost));
    assert_eq!(server.commands().len(), commands, "nothing was sent");
}

#[tokio::test]
async fn idle_ends_with_a_change_or_on_request() {
    let server = FakeServer::start().await;
    let mut connection = connect(&server).await;
    for change in ["* 5 EXISTS", "* 2 EXPUNGE", r"* 3 FETCH (FLAGS (\Seen))"] {
        server.once(
            "IDLE",
            [
                Step::line("+ idling"),
                Step::line("* OK Still here"),
                Step::line(change),
                Step::Read,
                Step::line("* 1 RECENT"),
                Step::finish("OK done"),
            ],
        );
        let has_changed = timeout(PATIENCE, connection.idle(pending())).await;
        assert!(has_changed.unwrap().unwrap(), "{change}");
    }

    // Silence is normal here, also if it takes longer than an answer may.
    let start = Instant::now();
    let silence = PATIENCE * 3 / 2;
    let idles = |server: &FakeServer| {
        let commands = server.commands();
        commands.iter().filter(|command| *command == "IDLE").count()
    };
    let expected = idles(&server) + 1;
    let (has_changed, ()) = tokio::join!(connection.idle(sleep(silence)), async {
        server.received("IDLE", expected).await;
        // Its answer is on its way within the computer. Everything here runs on one thread, so
        // the client has read it before this goes on.
        sleep(Duration::from_millis(100)).await;
        pass_time(silence).await;
    });
    assert!(!has_changed.unwrap() && start.elapsed() >= silence);
    connection.noop().await.unwrap();
    // Not even if it should stop before the server is ready.
    assert!(!connection.idle(ready(())).await.unwrap());
    connection.noop().await.unwrap();
}

#[tokio::test]
async fn failed_idle_is_reported() {
    let server = FakeServer::start().await;
    let idling = || Step::line("+ idling");

    server.once("IDLE", [Step::finish("NO not now")]);
    let mut connection = connect(&server).await;
    let error = connection.idle(pending()).await.unwrap_err();
    assert!(matches!(error, ImapError::Refused(_)), "{error}");
    connection.noop().await.unwrap();

    let [bye, close] = Step::bye("[UNAVAILABLE] restarting");
    server.once("IDLE", [idling(), bye, close]);
    let error = connection.idle(pending()).await.unwrap_err();
    assert!(matches!(error, ImapError::Closed(_)), "{error}");

    // The time limit counts again as soon as an answer is due.
    server.once("IDLE", [idling(), Step::Stall]);
    let mut connection = connect(&server).await;
    let work = connection.idle(sleep(PATIENCE / 10));
    let error = give_up(server.is_waiting(), work).await.unwrap_err();
    assert!(matches!(error, ImapError::TimedOut), "{error}");
    assert!(!connection.is_usable());

    // Such a server would be asked again immediately.
    server.once("IDLE", [idling(), Step::finish("OK done")]);
    let mut connection = connect(&server).await;
    let error = connection.idle(pending()).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Permanent);

    server.set_capabilities("IMAP4rev1");
    let mut connection = connect(&server).await;
    let error = connection.idle(pending()).await.unwrap_err();
    assert!(matches!(error, ImapError::Unsupported(_)), "{error}");
}

#[tokio::test]
async fn logout_ends_the_session() {
    let server = FakeServer::start().await;
    connect(&server).await.logout().await.unwrap();
    server.once("LOGOUT", Step::bye("bye"));
    connect(&server).await.logout().await.unwrap();
    assert_eq!(server.commands().last().unwrap(), "LOGOUT");
}

#[tokio::test]
async fn attachments_are_recognized() {
    let text = |disposition: &str| {
        format!(
            r#"("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" 5 1 NIL {disposition} NIL NIL)"#
        )
    };
    let image = |params: &str, disposition: &str| {
        format!(r#"("IMAGE" "PNG" {params} "<id>" NIL "BASE64" 99 NIL {disposition} NIL NIL)"#)
    };
    let name = r#"("NAME" "a.png")"#;
    let inline = r#"("INLINE" ("FILENAME" "a.png"))"#;
    let attached = r#"("ATTACHMENT" ("FILENAME*0*" "utf-8''a"))"#;
    let plain = text("NIL");
    for (structure, expected) in [
        (plain.clone(), false),
        (text(attached), true),
        (
            format!(r#"({plain}{plain} "ALTERNATIVE" ("BOUNDARY" "x") NIL NIL NIL)"#),
            false,
        ),
        (
            format!(
                r#"({plain}{} "RELATED" NIL NIL NIL NIL)"#,
                image(name, inline)
            ),
            false,
        ),
        (
            format!(r#"({plain}{} "MIXED" NIL NIL NIL NIL)"#, image(name, "NIL")),
            true,
        ),
        (
            format!(
                r#"({plain}{} "MIXED" NIL NIL NIL NIL)"#,
                image("NIL", "NIL")
            ),
            true,
        ),
        (
            format!(
                r#"({plain}({plain}{} "RELATED" NIL NIL NIL NIL) "MIXED" NIL NIL NIL NIL)"#,
                text(attached)
            ),
            true,
        ),
    ] {
        let server = FakeServer::start().await;
        let line = format!("* 1 FETCH (UID 1 BODYSTRUCTURE {structure})");
        server.once("UID FETCH", [Step::line(line), Step::finish("OK done")]);
        let mut connection = connect(&server).await;
        let messages = connection.fetch(&uids(&[1]), &[Item::Attachments]).await;
        assert_eq!(
            messages.unwrap()[0].has_attachments,
            Some(expected),
            "{structure}"
        );
    }
}

/// A pause between two commands is not the fault of the server.
#[tokio::test]
async fn silence_only_counts_from_the_last_command() {
    let server = FakeServer::start().await;
    let mut connection = connect(&server).await;
    connection.noop().await.unwrap();
    for _ in 0..3 {
        pass_time(PATIENCE * 2).await;
        connection.noop().await.unwrap();
    }
}
