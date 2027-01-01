//! The master password as the application uses it. This is a test binary of its own because it
//! records everything that the process logs.

use std::{
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex, Once},
};

use mail_engine::{
    Accounts, Credentials, Error, MemorySecretStore, OAuthClients, PasswordAccount, Provider,
    SecretStore, Vault,
    gate::{self, Gate},
    preset,
    secrecy::{ExposeSecret, SecretString},
};
use mail_store::USER_SESSION;
use mail_test_server::FakeSupabase;
use tempfile::TempDir;
use tracing_subscriber::filter::LevelFilter;
use user_session::{Server, Status, UserSession};

const OLD: &str = "old-secret-password";
const NEW: &str = "new-secret-password";
const LOGIN: &str = "login-secret";

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct Recorder;

impl Write for Recorder {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn record() {
    static START: Once = Once::new();
    START.call_once(|| {
        tracing_subscriber::fmt()
            .with_max_level(LevelFilter::TRACE)
            .with_ansi(false)
            .with_writer(|| Recorder)
            .init();
    });
}

fn secret(text: &str) -> SecretString {
    text.into()
}

async fn gate(dir: &Path, secrets: &Arc<MemorySecretStore>) -> Gate {
    let secrets = Arc::clone(secrets) as Arc<dyn SecretStore>;
    Gate::new(dir.to_owned(), secrets).await.unwrap()
}

async fn accounts(vault: Arc<Vault>) -> Accounts {
    let clients = OAuthClients::default();
    gate::open(vault, clients).await.unwrap().1
}

/// Whether anybody who can read the keyring gets the login or the data key.
fn is_readable(secrets: &MemorySecretStore, id: i64) -> bool {
    let login = secrets.get(&format!("account-{id}")).unwrap().unwrap();
    let is_readable = String::from_utf8_lossy(login.expose()).contains(LOGIN);
    assert_eq!(secrets.get("data-key").unwrap().is_some(), is_readable);
    is_readable
}

async fn add_account(accounts: &Accounts) -> i64 {
    let (imap, smtp) = preset(Provider::Gmx).unwrap();
    let account = PasswordAccount::new(Provider::Gmx, "a@gmx.net", None, None, imap, smtp);
    let account = accounts
        .add_password(account.unwrap(), &secret(LOGIN))
        .await;
    account.unwrap().id
}

async fn check_login(accounts: &Accounts, id: i64) {
    let Credentials::Password(password) = accounts.credentials(id).await.unwrap() else {
        panic!("it logs in with a password");
    };
    assert_eq!(password.expose_secret(), LOGIN);
}

#[tokio::test]
async fn the_accounts_survive_every_change_and_nothing_is_logged() {
    record();
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let first = gate(dir.path(), &secrets).await;
    let protection = first.protection().unwrap();
    assert!(!protection.locked && !protection.has_password);
    let list = accounts(first.vault().unwrap()).await;
    let id = add_account(&list).await;
    assert!(is_readable(&secrets, id));

    first.set_password(&list, secret(OLD)).await.unwrap();
    assert!(!is_readable(&secrets, id));
    check_login(&list, id).await;
    let protection = first.protection().unwrap();
    assert!(!protection.locked && protection.has_password);
    let wrong = first.change_password(secret(NEW), secret(NEW)).await;
    let mut errors = vec![wrong.unwrap_err()];
    first
        .change_password(secret(OLD), secret(NEW))
        .await
        .unwrap();

    // The next start.
    let second = gate(dir.path(), &secrets).await;
    assert!(second.protection().unwrap().locked && second.vault().is_none());
    errors.push(second.remove_password(secret(NEW)).await.unwrap_err());
    let unlock = second.unlock(secret(OLD), async |_| panic!("the password is wrong"));
    errors.push(unlock.await.unwrap_err());
    // It stays locked if the data cannot be used.
    let unlock = second.unlock(secret(NEW), async |_| Err(Error::Panicked));
    errors.push(unlock.await.unwrap_err());
    assert!(second.protection().unwrap().locked);
    // As if another program had changed the login meanwhile.
    let value = format!(r#"{{"kind":"password","password":"{LOGIN}"}}"#);
    let name = format!("account-{id}");
    let sealed = secrets.get(&name).unwrap().unwrap();
    secrets.set(&name, value.as_bytes()).unwrap();
    let mut list = None;
    second
        .unlock(secret(NEW), async |vault| {
            list = Some(accounts(vault).await);
            Ok(())
        })
        .await
        .unwrap();
    assert!(!is_readable(&secrets, id));
    secrets.set(&name, sealed.expose()).unwrap();
    check_login(&list.unwrap(), id).await;
    // The second time, there is nothing to do.
    let unlock = second.unlock(secret("anything"), async |_| panic!("it is open"));
    unlock.await.unwrap();

    second.remove_password(secret(NEW)).await.unwrap();
    let third = gate(dir.path(), &secrets).await;
    assert!(!third.protection().unwrap().locked);
    check_login(&accounts(third.vault().unwrap()).await, id).await;

    let codes: Vec<_> = errors.iter().map(Error::code).collect();
    assert_eq!(
        codes,
        [
            "wrong_password",
            "locked",
            "wrong_password",
            "internal_error"
        ]
    );
    let log = String::from_utf8(LOG.lock().unwrap().clone()).unwrap();
    for expected in ["a master password was set", "the data was unlocked"] {
        assert!(log.contains(expected), "{expected:?} is not in\n{log}");
    }
    let shown = format!("{log}{errors:?}{:?}", secret(OLD));
    assert!(!shown.contains("-secret"), "{shown}");
}

#[tokio::test]
async fn starting_over_leaves_no_accounts_and_no_password() {
    record();
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let first = gate(dir.path(), &secrets).await;
    let (store, list) = gate::open(first.vault().unwrap(), OAuthClients::default())
        .await
        .unwrap();
    let id = add_account(&list).await;
    first.set_password(&list, secret(OLD)).await.unwrap();
    drop(first);
    store.close();

    let second = gate(dir.path(), &secrets).await;
    let mut list = None;
    let start = second.start_over(async |vault| {
        list = Some(accounts(vault).await);
        Ok(())
    });
    start.await.unwrap();
    let list = list.unwrap();
    assert!(list.list().await.unwrap().is_empty());
    let protection = second.protection().unwrap();
    assert!(!protection.locked && !protection.has_password);
    // The new account gets the same name in the keyring as the old one.
    assert_eq!(add_account(&list).await, id);
    check_login(&list, id).await;
    // Data that is open is never deleted.
    second
        .start_over(async |_| panic!("it is open"))
        .await
        .unwrap();
    assert_eq!(list.list().await.unwrap().len(), 1);
}

const EMAIL: &str = "user@example.com";

fn user_session(server: &FakeSupabase, vault: Arc<Vault>) -> UserSession {
    UserSession::new(Server::new(&server.url(), FakeSupabase::KEY), vault)
}

async fn sign_in(server: &FakeSupabase, session: &UserSession) {
    server.pass_minute();
    session.request_code(EMAIL, "en").await.unwrap();
    let code = server.code(EMAIL).unwrap().into();
    session.sign_in_with_code(EMAIL, &code, "en").await.unwrap();
}

/// Whether anybody who can read the keyring gets the tokens or the address of the user.
fn is_session_readable(secrets: &MemorySecretStore) -> bool {
    let entry = secrets.get(USER_SESSION).unwrap().unwrap();
    let text = String::from_utf8_lossy(entry.expose()).into_owned();
    let is_readable = text.contains("secret-refresh-");
    assert_eq!(text.contains("secret-access-"), is_readable);
    assert_eq!(text.contains(EMAIL), is_readable);
    is_readable
}

async fn check_session(server: &FakeSupabase, session: &UserSession) {
    let email = EMAIL.to_owned();
    assert_eq!(session.status().await.unwrap(), Status::SignedIn { email });
    let token = session.access_token().await.unwrap();
    assert!(server.accepts(token.expose_secret()));
}

#[tokio::test]
async fn the_user_session_is_encrypted_whatever_comes_first() {
    record();
    let server = FakeSupabase::start().await;
    for signs_in_first in [true, false] {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let first = gate(dir.path(), &secrets).await;
        let list = accounts(first.vault().unwrap()).await;
        let session = user_session(&server, first.vault().unwrap());
        if signs_in_first {
            sign_in(&server, &session).await;
            assert!(is_session_readable(&secrets));
            first.set_password(&list, secret(OLD)).await.unwrap();
        } else {
            first.set_password(&list, secret(OLD)).await.unwrap();
            sign_in(&server, &session).await;
        }
        assert!(!is_session_readable(&secrets));
        check_session(&server, &session).await;
        // Also after a refresh, which saves it again.
        server.set_lifetime(60);
        sign_in(&server, &session).await;
        server.set_lifetime(3600);
        check_session(&server, &session).await;
        assert!(!is_session_readable(&secrets));

        // While it is locked, nobody gets the keys. Without them, nobody seems to be signed in, and
        // the server is not asked.
        let second = gate(dir.path(), &secrets).await;
        assert!(second.vault().is_none());
        let count = server.requests().len();
        let raw = Arc::clone(&secrets) as Arc<dyn SecretStore>;
        let locked = UserSession::new(Server::new(&server.url(), FakeSupabase::KEY), raw);
        assert_eq!(locked.status().await.unwrap(), Status::SignedOut);
        let token = locked.access_token().await;
        assert!(matches!(token, Err(user_session::Error::SignedOut)));
        assert_eq!(server.requests().len(), count);

        let mut session = None;
        let unlock = second.unlock(secret(OLD), async |vault| {
            accounts(Arc::clone(&vault)).await;
            session = Some(user_session(&server, vault));
            Ok(())
        });
        unlock.await.unwrap();
        check_session(&server, &session.unwrap()).await;

        second.remove_password(secret(OLD)).await.unwrap();
        let third = gate(dir.path(), &secrets).await;
        let session = user_session(&server, third.vault().unwrap());
        check_session(&server, &session).await;
    }
}

#[tokio::test]
async fn a_session_that_was_left_readable_is_encrypted_when_the_data_is_opened() {
    record();
    let server = FakeSupabase::start().await;
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let first = gate(dir.path(), &secrets).await;
    let list = accounts(first.vault().unwrap()).await;
    sign_in(&server, &user_session(&server, first.vault().unwrap())).await;
    let readable = secrets.get(USER_SESSION).unwrap().unwrap();
    first.set_password(&list, secret(OLD)).await.unwrap();

    secrets.set(USER_SESSION, readable.expose()).unwrap();
    assert!(is_session_readable(&secrets));
    let second = gate(dir.path(), &secrets).await;
    let mut session = None;
    let unlock = second.unlock(secret(OLD), async |vault| {
        accounts(Arc::clone(&vault)).await;
        session = Some(user_session(&server, vault));
        Ok(())
    });
    unlock.await.unwrap();
    assert!(!is_session_readable(&secrets));
    check_session(&server, &session.unwrap()).await;
}

#[tokio::test]
async fn starting_over_signs_out() {
    record();
    let server = FakeSupabase::start().await;
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let first = gate(dir.path(), &secrets).await;
    let (store, list) = gate::open(first.vault().unwrap(), OAuthClients::default())
        .await
        .unwrap();
    sign_in(&server, &user_session(&server, first.vault().unwrap())).await;
    first.set_password(&list, secret(OLD)).await.unwrap();
    drop(first);
    store.close();

    let second = gate(dir.path(), &secrets).await;
    let mut session = None;
    let start = second.start_over(async |vault| {
        accounts(Arc::clone(&vault)).await;
        session = Some(user_session(&server, vault));
        Ok(())
    });
    start.await.unwrap();
    assert!(secrets.get(USER_SESSION).unwrap().is_none());
    let session = session.unwrap();
    assert_eq!(session.status().await.unwrap(), Status::SignedOut);
    sign_in(&server, &session).await;
    check_session(&server, &session).await;
}
