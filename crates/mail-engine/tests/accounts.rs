//! Accounts from adding to removing, with OAuth against a fake authorization server.

mod support;

use mail_engine::{
    Account, AccountState, Accounts, AuthKind, Credentials, Error, PasswordAccount, Provider,
    Result, SecretStore, Server, TlsMode, preset,
    secrecy::{ExposeSecret, SecretString},
};
use mail_proto::{imap::Connector, oauth::OAuthError};
use mail_test_server::{FakeServer, Step};
use support::Fixture;

async fn add_gmail(fixture: &Fixture) -> Result<Account> {
    let login = fixture.accounts.start_login(Provider::Gmail, None).await?;
    let url = login.url().to_owned();
    let (account, page) = tokio::join!(
        fixture.accounts.add_oauth(login, Some("Me".to_owned())),
        fixture.server.approve(&url)
    );
    assert!(page.contains("Return to Colimail"), "{page}");
    account
}

async fn token(accounts: &Accounts, id: i64) -> Result<String> {
    match accounts.credentials(id).await? {
        Credentials::AccessToken(token) => Ok(token.expose_secret().to_owned()),
        Credentials::Password(_) => panic!("got a password"),
    }
}

fn server(host: &str) -> Server {
    Server {
        host: host.to_owned(),
        port: 993,
        tls: TlsMode::Implicit,
    }
}

fn password_account(email: &str) -> PasswordAccount {
    let (imap, smtp) = preset(Provider::Gmx).unwrap();
    PasswordAccount::new(Provider::Gmx, email, None, None, imap, smtp).unwrap()
}

#[tokio::test]
async fn login_adds_an_account_that_can_connect() {
    let mut fixture = Fixture::new().await;
    let account = add_gmail(&fixture).await.unwrap();
    assert_eq!(account.email, "user@example.com");
    assert_eq!(account.login_name(), "user@example.com");
    assert_eq!(account.display_name.as_deref(), Some("Me"));
    assert_eq!(account.auth_kind, AuthKind::OAuth);
    assert_eq!(account.state, AccountState::Active);
    assert_eq!(account.imap.host, "imap.gmail.com");

    let first = token(&fixture.accounts, account.id).await.unwrap();
    assert!(first.starts_with("access-secret-"));
    fixture.restart();
    assert_eq!(token(&fixture.accounts, account.id).await.unwrap(), first);
    assert_eq!(fixture.server.state().refreshes, 0, "still valid");
}

#[tokio::test]
async fn refused_and_incomplete_logins_add_nothing() {
    let fixture = Fixture::new().await;
    let accounts = &fixture.accounts;

    let login = accounts.start_login(Provider::Gmail, None).await.unwrap();
    let url = login.url().to_owned();
    let (result, page) = tokio::join!(accounts.add_oauth(login, None), fixture.server.refuse(&url));
    assert_eq!(result.unwrap_err().code(), "oauth_denied");
    assert!(page.contains("not authorized"), "{page}");

    fixture.server.state().granted_scopes = Some("openid".to_owned());
    let error = add_gmail(&fixture).await.unwrap_err();
    assert!(matches!(error, Error::OAuth(OAuthError::MailScopeMissing)));

    assert!(accounts.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn expiring_tokens_are_refreshed_and_saved() {
    for rotate in [false, true] {
        let mut fixture = Fixture::new().await;
        fixture.server.state().rotate = rotate;
        // Not expired yet, but too close to it.
        fixture.server.state().lifetime = 60;
        let id = add_gmail(&fixture).await.unwrap().id;

        let first = token(&fixture.accounts, id).await.unwrap();
        fixture.restart();
        fixture.server.state().lifetime = 3600;
        let second = token(&fixture.accounts, id).await.unwrap();
        assert_ne!(first, second);
        fixture.restart();
        assert_eq!(token(&fixture.accounts, id).await.unwrap(), second);
        assert_eq!(fixture.server.state().refreshes, 2, "rotate: {rotate}");
    }
}

#[tokio::test]
async fn simultaneous_connections_share_one_refresh() {
    let fixture = Fixture::new().await;
    fixture.server.state().lifetime = 0;
    let id = add_gmail(&fixture).await.unwrap().id;
    fixture.server.state().lifetime = 3600;

    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let accounts = fixture.accounts.clone();
            tokio::spawn(async move { token(&accounts, id).await.unwrap() })
        })
        .collect();
    let mut tokens = Vec::new();
    for task in tasks {
        tokens.push(task.await.unwrap());
    }
    tokens.dedup();
    assert_eq!(tokens.len(), 1);
    assert_eq!(fixture.server.state().refreshes, 1);
}

