//! The containers in `tests/dovecot/` are set up the way other tests expect.

use mail_test_server::{Dovecot, RawClient};

const MESSAGE: &str = "From: a@example.com\r\nSubject: Hello\r\n\r\nText\r\n";

async fn capabilities(client: &mut RawClient) -> Vec<String> {
    let lines = client.expect_ok("CAPABILITY").await;
    lines[0].split(' ').map(str::to_owned).collect()
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn servers_differ_in_their_extensions() {
    for (server, expected) in [(Dovecot::full(), true), (Dovecot::limited(), false)] {
        let capabilities = capabilities(&mut server.raw_client().await).await;
        for name in ["CONDSTORE", "IDLE", "MOVE", "UIDPLUS"] {
            let found = capabilities.iter().any(|capability| capability == name);
            assert_eq!(found, expected, "{name}");
        }
        for name in ["IMAP4rev1", "SPECIAL-USE"] {
            assert!(capabilities.iter().any(|found| found == name), "{name}");
        }
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn every_user_starts_with_an_empty_mailbox() {
    for (first, second) in [
        (Dovecot::full(), Dovecot::full()),
        (Dovecot::limited(), Dovecot::limited()),
    ] {
        let mut client = first.raw_client().await;
        client.append("INBOX", r"\Seen", MESSAGE).await;

        // Another connection of the same user sees the message, another user does not.
        let select = first.raw_client().await.expect_ok("SELECT INBOX").await;
        assert!(select.contains(&"* 1 EXISTS".to_owned()), "{select:?}");
        let select = second.raw_client().await.expect_ok("SELECT INBOX").await;
        assert!(select.contains(&"* 0 EXISTS".to_owned()), "{select:?}");
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn login_requires_tls() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let login = format!("LOGIN {} {}", server.user, server.password);
        let connected = RawClient::connect_plain((&*server.host, server.starttls_port)).await;
        let (mut client, greeting) = connected.unwrap();
        assert!(greeting.contains("LOGINDISABLED"), "{greeting}");
        let result = client.command(&login).await.unwrap().pop().unwrap();
        assert!(result.starts_with("NO"), "{result}");

        let mut client = client.start_tls(&server.authority).await.unwrap();
        client.expect_ok(&login).await;
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn wrong_password_is_refused() {
    let server = Dovecot::full();
    let connected =
        RawClient::connect_tls((&*server.host, server.tls_port), &server.authority).await;
    let login = format!("LOGIN {} wrong", server.user);
    let answer = connected.unwrap().0.command(&login).await.unwrap();
    assert!(
        answer[0].starts_with("NO [AUTHENTICATIONFAILED]"),
        "{answer:?}"
    );
}
