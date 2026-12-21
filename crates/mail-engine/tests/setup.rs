//! Adding accounts through the interface layer, against fake servers.

mod support;

use std::{sync::Arc, time::Duration};

use mail_engine::{
    AccountState, Connector, Error, Intervals, SmtpConnector, Sync,
    api::{Api, ApiError},
    setup::{AccountSetup, Encryption, OAuthProvider, PasswordInput, ServerSettings},
};
use mail_test_server::{FakeServer, FakeSmtp, Step};
use support::Fixture;
use tokio::{sync::Notify, time::timeout};

const PATIENCE: Duration = Duration::from_secs(20);

struct Setup {
    fixture: Fixture,
    imap: FakeServer,
    smtp: FakeSmtp,
    api: Api,
}

impl Setup {
    async fn new() -> Self {
        let fixture = Fixture::new().await;
        let imap = FakeServer::start().await;
        imap.set_capabilities("IMAP4rev1 AUTH=PLAIN AUTH=XOAUTH2 SASL-IR");
        let smtp = FakeSmtp::start().await;
        let connector = Connector::trusting(imap.authority()).unwrap();
        let sync = Sync::new(fixture.store.clone(), fixture.accounts.clone(), connector);
        let api = Api::start(
            sync,
            fixture.accounts.clone(),
            fixture.store.clone(),
            SmtpConnector::trusting(smtp.authority()).unwrap(),
            Intervals::default(),
        );
        Self {
            fixture,
            imap,
            smtp,
            api,
        }
    }

    fn input(&self) -> PasswordInput {
        let server = |port| ServerSettings {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Encryption::Implicit,
        };
        PasswordInput {
            email: " me@example.com ".to_owned(),
            display_name: Some(" ".to_owned()),
            login_name: Some("me".to_owned()),
            password: "secret".into(),
            imap: server(self.imap.address().port()),
            smtp: server(self.smtp.address().port()),
            check_outgoing: true,
        }
    }

    async fn add(&self, input: PasswordInput) -> Result<i64, ApiError> {
        Ok(self.api.action_add_password_account(input).await?)
    }

    fn smtp_logins(&self) -> usize {
        let commands = self.smtp.commands();
        commands.iter().filter(|c| c.starts_with("AUTH")).count()
    }

    async fn count(&self) -> usize {
        self.fixture.accounts.list().await.unwrap().len()
    }
}

#[tokio::test]
async fn an_account_is_added_after_both_servers_accepted_the_login() {
    let setup = Setup::new().await;
    let id = setup.add(setup.input()).await.unwrap();
    let account = setup.fixture.accounts.get(id).await.unwrap();
    assert_eq!(account.email, "me@example.com");
    assert_eq!(account.login_name(), "me");
    assert_eq!(account.display_name, None);
    assert_eq!(account.state, AccountState::Active);
    assert_eq!(setup.smtp_logins(), 1);

    // The second time, no server is asked: that could count as a failed login there.
    let mut input = setup.input();
    input.email = "ME@example.com".to_owned();
    assert_eq!(
        setup.add(input).await.unwrap_err().code,
        "duplicate_account"
    );
    assert_eq!(setup.smtp_logins(), 1);
}

#[tokio::test]
async fn a_refused_login_adds_nothing_and_shows_what_the_server_said() {
    let setup = Setup::new().await;
    setup.imap.once(
        "AUTHENTICATE",
        [Step::finish("NO [AUTHENTICATIONFAILED] Turn on IMAP first")],
    );
    let error = setup.add(setup.input()).await.unwrap_err();
    assert_eq!(error.code, "login_refused");
    assert_eq!(error.server_text.as_deref(), Some("Turn on IMAP first"));
    assert_eq!(setup.smtp_logins(), 0, "one wrong password, one attempt");
    assert_eq!(setup.count().await, 0);

    setup.smtp.answer_logins("535 5.7.8 Turn on SMTP first");
    let error = setup.add(setup.input()).await.unwrap_err();
    assert_eq!(error.code, "outgoing_login_refused");
    assert!(error.server_text.unwrap().contains("Turn on SMTP first"));
    assert_eq!(setup.count().await, 0);

    // The user can still choose to only receive mail.
    let mut input = setup.input();
    input.check_outgoing = false;
    setup.add(input).await.unwrap();
    assert_eq!(setup.count().await, 1);
}