/// With rotation, losing the response would lock the user out.
#[tokio::test]
async fn refresh_is_saved_even_if_the_caller_stops_waiting() {
    let fixture = Fixture::new().await;
    fixture.server.state().lifetime = 0;
    fixture.server.state().rotate = true;
    let id = add_gmail(&fixture).await.unwrap().id;
    fixture.server.state().lifetime = 3600;

    let refreshing = fixture.accounts.credentials(id);
    tokio::select! {
        biased;
        _ = refreshing => panic!("finished without waiting"),
        () = std::future::ready(()) => {}
    }
    token(&fixture.accounts, id).await.unwrap();
    assert_eq!(fixture.server.state().refreshes, 1);
}

#[tokio::test]
async fn revoked_login_stops_retries_until_the_user_logs_in_again() {
    let mut fixture = Fixture::new().await;
    fixture.server.state().lifetime = 0;
    let id = add_gmail(&fixture).await.unwrap().id;

    let revoked = r#"{"error":"invalid_grant","error_description":"Token has been revoked."}"#;
    fixture.server.state().failure = Some((400, revoked.to_owned()));
    for _ in 0..3 {
        let error = token(&fixture.accounts, id).await.unwrap_err();
        assert!(matches!(error, Error::LoginRequired), "{error}");
        fixture.restart();
    }
    assert_eq!(fixture.server.state().refreshes, 1, "asked only once");
    let state = fixture.accounts.list().await.unwrap()[0].state;
    assert_eq!(state, AccountState::LoginRequired);

    fixture.server.state().failure = None;
    fixture.server.state().lifetime = 3600;
    let reauthorize = async |email: &str| {
        fixture.server.state().email = email.to_owned();
        let accounts = &fixture.accounts;
        let login = accounts.start_login(Provider::Gmail, None).await.unwrap();
        let url = login.url().to_owned();
        tokio::join!(
            accounts.reauthorize(id, login),
            fixture.server.approve(&url)
        )
        .0
    };
    let error = reauthorize("somebody-else@example.com").await.unwrap_err();
    assert!(matches!(error, Error::WrongAccount));
    let error = token(&fixture.accounts, id).await.unwrap_err();
    assert!(matches!(error, Error::LoginRequired));

    reauthorize("User@example.com").await.unwrap();
    token(&fixture.accounts, id).await.unwrap();
}

#[tokio::test]
async fn temporary_failures_do_not_end_the_login() {
    let fixture = Fixture::new().await;
    fixture.server.state().lifetime = 0;
    let id = add_gmail(&fixture).await.unwrap().id;
    fixture.server.state().lifetime = 3600;

    for (status, body, code) in [
        (503, "<html>Service Unavailable</html>", "oauth_unreachable"),
        (429, "{}", "oauth_unreachable"),
        (200, "<html>Log in to this Wi-Fi</html>", "oauth_failed"),
        (401, r#"{"error":"invalid_client"}"#, "oauth_failed"),
    ] {
        fixture.server.state().failure = Some((status, body.to_owned()));
        let error = token(&fixture.accounts, id).await.unwrap_err();
        assert_eq!(error.code(), code, "{status}: {error}");
    }

    fixture.server.state().failure = None;
    token(&fixture.accounts, id).await.unwrap();
}

#[tokio::test]
async fn gmail_and_outlook_refuse_passwords() {
    let build = |provider, imap: &str, smtp: &str| {
        PasswordAccount::new(
            provider,
            "user@example.com",
            None,
            None,
            server(imap),
            server(smtp),
        )
    };
    let own = "mail.example.com";
    for (provider, imap, smtp) in [
        (Provider::Gmail, "imap.gmail.com", "smtp.gmail.com"),
        (Provider::Outlook, own, own),
        (Provider::Other, "imap.gmail.com", own),
        (Provider::Other, own, "SMTP.gmail.com."),
        (Provider::Gmx, "outlook.office365.com", own),
        (Provider::Other, own, "smtp.office365.com"),
    ] {
        let error = build(provider, imap, smtp).unwrap_err();
        assert_eq!(error.code(), "oauth_required", "{imap} {smtp}");
    }
    build(Provider::Other, own, own).unwrap();

    let fixture = Fixture::new().await;
    let Err(error) = fixture.accounts.start_login(Provider::Gmx, None).await else {
        panic!("started an OAuth login for GMX");
    };
    assert_eq!(error.code(), "oauth_unsupported");
}

#[tokio::test]
async fn password_accounts_can_be_added_listed_and_removed() {
    let mut fixture = Fixture::new().await;
    let password = SecretString::from("pässword \"1\"");
    let accounts = &fixture.accounts;
    let first = accounts
        .add_password(password_account("a@gmx.de"), &password)
        .await
        .unwrap();
    let second = accounts
        .add_password(password_account("b@gmx.de"), &password)
        .await
        .unwrap();

    let error = accounts
        .add_password(password_account("A@GMX.de"), &password)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::DuplicateAccount));
    let error = accounts
        .add_password(password_account("c@gmx.de"), &SecretString::from(""))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::EmptyPassword));

    fixture.restart();
    let accounts = &fixture.accounts;
    let listed = accounts.list().await.unwrap();
    let emails: Vec<_> = listed.iter().map(|account| &account.email).collect();
    assert_eq!(emails, ["a@gmx.de", "b@gmx.de"]);
    match accounts.credentials(first.id).await.unwrap() {
        Credentials::Password(found) => {
            assert_eq!(found.expose_secret(), password.expose_secret())
        }
        Credentials::AccessToken(_) => panic!("got a token"),
    }

    let secret_name = format!("account-{}", first.id);
    assert!(fixture.secrets.get(&secret_name).unwrap().is_some());
    accounts.remove(first.id).await.unwrap();
    assert!(fixture.secrets.get(&secret_name).unwrap().is_none());
    assert_eq!(accounts.list().await.unwrap().len(), 1);
    let error = accounts.credentials(first.id).await.unwrap_err();
    assert!(matches!(error, Error::AccountNotFound));
    let error = accounts.remove(first.id).await.unwrap_err();
    assert!(matches!(error, Error::AccountNotFound));
    accounts.credentials(second.id).await.unwrap();
}

