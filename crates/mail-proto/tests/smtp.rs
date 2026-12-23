//! Logging in to an outgoing server, and sending messages.

use std::time::Duration;

use mail_proto::{
    ErrorKind,
    imap::{Login, ServerAddress, TlsMode},
    secrecy::SecretString,
    smtp::{SendError, SmtpConnector, SmtpError, SmtpSession, SmtpTimeouts},
};
use mail_test_server::{FakeSmtp, Fault, SmtpStep, give_up, pass_time};

fn address(server: &FakeSmtp, tls: TlsMode) -> ServerAddress {
    ServerAddress {
        host: "127.0.0.1".to_owned(),
        port: server.address().port(),
        tls,
    }
}

async fn check(server: &FakeSmtp, tls: TlsMode) -> Result<(), SmtpError> {
    let connector = SmtpConnector::trusting(server.authority()).unwrap();
    let password = SecretString::from("secret-password");
    connector
        .check(&address(server, tls), "secret-user", &password)
        .await
}

#[tokio::test]
async fn logs_in_with_both_kinds_of_tls() {
    let server = FakeSmtp::start().await;
    check(&server, TlsMode::Implicit).await.unwrap();
    let commands = server.commands();
    // "\0secret-user\0secret-password"
    let login = "AUTH PLAIN AHNlY3JldC11c2VyAHNlY3JldC1wYXNzd29yZA==";
    assert!(commands.iter().any(|c| c == login), "{commands:?}");
    assert!(!commands.iter().any(|c| c.starts_with("MAIL")));

    let server = FakeSmtp::start_plain().await;
    check(&server, TlsMode::StartTls).await.unwrap();
    let commands = server.commands();
    let position = |name: &str| commands.iter().position(|c| c.starts_with(name)).unwrap();
    assert!(position("STARTTLS") < position("AUTH"));
}

#[tokio::test]
async fn refusals_keep_the_text_of_the_server_out_of_messages() {
    let server = FakeSmtp::start().await;
    server.answer_logins("535 5.7.8 secret-user has to turn on SMTP");
    let error = check(&server, TlsMode::Implicit).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LoginRequired);
    assert!(!format!("{error} {error:?}").contains("secret-"), "{error}");
    match error {
        SmtpError::LoginRefused(reply) => {
            assert!(reply.text().contains("has to turn on SMTP"));
        }
        other => panic!("{other:?}"),
    }

    server.answer_logins("454 4.7.0 try later");
    let error = check(&server, TlsMode::Implicit).await.unwrap_err();
    assert!(matches!(error, SmtpError::Unavailable(_)), "{error:?}");
}

/// Without this, an attacker in the network could make the client send the password in the clear.
#[tokio::test]
async fn the_password_is_never_sent_without_tls() {
    let server = FakeSmtp::start_plain().await;
    server.set_extensions(&["AUTH PLAIN"]);
    let error = check(&server, TlsMode::StartTls).await.unwrap_err();
    assert!(matches!(error, SmtpError::Unsupported("STARTTLS")));
    // A server without TLS where it was expected.
    let error = check(&server, TlsMode::Implicit).await.unwrap_err();
    assert!(matches!(error, SmtpError::Network(_)), "{error:?}");
    assert!(!server.commands().iter().any(|c| c.starts_with("AUTH")));
}

#[tokio::test]
async fn other_failures_are_told_apart() {
    let server = FakeSmtp::start().await;
    let password = SecretString::from("secret");
    let mut target = address(&server, TlsMode::Implicit);
    let error = SmtpConnector::new().check(&target, "user", &password).await;
    assert!(matches!(error, Err(SmtpError::Certificate)), "{error:?}");

    server.set_extensions(&["AUTH GSSAPI"]);
    let error = check(&server, TlsMode::Implicit).await.unwrap_err();
    assert!(matches!(error, SmtpError::Unsupported(_)), "{error:?}");

    drop(server);
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    target.port = free.local_addr().unwrap().port();
    drop(free);
    let error = SmtpConnector::new().check(&target, "user", &password).await;
    assert!(matches!(error, Err(SmtpError::Network(_))), "{error:?}");
}

const SENDER: &str = "me@example.com";
const TEXT: &[u8] = b"Subject: x\r\n\r\n.leading dot\r\n.\r\nend\r\n";

/// So long that no computer is too slow for it. Tests that need the limits move the clock.
const LIMIT: Duration = Duration::from_hours(1);

fn patient(server: &FakeSmtp) -> SmtpConnector {
    let connector = SmtpConnector::trusting(server.authority()).unwrap();
    connector.timeouts(SmtpTimeouts {
        login: LIMIT,
        command: LIMIT,
        delivery: LIMIT,
    })
}

fn password() -> Login {
    Login::Password {
        user: "user".to_owned(),
        password: SecretString::from("secret"),
    }
}

async fn log_in(server: &FakeSmtp) -> Result<SmtpSession, SmtpError> {
    let target = address(server, TlsMode::Implicit);
    patient(server).log_in(&target, &password()).await
}

