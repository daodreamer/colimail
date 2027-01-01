//! Adding, changing and removing accounts through the interface layer, against fake servers.

#[path = "support/mailbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod mailbox;
mod support;

use std::{sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mail_engine::{
    AccountState, Connector, Error, Intervals, SecretStore, SmtpConnector, Sync,
    api::{Api, ApiError, Mailbox, Opened, SyncState},
    setup::{
        AccountSettings, AccountSetup, Encryption, OAuthProvider, PasswordChange, PasswordInput,
        ServerSettings,
    },
};
use mail_test_server::{FakeServer, FakeSmtp, Step};
use mailbox::{FakeFolder, Folders, Mail};
use support::Fixture;
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

const PATIENCE: Duration = Duration::from_secs(60);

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
        let api = Self::start(&fixture, &imap, &smtp);
        Self {
            fixture,
            imap,
            smtp,
            api,
        }
    }

    fn start(fixture: &Fixture, imap: &FakeServer, smtp: &FakeSmtp) -> Api {
        let connector = Connector::trusting(imap.authority()).unwrap();
        let sync = Sync::new(fixture.store.clone(), fixture.accounts.clone(), connector);
        Api::start(
            sync,
            fixture.accounts.clone(),
            fixture.store.clone(),
            SmtpConnector::trusting(smtp.authority()).unwrap(),
            mail_engine::Web::new(Arc::new(mail_engine::proxies::NoProxies)).allowing_local(),
            Intervals {
                // Its connection would be counted too.
                ahead: Duration::from_hours(1),
                ..Intervals::default()
            },
        )
    }

    /// Replaces the engine, as if the application had been restarted.
    fn restart(&mut self) {
        self.fixture.restart();
        self.api = Self::start(&self.fixture, &self.imap, &self.smtp);
    }

    /// Lets accounts with a browser login, whose servers are fixed, use the fake server.
    async fn redirect_new_accounts(&self) {
        let port = self.imap.address().port();
        let redirect = self.fixture.store.write(move |tx| {
            tx.execute_batch(&format!(
                "CREATE TRIGGER redirect AFTER INSERT ON accounts BEGIN
                     UPDATE accounts SET imap_host = '127.0.0.1', imap_port = {port}
                     WHERE id = new.id;
                 END"
            ))?;
            Ok(())
        });
        redirect.await.unwrap();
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

    /// The settings as they are, without a new password.
    fn change(&self) -> PasswordChange {
        let input = self.input();
        PasswordChange {
            display_name: None,
            login_name: input.login_name,
            password: None,
            imap: input.imap,
            smtp: input.smtp,
            check_outgoing: true,
        }
    }

    async fn change_to(&self, id: i64, input: PasswordChange) -> Result<(), ApiError> {
        Ok(self.api.action_change_password_account(id, input).await?)
    }

    /// Lets the server refuse every other password.
    fn only_accept(&self, password: &'static str) {
        self.imap.always_with("AUTHENTICATE", move |command| {
            let login = STANDARD
                .decode(command.rsplit(' ').next().unwrap())
                .unwrap();
            let is_right = login.ends_with(format!("\0{password}").as_bytes());
            vec![Step::finish(if is_right {
                "OK done"
            } else {
                "NO [AUTHENTICATIONFAILED] Wrong password"
            })]
        });
    }

    /// Returns the reason that the interface gets together with the state.
    async fn reaches(&self, id: i64, expected: SyncState) -> Option<String> {
        let reached = async {
            loop {
                let accounts = self.api.query_accounts().await.unwrap();
                let account = accounts.into_iter().find(|account| account.id == id);
                let status = account.unwrap().status;
                if status.state == expected {
                    return status.code;
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        let result = timeout(PATIENCE, reached).await;
        result.unwrap_or_else(|_| panic!("not {expected:?}: {:#?}", self.imap.commands()))
    }

    /// The IDs and subjects in all inboxes.
    async fn messages(&self) -> Vec<(i64, String)> {
        let slice = self
            .api
            .query_messages(Mailbox::Inboxes, false, 0, 100)
            .await;
        let rows = slice.unwrap().rows.into_iter();
        rows.map(|row| (row.id, row.subject.unwrap())).collect()
    }

    async fn has_subject(&self, expected: &str) {
        let found = async {
            while self.messages().await.iter().all(|(_, s)| s != expected) {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(PATIENCE, found).await.expect(expected);
    }

    async fn download(&self, message: i64) {
        let downloaded = async {
            while self.api.query_message(message).await.unwrap() == Opened::Downloading {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(PATIENCE, downloaded).await.unwrap();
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
        setup.api.action_cancel_attempt();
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

#[tokio::test]
async fn logins_for_mail_and_for_colimail_exclude_each_other() {
    let setup = Setup::new().await;
    let accounts = &setup.fixture.accounts;
    let add = async |open: &dyn Fn()| {
        let open = async |_| {
            open();
            Ok(())
        };
        let api = &setup.api;
        api.action_add_oauth_account(OAuthProvider::Gmail, None, open)
            .await
            .unwrap_err()
            .code()
    };

    let identity = accounts.start_identity_login().await.unwrap();
    let opened = || panic!("the browser was opened");
    assert_eq!(add(&opened).await, "user_sign_in_running");
    drop(identity);

    let opened = Notify::new();
    let meanwhile = async {
        opened.notified().await;
        let Err(error) = accounts.start_identity_login().await else {
            panic!("both wait for the browser");
        };
        assert_eq!(error.code(), "mail_sign_in_running");
        setup.api.action_cancel_attempt();
    };
    let notify = || opened.notify_one();
    let (code, ()) = timeout(PATIENCE, async { tokio::join!(add(&notify), meanwhile) })
        .await
        .unwrap();
    assert_eq!(code, "cancelled");
    accounts.start_identity_login().await.unwrap();
}

#[tokio::test]
async fn a_new_password_continues_the_sync_and_keeps_the_messages() {
    let setup = Setup::new().await;
    let folders = Folders::serve(&setup.imap, [("INBOX", FakeFolder::new(1..=3))]);
    let id = setup.add(setup.input()).await.unwrap();
    setup.reaches(id, SyncState::UpToDate).await;
    let before = setup.messages().await;
    assert_eq!(before.len(), 3);
    setup.download(before[0].0).await;

    // The password was changed elsewhere.
    setup.only_accept("new secret");
    setup.api.reconnect();
    setup.reaches(id, SyncState::LoginRequired).await;

    let with = |password: &str| PasswordChange {
        password: Some(password.into()),
        ..setup.change()
    };
    let error = setup.change_to(id, with("wrong")).await.unwrap_err();
    assert_eq!(error.code, "login_refused");
    assert_eq!(error.server_text.as_deref(), Some("Wrong password"));
    setup.reaches(id, SyncState::LoginRequired).await;

    folders.add("INBOX", Mail::new(4));
    setup.change_to(id, with("new secret")).await.unwrap();
    setup.has_subject("Message 4").await;
    setup.reaches(id, SyncState::UpToDate).await;
    let after = setup.messages().await;
    assert!(before.iter().all(|message| after.contains(message)));
    let opened = setup.api.query_message(before[0].0).await.unwrap();
    assert!(matches!(opened, Opened::Ready { .. }), "still downloaded");
}

#[tokio::test]
async fn refused_settings_change_nothing() {
    let setup = Setup::new().await;
    let id = setup.add(setup.input()).await.unwrap();
    let before = setup.fixture.accounts.get(id).await.unwrap();
    let secret = || {
        let secret = setup.fixture.secrets.get(&format!("account-{id}")).unwrap();
        secret.unwrap().expose().to_vec()
    };
    let secret_before = secret();

    setup.smtp.answer_logins("535 5.7.8 no");
    let input = || PasswordChange {
        display_name: Some("New".to_owned()),
        password: Some("other".into()),
        ..setup.change()
    };
    let error = setup.change_to(id, input()).await.unwrap_err();
    assert_eq!(error.code, "outgoing_login_refused");
    let mut google = input();
    google.imap.host = "imap.gmail.com".to_owned();
    let error = setup.change_to(id, google).await.unwrap_err();
    assert_eq!(error.code, "oauth_required");
    assert_eq!(setup.fixture.accounts.get(id).await.unwrap(), before);
    assert_eq!(secret(), secret_before);

    // As when adding it, receiving is enough if the user says so.
    let only_receive = PasswordChange {
        check_outgoing: false,
        ..input()
    };
    setup.change_to(id, only_receive).await.unwrap();
    let after = setup.fixture.accounts.get(id).await.unwrap();
    assert_eq!(after.display_name.as_deref(), Some("New"));
    assert_ne!(secret(), secret_before);

    let error = setup.change_to(999, input()).await.unwrap_err();
    assert_eq!(error.code, "account_not_found");
}

/// Otherwise, whoever controls the interface could send the password to a server of their own.
#[tokio::test]
async fn the_saved_password_is_never_sent_to_another_server() {
    let setup = Setup::new().await;
    let id = setup.add(setup.input()).await.unwrap();
    let smtp_logins = setup.smtp_logins();
    for change in [
        |input: &mut PasswordChange| input.imap.host = "localhost".to_owned(),
        |input: &mut PasswordChange| input.smtp.host = "localhost".to_owned(),
    ] {
        let mut input = setup.change();
        change(&mut input);
        let error = setup.change_to(id, input).await.unwrap_err();
        assert_eq!(error.code, "password_needed");
        let mut input = setup.change();
        change(&mut input);
        input.password = Some("".into());
        let error = setup.change_to(id, input).await.unwrap_err();
        assert_eq!(error.code, "password_needed");
    }
    assert_eq!(setup.smtp_logins(), smtp_logins);

    // For the same servers, it does not have to be entered again.
    let mut input = setup.change();
    input.login_name = None;
    setup.change_to(id, input).await.unwrap();
    assert_eq!(setup.smtp_logins(), smtp_logins + 1);
    let settings = setup.api.query_account_settings(id).await.unwrap();
    let expected = AccountSettings::Password {
        display_name: None,
        login_name: None,
        imap: setup.input().imap,
        smtp: setup.input().smtp,
    };
    assert_eq!(settings, expected);
}

#[tokio::test]
async fn the_name_can_be_changed_without_a_connection() {
    let setup = Setup::new().await;
    let id = setup.add(setup.input()).await.unwrap();
    setup.imap.always("AUTHENTICATE", [Step::Stall]);
    let smtp_logins = setup.smtp_logins();
    let input = PasswordChange {
        display_name: Some(" Me ".to_owned()),
        ..setup.change()
    };
    let changed = timeout(Duration::from_secs(5), setup.change_to(id, input));
    changed.await.expect("nobody is asked").unwrap();
    let account = setup.fixture.accounts.get(id).await.unwrap();
    assert_eq!(account.display_name.as_deref(), Some("Me"));
    assert_eq!(setup.smtp_logins(), smtp_logins);
}

/// Another server can use the same UIDs, and even the same UIDVALIDITY, for other messages.
#[tokio::test]
async fn messages_are_not_mixed_up_with_those_of_another_server() {
    let setup = Setup::new().await;
    let folders = Folders::serve(&setup.imap, [("INBOX", FakeFolder::new(1..=3))]);
    let id = setup.add(setup.input()).await.unwrap();
    setup.reaches(id, SyncState::UpToDate).await;

    let mut other = FakeFolder::new([]);
    other.mails = (1..=3).map(|uid| (uid, Mail::new(uid + 10))).collect();
    other.uid_next = Some(4);
    folders.all().insert("INBOX".to_owned(), other);
    let mut input = setup.change();
    input.imap.host = "localhost".to_owned();
    input.password = Some("secret".into());
    setup.change_to(id, input).await.unwrap();
    setup.has_subject("Message 11").await;
    setup.reaches(id, SyncState::UpToDate).await;
    let mut subjects: Vec<_> = setup.messages().await.into_iter().map(|(_, s)| s).collect();
    subjects.sort();
    assert_eq!(subjects, ["Message 11", "Message 12", "Message 13"]);
}

/// A connection that still used the old password fails after the user has entered the new one.
#[tokio::test]
async fn a_late_refusal_does_not_count_against_a_new_password() {
    let setup = Setup::new().await;
    Folders::serve(&setup.imap, [("INBOX", FakeFolder::new(1..=3))]);
    let id = setup.add(setup.input()).await.unwrap();
    setup.reaches(id, SyncState::UpToDate).await;

    let late = Arc::new(Notify::new());
    let answer = Step::finish("NO [AUTHENTICATIONFAILED] Wrong password");
    setup
        .imap
        .once("AUTHENTICATE", [Step::Until(late.clone()), answer]);
    let accounts = setup.fixture.accounts.clone();
    let connector = Connector::trusting(setup.imap.authority()).unwrap();
    let before = setup.imap.commands();
    let logins = before.iter().filter(|c| c.starts_with("AUTHENTICATE"));
    let logins = logins.count();
    let connecting = tokio::spawn(async move { accounts.connect(id, &connector).await.map(drop) });
    setup.imap.received("AUTHENTICATE", logins + 1).await;

    setup.only_accept("new secret");
    let input = PasswordChange {
        password: Some("new secret".into()),
        ..setup.change()
    };
    setup.change_to(id, input).await.unwrap();
    late.notify_one();
    // It tries again with the new one.
    let result = timeout(PATIENCE, connecting).await.unwrap().unwrap();
    result.unwrap();
    let account = setup.fixture.accounts.get(id).await.unwrap();
    assert_eq!(account.state, AccountState::Active);
}

#[tokio::test]
async fn a_browser_login_can_be_repeated_for_the_same_account_only() {
    let setup = Setup::new().await;
    Folders::serve(&setup.imap, [("INBOX", FakeFolder::new(1..=3))]);
    setup.redirect_new_accounts().await;
    let browser = &setup.fixture.server;
    let open = async |url: String| {
        // The user cannot type the address, so it is always the right one.
        let browser = browser.clone();
        tokio::spawn(async move { browser.approve(&url).await });
        Ok(())
    };
    let id = setup
        .api
        .action_add_oauth_account(OAuthProvider::Gmail, None, open)
        .await
        .unwrap();
    setup.reaches(id, SyncState::UpToDate).await;
    let before = setup.messages().await;
    let settings = setup.api.query_account_settings(id).await.unwrap();
    let expected = |name: Option<&str>| AccountSettings::OAuth {
        provider: OAuthProvider::Gmail,
        display_name: name.map(str::to_owned),
    };
    assert_eq!(settings, expected(None));

    // The name needs no login.
    let logins = setup.imap.connections();
    for (name, saved) in [(" Me ", Some("Me")), (" ", None)] {
        let renamed = setup.api.action_rename_account(id, Some(name.to_owned()));
        renamed.await.unwrap();
        let settings = setup.api.query_account_settings(id).await.unwrap();
        assert_eq!(settings, expected(saved));
    }
    assert_eq!(setup.imap.connections(), logins);
    let missing = setup.api.action_rename_account(999, None).await;
    assert_eq!(missing.unwrap_err().code(), "account_not_found");

    // The user has withdrawn the permission.
    let refuse = Step::finish("NO [AUTHENTICATIONFAILED] no");
    setup.imap.always("AUTHENTICATE", [refuse]);
    browser.state().failure = Some((400, r#"{"error":"invalid_grant"}"#.to_owned()));
    setup.api.reconnect();
    setup.reaches(id, SyncState::LoginRequired).await;

    browser.state().failure = None;
    setup.imap.always("AUTHENTICATE", [Step::finish("OK done")]);
    browser.state().email = "somebody-else@example.com".to_owned();
    let error = setup.api.action_reauthorize(id, open).await.unwrap_err();
    assert_eq!(error.code(), "wrong_account");
    setup.reaches(id, SyncState::LoginRequired).await;

    browser.state().email = "user@example.com".to_owned();
    let hinted = async |url: String| {
        assert!(url.contains("login_hint=user%40example.com"), "{url}");
        open(url).await
    };
    setup.api.action_reauthorize(id, hinted).await.unwrap();
    setup.reaches(id, SyncState::UpToDate).await;
    assert_eq!(setup.messages().await, before);

    // There is no password to change.
    let error = setup.change_to(id, setup.change()).await.unwrap_err();
    assert_eq!(error.code, "oauth_required");
}

/// Outlook.com does this while IMAP is turned off there. Logging in again does not help, so the
/// interface has to know the difference.
#[tokio::test]
async fn a_refusal_of_the_mail_server_is_told_apart_from_an_expired_login() {
    let mut setup = Setup::new().await;
    Folders::serve(&setup.imap, [("INBOX", FakeFolder::new(1..=3))]);
    setup.redirect_new_accounts().await;
    let browser = setup.fixture.server.clone();
    let open = async |url: String| {
        let browser = browser.clone();
        tokio::spawn(async move { browser.approve(&url).await });
        Ok(())
    };
    let refuse = || [Step::finish("NO AUTHENTICATE failed.")];

    // The browser login works, and the server refuses it anyway.
    setup.imap.always("AUTHENTICATE", refuse());
    let id = setup
        .api
        .action_add_oauth_account(OAuthProvider::Gmail, None, open)
        .await
        .unwrap();
    let refused = Some("login_refused");
    let code = setup.reaches(id, SyncState::LoginRequired).await;
    assert_eq!(code.as_deref(), refused);

    let logins = setup.imap.connections();
    setup.restart();
    let code = setup.reaches(id, SyncState::LoginRequired).await;
    assert_eq!(code.as_deref(), refused);
    assert_eq!(setup.imap.connections(), logins, "not tried again");

    // It goes away with a login that works.
    setup.imap.always("AUTHENTICATE", [Step::finish("OK done")]);
    setup.api.action_reauthorize(id, open).await.unwrap();
    assert_eq!(setup.reaches(id, SyncState::UpToDate).await, None);

    // The refresh token is invalid, which only takes a new login.
    setup.imap.always("AUTHENTICATE", refuse());
    browser.state().failure = Some((400, r#"{"error":"invalid_grant"}"#.to_owned()));
    setup.api.reconnect();
    assert_eq!(setup.reaches(id, SyncState::LoginRequired).await, None);
    setup.restart();
    assert_eq!(setup.reaches(id, SyncState::LoginRequired).await, None);
}

#[tokio::test]
async fn an_account_can_be_removed_during_a_sync_without_a_trace() {
    let setup = Setup::new().await;
    let folders = Folders::serve(&setup.imap, [("INBOX", FakeFolder::new(1..=3))]);
    let id = setup.add(setup.input()).await.unwrap();
    setup.reaches(id, SyncState::UpToDate).await;
    let mut input = setup.input();
    input.email = "other@example.com".to_owned();
    let other = setup.add(input).await.unwrap();
    setup.reaches(other, SyncState::UpToDate).await;
    let messages = setup.messages().await;
    assert_eq!(messages.len(), 6);
    for (message, _) in &messages {
        setup.download(*message).await;
    }
    let files = || setup.fixture.files();
    assert_eq!(files(), 6);

    // The server takes forever to send the new message.
    folders.add("INBOX", Mail::new(4));
    let fetches = |commands: Vec<String>| {
        let is_fetch = |command: &&String| command.starts_with("UID FETCH");
        commands.iter().filter(is_fetch).count()
    };
    setup.imap.once("UID FETCH", [Step::Stall]);
    let before = fetches(setup.imap.commands());
    setup.api.action_sync_now(id);
    setup.imap.received("UID FETCH", before + 1).await;
    let removed = timeout(Duration::from_secs(5), setup.api.action_remove_account(id));
    removed.await.expect("does not wait").unwrap();

    assert_eq!(files(), 3);
    let secret = |id| setup.fixture.secrets.get(&format!("account-{id}")).unwrap();
    assert!(secret(id).is_none() && secret(other).is_some());
    let left = setup.fixture.store.read(move |tx| {
        let counts = [
            "SELECT count(*) FROM accounts",
            "SELECT count(DISTINCT account_id) FROM folders",
            "SELECT count(*) FROM messages",
            "SELECT count(*) FROM placements",
            "SELECT count(*) FROM search_index WHERE search_index MATCH 'message'",
            "SELECT count(*) FROM dead_blobs",
        ];
        let mut left = Vec::new();
        for sql in counts {
            left.push(tx.query_row(sql, [], |row| row.get::<_, u32>(0))?);
        }
        Ok(left)
    });
    assert_eq!(left.await.unwrap(), [1, 1, 3, 3, 3, 0]);

    // The other one goes on.
    setup.api.action_sync_now(other);
    setup.has_subject("Message 4").await;
    let error = setup.api.action_remove_account(id).await.unwrap_err();
    assert_eq!(error.code(), "account_not_found");
}