#[tokio::test]
async fn lost_credentials_require_a_new_login() {
    let fixture = Fixture::new().await;
    let password = SecretString::from("secret");
    let account = fixture
        .accounts
        .add_password(password_account("a@gmx.de"), &password)
        .await
        .unwrap();
    let name = format!("account-{}", account.id);
    fixture.secrets.delete(&name).unwrap();
    let error = fixture.accounts.credentials(account.id).await.unwrap_err();
    assert!(matches!(error, Error::LoginRequired));
    let state = fixture.accounts.list().await.unwrap()[0].state;
    assert_eq!(state, AccountState::LoginRequired);
}

#[tokio::test]
async fn addresses_and_user_names_cannot_inject_commands() {
    let build = |email: &str, login_name: Option<&str>| {
        let (imap, smtp) = preset(Provider::Gmx).unwrap();
        PasswordAccount::new(Provider::Other, email, login_name, None, imap, smtp)
    };
    for email in ["", "a", "@b", "a@", "a b@c.de", "a@b.de\r\nX", "a\0@b.de"] {
        let error = build(email, None).unwrap_err();
        assert_eq!(error.code(), "invalid_address", "{email:?}");
    }
    let error = build("a@b.de", Some("a\r\nA1 LOGOUT")).unwrap_err();
    assert_eq!(error.code(), "invalid_login_name");
    build(" a@b.de ", Some("DOMAIN\\some user")).unwrap();
}

/// Servers can refuse a token before it expires. One new token is worth a try, more are not.
#[tokio::test]
async fn refused_access_token_is_replaced_once() {
    let fixture = Fixture::new().await;
    let id = add_gmail(&fixture).await.unwrap().id;
    let imap = FakeServer::start().await;
    imap.set_capabilities("IMAP4rev1 AUTH=XOAUTH2 SASL-IR");
    let port = imap.address().port();
    let redirect = fixture.store.write(move |tx| {
        let update = "UPDATE accounts SET imap_host = '127.0.0.1', imap_port = ?1";
        tx.execute(update, [port])?;
        Ok(())
    });
    redirect.await.unwrap();
    let connector = Connector::trusting(imap.authority()).unwrap();

    let refused = || {
        [Step::finish(
            "NO [AUTHENTICATIONFAILED] Invalid credentials",
        )]
    };
    imap.once("AUTHENTICATE", refused());
    fixture.accounts.connect(id, &connector).await.unwrap();
    assert_eq!(fixture.server.state().refreshes, 1);
    let logins: Vec<_> = imap.commands();
    let logins: Vec<_> = logins.iter().filter(|c| c.starts_with("AUTH")).collect();
    assert_eq!(logins.len(), 2);
    assert_ne!(logins[0], logins[1]);

    imap.always("AUTHENTICATE", refused());
    for _ in 0..2 {
        let Err(error) = fixture.accounts.connect(id, &connector).await else {
            panic!("connected with a refused token");
        };
        assert!(matches!(error, Error::LoginRequired), "{error}");
    }
    assert_eq!(fixture.server.state().refreshes, 2);
    assert_eq!(imap.connections(), 4);
    let state = fixture.accounts.get(id).await.unwrap().state;
    assert_eq!(state, AccountState::LoginRefused);
}