#[tokio::test]
async fn servers_that_need_a_browser_login_never_see_the_password() {
    let setup = Setup::new().await;
    for (host, provider) in [
        ("imap.gmail.com", OAuthProvider::Gmail),
        ("smtp.office365.com", OAuthProvider::Outlook),
    ] {
        let mut input = setup.input();
        input.smtp.host = host.to_owned();
        let error = setup.add(input).await.unwrap_err();
        assert_eq!(error.code, "oauth_required");
        assert_eq!(error.provider, Some(provider));
    }
    let mut input = setup.input();
    input.password = "".into();
    assert_eq!(setup.add(input).await.unwrap_err().code, "empty_password");
    assert_eq!(setup.imap.connections(), 0);

    let expected = AccountSetup::OAuth {
        provider: OAuthProvider::Gmail,
    };
    assert_eq!(
        setup.api.query_account_setup(" a@gmail.com ").unwrap(),
        expected
    );
    let error = setup.api.query_account_setup("gmail.com").unwrap_err();
    assert_eq!(error.code(), "invalid_address");
}

#[tokio::test]
async fn a_test_that_hangs_can_be_cancelled() {
    let setup = Setup::new().await;
    setup.imap.always("AUTHENTICATE", [Step::Stall]);
    let cancel = async {
        setup.imap.received("AUTHENTICATE", 1).await;
        setup.api.action_cancel_adding();
    };
    let (result, ()) = tokio::join!(setup.add(setup.input()), cancel);
    assert_eq!(result.unwrap_err().code, "cancelled");
    assert_eq!(setup.count().await, 0);
}

#[tokio::test]
async fn a_browser_login_adds_the_account_that_was_logged_in_to() {
    let setup = Setup::new().await;
    // Otherwise the engine would connect to the real Gmail.
    let port = setup.imap.address().port();
    let redirect = setup.fixture.store.write(move |tx| {
        tx.execute_batch(&format!(
            "CREATE TRIGGER redirect AFTER INSERT ON accounts BEGIN
                 UPDATE accounts SET imap_host = '127.0.0.1', imap_port = {port}
                 WHERE id = new.id;
             END"
        ))?;
        Ok(())
    });
    redirect.await.unwrap();

    let browser = setup.fixture.server.clone();
    let open = async |url: String| {
        assert!(url.contains("login_hint=typed%40example.com"));
        tokio::spawn(async move { browser.approve(&url).await });
        Ok(())
    };
    let id = setup
        .api
        .action_add_oauth_account(OAuthProvider::Gmail, Some("typed@example.com"), open)
        .await
        .unwrap();
    let account = setup.fixture.accounts.get(id).await.unwrap();
    assert_eq!(account.email, "user@example.com");
    // The engine starts with it by itself.
    timeout(PATIENCE, setup.imap.received("AUTHENTICATE XOAUTH2", 1))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_new_browser_login_replaces_one_that_was_abandoned() {
    let setup = Setup::new().await;
    let opened = Arc::new(Notify::new());
    let first = setup
        .api
        .action_add_oauth_account(OAuthProvider::Gmail, None, async |_| {
            opened.notify_one();
            Ok(())
        });
    let second = async {
        opened.notified().await;
        let refuse = async |url: String| {
            let browser = setup.fixture.server.clone();
            tokio::spawn(async move { browser.refuse(&url).await });
            Ok(())
        };
        setup
            .api
            .action_add_oauth_account(OAuthProvider::Gmail, None, refuse)
            .await
    };
    let (first, second) = timeout(PATIENCE, async { tokio::join!(first, second) })
        .await
        .unwrap();
    assert!(matches!(first, Err(Error::Cancelled)), "{first:?}");
    assert_eq!(second.unwrap_err().code(), "oauth_denied");
    assert_eq!(setup.count().await, 0);

    let failing = async |_| Err(Error::Browser(std::io::Error::other("no browser")));
    let error = setup
        .api
        .action_add_oauth_account(OAuthProvider::Gmail, None, failing)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "browser_failed");
}
