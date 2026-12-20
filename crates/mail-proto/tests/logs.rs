//! Libraries must not log credentials or mail. This is a test binary of its own because a process
//! can only have one logger.

use std::sync::Mutex;

use log::{LevelFilter, Log, Metadata, Record};
use mail_proto::{
    imap::{Connector, ImapSession, Item, Login, ServerAddress, TlsMode, UidSet},
    secrecy::SecretString,
};
use mail_test_server::{FakeServer, Step};

static LOGGER: Recorder = Recorder(Mutex::new(String::new()));

struct Recorder(Mutex<String>);

impl Log for Recorder {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        *self.0.lock().unwrap() += &format!("{}: {}\n", record.target(), record.args());
    }

    fn flush(&self) {}
}

#[tokio::test]
async fn sessions_leave_no_secrets_in_the_log() {
    log::set_logger(&LOGGER).unwrap();
    log::set_max_level(LevelFilter::Trace);
    log::error!("the recorder works");

    let server = FakeServer::start().await;
    server.once(
        "UID FETCH",
        [
            Step::line("* 1 FETCH (UID 1 BODY[] {12}\r\nsecret-mail\n)"),
            Step::finish("OK done"),
        ],
    );
    server.once("UID FETCH", [Step::line("* ((( secret-nonsense")]);
    let address = ServerAddress {
        host: "127.0.0.1".to_owned(),
        port: server.address().port(),
        tls: TlsMode::Implicit,
    };
    let login = Login::Password {
        user: "secret-user".to_owned(),
        password: SecretString::from("secret-password"),
    };
    let connector = Connector::trusting(server.authority()).unwrap();
    let mut connection = connector.connect(&address, &login).await.unwrap();
    let all = UidSet::starting_at(1);
    let messages = connection.fetch(&all, &[Item::Body]).await.unwrap();
    assert_eq!(messages[0].body.as_deref(), Some(&b"secret-mail\n"[..]));
    let error = connection.fetch(&all, &[Item::Body]).await.unwrap_err();
    let shown = format!("{error} {error:?} {login:?}");
    assert!(!shown.contains("nonsense") && !shown.contains("secret-password"));

    let log = LOGGER.0.lock().unwrap();
    assert!(log.contains("the recorder works"));
    assert!(!log.contains("secret-"), "{log}");
}
