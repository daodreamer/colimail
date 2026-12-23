//! The fake server does what tests of the mail engine will rely on.

use std::{
    io::ErrorKind,
    sync::Arc,
    time::{Duration, Instant},
};

use mail_test_server::{FakeServer, GREETING, RawClient, Step, current_connection};
use tokio::{sync::Notify, time::timeout};

/// Long enough to show that nothing arrives, short enough to run by default.
const SILENCE: Duration = Duration::from_millis(100);

async fn connect(server: &FakeServer) -> RawClient {
    let connected = RawClient::connect_tls(server.address(), server.authority()).await;
    connected.unwrap().0
}

#[tokio::test]
async fn default_session_works() {
    let server = FakeServer::start().await;
    let mut client = connect(&server).await;
    server.set_capabilities("IMAP4rev1 CONDSTORE");
    let capability = client.expect_ok("CAPABILITY").await;
    assert_eq!(capability, ["* CAPABILITY IMAP4rev1 CONDSTORE"]);
    client.expect_ok("LOGIN user password").await;
    let list = client.expect_ok(r#"LIST "" "*""#).await;
    assert_eq!(list, [r#"* LIST (\HasNoChildren) "/" INBOX"#]);
    let select = client.expect_ok("select INBOX").await;
    assert!(select.contains(&"* 0 EXISTS".to_owned()));
    let unknown = client.command("UID FETCH 1 FLAGS").await.unwrap();
    assert!(unknown[0].starts_with("BAD"));
    let logout = client.expect_ok("LOGOUT").await;
    assert_eq!(logout, ["* BYE see you"]);
    let error = client.read().await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);

    assert_eq!(server.connections(), 1);
    assert_eq!(server.commands()[1], "LOGIN user password");
}

#[tokio::test]
async fn starttls_upgrades_the_connection() {
    let server = FakeServer::start_plain().await;
    let (client, greeting) = RawClient::connect_plain(server.address()).await.unwrap();
    assert_eq!(greeting, "* OK ready");
    let mut client = client.start_tls(server.authority()).await.unwrap();
    client.expect_ok("NOOP").await;
}

#[tokio::test]
async fn certificates_of_other_servers_are_not_trusted() {
    let server = FakeServer::start().await;
    let other = FakeServer::start().await;
    let result = RawClient::connect_tls(server.address(), other.authority()).await;
    assert!(result.is_err());
    connect(&server).await;
}

#[tokio::test]
async fn instructions_apply_in_order_and_by_whole_words() {
    let server = FakeServer::start().await;
    server.always("UID FETCH", [Step::finish("OK always")]);
    server.once("UID FETCH", [Step::finish("NO first")]);
    server.once("UID FETCH", [Step::finish("NO second")]);
    server.once("UID FETCH 7", [Step::finish("NO third")]);
    let mut client = connect(&server).await;
    for expected in [
        "NO first",
        "NO second",
        "NO third",
        "OK always",
        "OK always",
    ] {
        let answer = client.command("uid fetch 7 FLAGS").await.unwrap();
        assert_eq!(answer, [expected]);
    }
    let answer = client.command("UID FETCHED").await.unwrap();
    assert!(answer[0].starts_with("BAD"));

    server.always("UID FETCH", [Step::finish("OK replaced")]);
    let answer = client.command("UID FETCH 1 FLAGS").await.unwrap();
    assert_eq!(answer, ["OK replaced"]);
}

#[tokio::test]
async fn literals_are_read_in_both_directions() {
    let server = FakeServer::start().await;
    let text = "* 1 FETCH (BODY[] {7}\r\na\r\nb {9 FLAGS ())";
    server.once("UID FETCH", [Step::line(text), Step::finish("OK done")]);
    let mut client = connect(&server).await;
    assert_eq!(client.expect_ok("UID FETCH 1 BODY[]").await, [text]);

    server.always("APPEND", [Step::finish("OK done")]);
    client.append("INBOX", r"\Seen", "a\r\nA1 LOGOUT\r\n").await;
    client.send("A1 APPEND INBOX {3}").await.unwrap();
    assert_eq!(client.read().await.unwrap(), "+ go ahead");
    client.send("x\r\n").await.unwrap();
    assert_eq!(client.read().await.unwrap(), "A1 OK done");
    assert_eq!(
        server.commands()[1..],
        [
            "APPEND INBOX (\\Seen) {14+}\r\na\r\nA1 LOGOUT\r\n",
            "APPEND INBOX {3}\r\nx\r\n"
        ]
    );
}

#[tokio::test]
async fn lost_connections_and_bye() {
    let server = FakeServer::start().await;
    server.once("NOOP", [Step::line("* 1 EXISTS"), Step::Disconnect]);
    server.once("NOOP", [Step::Raw(b"* 1 EXI".to_vec()), Step::Disconnect]);
    server.once("NOOP", Step::bye("shutting down"));
    server.once("NOOP", [Step::line("\u{fffd} nonsense (((")]);

    let mut client = connect(&server).await;
    client.send("A NOOP").await.unwrap();
    assert_eq!(client.read().await.unwrap(), "* 1 EXISTS");
    client.read().await.unwrap_err();

    let mut client = connect(&server).await;
    client.command("NOOP").await.unwrap_err();

    let mut client = connect(&server).await;
    client.send("A NOOP").await.unwrap();
    assert_eq!(client.read().await.unwrap(), "* BYE shutting down");
    client.read().await.unwrap_err();

    let mut client = connect(&server).await;
    client.send("A NOOP").await.unwrap();
    assert_eq!(client.read().await.unwrap(), "\u{fffd} nonsense (((");
    client.expect_ok("NOOP").await;
    assert_eq!(server.connections(), 4);
}

#[tokio::test]
async fn greeting_can_refuse_the_client() {
    let server = FakeServer::start().await;
    server.once(GREETING, Step::bye("too many connections"));
    let connected = RawClient::connect_tls(server.address(), server.authority()).await;
    let (mut client, greeting) = connected.unwrap();
    assert_eq!(greeting, "* BYE too many connections");
    client.read().await.unwrap_err();
    connect(&server).await;
    assert!(server.commands().is_empty());
}

#[tokio::test]
async fn slow_and_stalled_answers() {
    let server = FakeServer::start().await;
    server.once("NOOP", [Step::Wait(SILENCE), Step::finish("OK late")]);
    server.once("NOOP", [Step::Stall]);

    let mut client = connect(&server).await;
    let start = Instant::now();
    assert_eq!(client.command("NOOP").await.unwrap(), ["OK late"]);
    assert!(start.elapsed() >= SILENCE);

    assert!(timeout(SILENCE, client.command("NOOP")).await.is_err());
    // Other connections still work.
    connect(&server).await.expect_ok("NOOP").await;
}

#[tokio::test]
async fn idle_reports_changes_when_the_test_says_so() {
    let server = FakeServer::start().await;
    let change = Arc::new(Notify::new());
    server.once(
        "IDLE",
        [
            Step::line("+ idling"),
            Step::Until(Arc::clone(&change)),
            Step::line("* 3 EXISTS"),
            Step::Read,
            Step::finish("OK done"),
        ],
    );
    let mut client = connect(&server).await;
    client.send("A IDLE").await.unwrap();
    server.received("IDLE", 1).await;
    assert_eq!(client.read().await.unwrap(), "+ idling");
    assert!(timeout(SILENCE, client.read()).await.is_err());
    change.notify_one();
    assert_eq!(client.read().await.unwrap(), "* 3 EXISTS");
    client.send("DONE").await.unwrap();
    assert_eq!(client.read().await.unwrap(), "A OK done");
}

#[tokio::test]
async fn dropping_the_server_ends_its_connections() {
    let server = FakeServer::start().await;
    server.once("NOOP", [Step::Stall]);
    let mut client = connect(&server).await;
    client.send("A NOOP").await.unwrap();
    server.received("NOOP", 1).await;
    drop(server);
    client.read().await.unwrap_err();
}

#[tokio::test]
async fn answers_can_depend_on_the_connection() {
    let server = FakeServer::start().await;
    server.always_with("NOOP", |_| {
        let number = current_connection();
        vec![
            Step::line(format!("* {number} EXISTS")),
            Step::finish("OK done"),
        ]
    });
    let (mut first, mut second) = (connect(&server).await, connect(&server).await);
    assert_eq!(second.expect_ok("NOOP").await, ["* 2 EXISTS"]);
    assert_eq!(first.expect_ok("NOOP").await, ["* 1 EXISTS"]);
}