/// Sends a message to two recipients.
async fn send(server: &FakeSmtp, message: &[u8]) -> Result<SmtpSession, SendError> {
    let session = log_in(server).await?;
    let to = ["a@example.com".to_owned(), "b@example.com".to_owned()];
    let ready = session.announce(SENDER, &to, message.len()).await?;
    ready.send(message).await
}

#[tokio::test]
async fn sends_messages_as_they_are() {
    let server = FakeSmtp::start().await;
    let session = send(&server, TEXT).await.unwrap();
    // The connection can be used again.
    let to = ["c@example.com".to_owned()];
    let ready = session.announce(SENDER, &to, 100);
    let large = [b"x".repeat(70).as_slice(), b"\r\n"].concat().repeat(5000);
    ready
        .await
        .unwrap()
        .send(&large)
        .await
        .unwrap()
        .quit()
        .await;
    let accepted = server.accepted();
    assert_eq!(accepted.len(), 2);
    assert_eq!(accepted[0].sender, SENDER);
    assert_eq!(accepted[0].recipients, ["a@example.com", "b@example.com"]);
    assert_eq!(accepted[0].message, TEXT);
    assert_eq!(accepted[1].recipients, ["c@example.com"]);
    assert_eq!(accepted[1].message, large);
    // Nobody learns the name of the computer.
    let commands = server.commands();
    assert!(
        commands.contains(&"EHLO [127.0.0.1]".to_owned()),
        "{commands:?}"
    );
}

#[tokio::test]
async fn logs_in_with_a_token() {
    let server = FakeSmtp::start().await;
    let login = Login::AccessToken {
        user: "user".to_owned(),
        token: SecretString::from("token"),
    };
    let target = address(&server, TlsMode::Implicit);
    let session = patient(&server).log_in(&target, &login).await;
    session.unwrap().quit().await;
    // "user=user\x01auth=Bearer token\x01\x01"
    let expected = "AUTH XOAUTH2 dXNlcj11c2VyAWF1dGg9QmVhcmVyIHRva2VuAQE=";
    assert!(server.commands().iter().any(|c| c == expected));

    // Google does not refuse at once.
    server.answer_logins("334 eyJzdGF0dXMiOiI0MDAifQ==");
    let error = patient(&server)
        .log_in(&target, &login)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SmtpError::LoginRefused(_)), "{error:?}");
}

/// Whatever goes wrong before the end of the message, it was certainly not sent.
#[tokio::test]
async fn failures_before_the_end_of_a_message_are_certain() {
    let steps = [
        SmtpStep::Greeting,
        SmtpStep::Ehlo,
        SmtpStep::Auth,
        SmtpStep::Mail,
        SmtpStep::Rcpt,
        SmtpStep::Data,
        SmtpStep::Body,
    ];
    // So much that it does not fit into the buffers of the system.
    let long = b"0123456789\r\n".repeat(2_000_000);
    for step in steps {
        let server = FakeSmtp::start().await;
        for fault in [
            Fault::Drop,
            Fault::Hang,
            Fault::Reply("451 4.3.0 secret-later".to_owned()),
            Fault::Reply("554 5.7.1 secret-never".to_owned()),
        ] {
            server.fail(step, fault.clone(), 1);
            let work = send(&server, &long);
            let result = if fault == Fault::Hang {
                give_up(server.is_waiting(), work).await
            } else {
                work.await
            };
            let error = result.err().unwrap();
            let case = format!("{step:?} {fault:?}: {error:?}");
            assert!(!format!("{error:?} {error}").contains("secret"), "{case}");
            let is_never = matches!(&fault, Fault::Reply(reply) if reply.starts_with('5'));
            match &error {
                SendError::Unknown(_) => panic!("{case}"),
                SendError::Recipients(rejected) => {
                    assert_eq!(step, SmtpStep::Rcpt, "{case}");
                    assert_eq!(rejected[0].address, "a@example.com");
                    assert!(rejected[0].reply.text().contains("secret-"), "{case}");
                }
                SendError::NotSent(reason) => match fault {
                    Fault::Drop => assert!(matches!(reason, SmtpError::Network(_)), "{case}"),
                    Fault::Hang => assert!(matches!(reason, SmtpError::TimedOut), "{case}"),
                    _ if is_never && step == SmtpStep::Auth => {
                        assert!(matches!(reason, SmtpError::LoginRefused(_)), "{case}");
                        continue;
                    }
                    _ => assert_eq!(reason.kind() == ErrorKind::Permanent, is_never, "{case}"),
                },
            }
            assert_eq!(error.is_permanent(), is_never, "{case}");
        }
        assert!(server.accepted().is_empty(), "{step:?}");
        // The same server works again.
        send(&server, TEXT).await.unwrap();
    }
}

