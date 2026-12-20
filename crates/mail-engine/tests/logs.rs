//! Logs must not contain secrets or addresses. This is a test binary of its own because it records
//! everything that the process logs, including the libraries, at the most detailed level.

mod support;

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use mail_engine::{PasswordAccount, Provider, preset, secrecy::SecretString};
use support::{CLIENT_SECRET, Fixture};
use tracing_subscriber::filter::LevelFilter;

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<u8>>>);

impl Write for Recorder {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn logs_contain_no_secrets_or_addresses() {
    const PASSWORD: &str = "password-secret";

    let recorder = Recorder::default();
    let writer = recorder.clone();
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let fixture = Fixture::new().await;
    let accounts = &fixture.accounts;
    fixture.server.state().lifetime = 0;
    fixture.server.state().rotate = true;

    let login = accounts
        .start_login(Provider::Gmail, Some("user@example.com"))
        .await
        .unwrap();
    let url = login.url().to_owned();
    let (gmail, _) = tokio::join!(
        accounts.add_oauth(login, None),
        fixture.server.approve(&url)
    );
    let gmail = gmail.unwrap();
    let mut shown = format!("{:?}", accounts.credentials(gmail.id).await.unwrap());

    let login = accounts.start_login(Provider::Gmail, None).await.unwrap();
    let url = login.url().to_owned();
    let (refused, _) = tokio::join!(accounts.add_oauth(login, None), fixture.server.refuse(&url));
    shown += &format!("{:?}", refused.unwrap_err());

    // Responses that fail to parse can contain tokens, and descriptions can contain addresses.
    for (status, body) in [
        (200, r#"{"access_token":"access-secret-broken""#),
        (
            400,
            r#"{"error":"invalid_grant","error_description":"user@example.com access-secret-x"}"#,
        ),
    ] {
        fixture.server.state().failure = Some((status, body.to_owned()));
        let error = accounts.credentials(gmail.id).await.unwrap_err();
        shown += &format!("{error} {error:?}");
    }

    let (imap, smtp) = preset(Provider::Gmx).unwrap();
    let account =
        PasswordAccount::new(Provider::Gmx, "other@example.com", None, None, imap, smtp).unwrap();
    let gmx = accounts
        .add_password(account, &SecretString::from(PASSWORD))
        .await
        .unwrap();
    shown += &format!("{:?}", accounts.credentials(gmx.id).await.unwrap());
    accounts.remove(gmx.id).await.unwrap();

    let log = String::from_utf8(recorder.0.lock().unwrap().clone()).unwrap();
    for expected in ["account added", "access token refreshed", "cannot refresh"] {
        assert!(log.contains(expected), "{expected:?} is not in\n{log}");
    }
    let mut secrets = fixture.server.state().secrets.clone();
    assert!(secrets.len() >= 6);
    secrets.extend(
        [
            CLIENT_SECRET,
            PASSWORD,
            "-secret-",
            "@example.com",
            "%40example.com",
        ]
        .map(str::to_owned),
    );
    for secret in secrets {
        assert!(!shown.contains(&secret), "{secret} in errors or Debug");
        let line = log.lines().find(|line| line.contains(&secret));
        assert!(line.is_none(), "{secret} in the log: {line:?}");
    }
}
