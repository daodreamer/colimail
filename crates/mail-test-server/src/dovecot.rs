use std::{
    env, fs,
    path::Path,
    process,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::RawClient;

const ADDRESS_VARIABLE: &str = "COLIMAIL_TEST_IMAP";
const HELP: &str = "set COLIMAIL_TEST_IMAP=127.0.0.1 after starting the servers with \
                    `docker compose -f tests/dovecot/compose.yaml up --detach --wait`";

/// One of the servers in `tests/dovecot/compose.yaml`, and a new user with an empty mailbox.
pub struct Dovecot {
    /// The address to connect to. The certificate is valid for `localhost` and `127.0.0.1`.
    pub host: String,
    pub tls_port: u16,
    pub starttls_port: u16,
    /// The certificate to trust, as PEM.
    pub authority: String,
    pub user: String,
    pub password: &'static str,
    /// Comes before the name of every folder but the inbox.
    pub prefix: &'static str,
    /// Separates the levels of a name.
    pub delimiter: &'static str,
}

impl Dovecot {
    /// The server with every extension that Dovecot has, including CONDSTORE.
    pub fn full() -> Self {
        Self::new(31993, 31143)
    }

    /// The server without CONDSTORE, IDLE, MOVE and UIDPLUS.
    pub fn limited() -> Self {
        Self::new(31994, 31144)
    }

    /// The server with every extension, and with all folders in the inbox.
    pub fn inside() -> Self {
        Self {
            prefix: "INBOX.",
            delimiter: ".",
            ..Self::new(31995, 31145)
        }
    }

    fn new(tls_port: u16, starttls_port: u16) -> Self {
        static USERS: AtomicUsize = AtomicUsize::new(0);

        let host = env::var(ADDRESS_VARIABLE).unwrap_or_else(|_| panic!("{HELP}"));
        let authority =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/dovecot/certs/ca.pem");
        // The servers outlive the tests, so a name must also differ from those of earlier runs.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let number = USERS.fetch_add(1, Ordering::Relaxed);
        Self {
            host,
            tls_port,
            starttls_port,
            authority: fs::read_to_string(authority).unwrap_or_else(|error| {
                panic!("cannot read the test certificate: {error}; {HELP}")
            }),
            user: format!("user-{}-{}-{number}", now.as_nanos(), process::id()),
            password: "test",
            prefix: "",
            delimiter: "/",
        }
    }

    /// The name that the server has for a folder, whose levels are separated by `/` here.
    pub fn name_of(&self, path: &str) -> String {
        format!("{}{}", self.prefix, path.replace('/', self.delimiter))
    }

    /// Logs in as the same user with another connection.
    pub async fn raw_client(&self) -> RawClient {
        let connected = RawClient::connect_tls((&*self.host, self.tls_port), &self.authority).await;
        let (mut client, _) = connected.unwrap_or_else(|error| panic!("{error}; {HELP}"));
        let login = format!("LOGIN {} {}", self.user, self.password);
        client.expect_ok(&login).await;
        client
    }
}
