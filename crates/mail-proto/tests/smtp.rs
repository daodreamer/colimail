//! Checking a login with an outgoing server.

use mail_proto::{
    ErrorKind,
    imap::{ServerAddress, TlsMode},
    secrecy::SecretString,
    smtp::{SmtpConnector, SmtpError},
};
use mail_test_server::FakeSmtp;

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