/// Only a clear answer tells what has happened to a message that was sent completely.
#[tokio::test]
async fn after_the_end_of_a_message_only_an_answer_is_certain() {
    let server = FakeSmtp::start().await;
    for (fault, is_accepted) in [
        (Fault::Drop, false),
        (Fault::Hang, false),
        (Fault::LoseAnswer, true),
        // The limits for the last part and for the answer can add up.
        (Fault::Delay(LIMIT * 3), true),
        (Fault::AcceptWith("nonsense".to_owned()), true),
        (Fault::AcceptWith("354 what?".to_owned()), true),
    ] {
        let before = server.accepted().len();
        server.fail(SmtpStep::End, fault.clone(), 1);
        let is_silent = matches!(fault, Fault::Hang | Fault::Delay(_));
        let work = send(&server, TEXT);
        let result = if is_silent {
            give_up(server.is_waiting(), work).await
        } else {
            work.await
        };
        let error = result.err().unwrap();
        assert!(
            matches!(error, SendError::Unknown(_)),
            "{fault:?} {error:?}"
        );
        assert_eq!(server.accepted().len() - before, usize::from(is_accepted));
    }
    for (answer, is_permanent) in [("452 4.3.1 full", false), ("552 5.3.4 too large", true)] {
        server.fail(SmtpStep::End, Fault::Reply(answer.to_owned()), 1);
        let error = send(&server, TEXT).await.err().unwrap();
        assert!(matches!(error, SendError::NotSent(_)), "{error:?}");
        assert_eq!(error.is_permanent(), is_permanent);
    }
    // Slow, but within the limit.
    let slow = LIMIT * 2 / 3;
    server.fail(SmtpStep::End, Fault::Delay(slow), 1);
    let (result, ()) = tokio::join!(send(&server, TEXT), async {
        server.is_waiting().await;
        pass_time(slow).await;
    });
    result.unwrap();
}

/// Otherwise, sending it again to those who are missing would send it twice to the others.
#[tokio::test]
async fn nobody_gets_a_message_that_was_refused_for_some() {
    let server = FakeSmtp::start().await;
    server.reject("b@example.com", "550 5.1.1 nobody");
    match send(&server, TEXT).await.err().unwrap() {
        SendError::Recipients(rejected) => {
            assert_eq!(rejected.len(), 1);
            assert_eq!(rejected[0].address, "b@example.com");
            assert!(rejected[0].is_permanent);
        }
        other => panic!("{other:?}"),
    }
    assert!(!server.commands().iter().any(|command| command == "DATA"));
    // Not sending it after all is possible until the last moment.
    server.accept_all();
    let session = log_in(&server).await.unwrap();
    let ready = session;
    drop(
        ready
            .announce(SENDER, &["a@example.com".to_owned()], 100)
            .await
            .unwrap(),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(server.accepted().is_empty());
}

#[tokio::test]
async fn messages_that_are_too_large_are_not_sent() {
    let server = FakeSmtp::start().await;
    assert_eq!(log_in(&server).await.unwrap().max_size(), None);
    for (line, expected) in [("SIZE 10", Some(10)), ("SIZE 0", None), ("SIZE", None)] {
        server.set_extensions(&["AUTH PLAIN", line]);
        assert_eq!(
            log_in(&server).await.unwrap().max_size(),
            expected,
            "{line}"
        );
    }
    server.set_extensions(&["AUTH PLAIN", "SIZE 10"]);
    let error = send(&server, b"12345678\r\n1").await.err().unwrap();
    assert!(
        matches!(error, SendError::NotSent(SmtpError::TooLarge)),
        "{error:?}"
    );
    assert!(error.is_permanent());
    assert!(!server.commands().iter().any(|c| c.starts_with("MAIL")));
    send(&server, b"12345678\r\n").await.unwrap();
    assert!(server.commands().iter().any(|c| c.ends_with(" SIZE=10")));

    // The server decides in the end.
    for (answer, about_size, about_content) in [
        ("552 5.3.4 message too big", true, false),
        ("552-5.2.3 exceeded\r\n552 5.2.3 limits", true, false),
        ("552 too big", true, false),
        ("552 5.2.2 mailbox full", false, false),
        ("552 5.7.0 blocked", false, true),
        ("554 5.7.1 no", false, false),
        ("550 no", false, false),
    ] {
        server.fail(SmtpStep::End, Fault::Reply(answer.to_owned()), 1);
        match send(&server, b"1\r\n").await.err().unwrap() {
            SendError::NotSent(SmtpError::Refused(reply)) => {
                assert_eq!(reply.is_about_size(), about_size, "{answer}");
                assert_eq!(reply.is_about_content(), about_content, "{answer}");
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(server.accepted().len(), 1);
}

#[tokio::test]
async fn line_breaks_in_addresses_are_not_sent() {
    let server = FakeSmtp::start().await;
    let session = log_in(&server).await.unwrap();
    let to = ["a@example.com>\r\nRCPT TO:<b@example.com".to_owned()];
    let error = session.announce(SENDER, &to, 100).await.err().unwrap();
    assert!(error.is_permanent());
}
