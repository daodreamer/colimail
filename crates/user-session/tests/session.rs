//! Signing in and out and using tokens, with a server that treats refresh tokens like the real one.

use std::{
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use mail_store::{MemorySecretStore, Secret, SecretError, SecretStore, USER_SESSION};
use mail_test_server::{FakeSupabase, UserFault};
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::Notify;
use user_session::{Error, GoogleLogin, Server, Status, UserSession};

const EMAIL: &str = "user@example.com";
/// The SHA-256 of `nonce`.
const HASHED_NONCE: &str = "78377b525757b494427f89014f97d79928f3938d14eb51e20fb5dec9834eb304";
const REFRESH: &str = "/auth/v1/token?grant_type=refresh_token";
const LOGOUT: &str = "/auth/v1/logout?scope=local";
const USER: &str = "/auth/v1/user";
const DELETE: &str = "/rest/v1/rpc/delete_my_account";
/// Only how long a test that fails can take.
const PATIENCE: Duration = Duration::from_secs(60);

/// A keyring that can be read only, or be damaged.
#[derive(Default)]
struct Keyring {
    entries: MemorySecretStore,
    refuses: AtomicBool,
    is_malformed: AtomicBool,
    /// Saving something starts, and goes on after an answer.
    pause: Mutex<Option<(Arc<Notify>, mpsc::Receiver<()>)>>,
}

impl Keyring {
    fn check(&self) -> Result<(), SecretError> {
        if self.refuses.load(Ordering::Relaxed) {
            return Err(SecretError::Failed("a test".to_owned()));
        }
        Ok(())
    }

    fn refuse(&self, refuses: bool) {
        self.refuses.store(refuses, Ordering::Relaxed);
    }

    fn content(&self) -> Option<String> {
        let secret = self.entries.get(USER_SESSION).unwrap()?;
        Some(String::from_utf8_lossy(secret.expose()).into_owned())
    }
}

impl SecretStore for Keyring {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        if self.is_malformed.load(Ordering::Relaxed) {
            return Err(SecretError::Malformed);
        }
        self.entries.get(name)
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        self.check()?;
        let pause = self.pause.lock().unwrap().take();
        if let Some((started, go_on)) = pause {
            started.notify_one();
            go_on.recv().unwrap();
        }
        self.is_malformed.store(false, Ordering::Relaxed);
        self.entries.set(name, value)
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.check()?;
        self.entries.delete(name)
    }
}

struct Fixture {
    server: FakeSupabase,
    keyring: Arc<Keyring>,
    session: UserSession,
}

impl Fixture {
    async fn new() -> Self {
        let server = FakeSupabase::start().await;
        let keyring = Arc::<Keyring>::default();
        Self {
            session: start(&server, &keyring),
            server,
            keyring,
        }
    }

    /// With a user whose access token has to be replaced before it is used.
    async fn stale() -> Self {
        let fixture = Self::new().await;
        fixture.server.set_lifetime(60);
        fixture.sign_in().await;
        fixture.server.expire_access_tokens();
        fixture.server.set_lifetime(3600);
        fixture
    }

    async fn sign_in(&self) {
        self.server.pass_minute();
        self.session.request_code(EMAIL, "en").await.unwrap();
        let code = self.server.code(EMAIL).unwrap().into();
        self.session
            .sign_in_with_code(EMAIL, &code, "en")
            .await
            .unwrap();
    }

    async fn is_signed_in(&self) -> bool {
        match self.session.status().await.unwrap() {
            Status::SignedOut => false,
            Status::SignedIn { email } => {
                assert_eq!(email, EMAIL);
                true
            }
        }
    }

    fn count(&self, path: &str) -> usize {
        let requests = self.server.requests();
        requests.iter().filter(|request| *request == path).count()
    }

    async fn check_token(&self) {
        let token = self.session.access_token().await.unwrap();
        assert!(self.server.accepts(token.expose_secret()));
    }
}

/// As after a start of the application.
fn start(server: &FakeSupabase, keyring: &Arc<Keyring>) -> UserSession {
    let address = Server::new(&server.url(), FakeSupabase::KEY);
    UserSession::new(address, Arc::clone(keyring) as Arc<dyn SecretStore>)
}

async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let waiting = async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let result = tokio::time::timeout(PATIENCE, waiting).await;
    result.unwrap_or_else(|_| panic!("never: {what}"));
}

#[tokio::test]
async fn a_code_signs_in_once() {
    let fixture = Fixture::new().await;
    let (server, session) = (&fixture.server, &fixture.session);
    let mut changes = session.changes();

    session
        .request_code(" User@Example.com ", "zh")
        .await
        .unwrap();
    assert_eq!(server.language(EMAIL).as_deref(), Some("zh"));
    let code = server.code(EMAIL).unwrap();
    let too_often = session.request_code(EMAIL, "zh").await.unwrap_err();
    assert_eq!(too_often.code(), "sign_in_too_often");

    for wrong in ["000000", "x", "", " "] {
        let result = session.sign_in_with_code(EMAIL, &wrong.into(), "zh").await;
        assert!(matches!(result, Err(Error::CodeRejected)), "{wrong:?}");
    }
    let right = SecretString::from(&*code);
    let other = session
        .sign_in_with_code("other@example.com", &right, "zh")
        .await;
    assert!(matches!(other, Err(Error::CodeRejected)));
    assert!(!fixture.is_signed_in().await);
    assert!(fixture.keyring.content().is_none());
    assert!(!changes.has_changed().unwrap());

    // As people copy it.
    let (start, end) = code.split_at(3);
    let code = SecretString::from(format!(" {start} {end}\n"));
    session.sign_in_with_code(EMAIL, &code, "zh").await.unwrap();
    assert!(fixture.is_signed_in().await);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();
    let again = session.sign_in_with_code(EMAIL, &code, "zh").await;
    assert!(matches!(again, Err(Error::CodeRejected)));
    // The failure changes nothing.
    assert!(fixture.is_signed_in().await);
    assert!(!changes.has_changed().unwrap());
    fixture.check_token().await;
}

#[tokio::test]
async fn an_expired_code_can_be_replaced() {
    let fixture = Fixture::new().await;
    let (server, session) = (&fixture.server, &fixture.session);
    session.request_code(EMAIL, "en").await.unwrap();
    let old = SecretString::from(server.code(EMAIL).unwrap());
    server.expire_codes();
    let expired = session
        .sign_in_with_code(EMAIL, &old, "en")
        .await
        .unwrap_err();
    assert_eq!(expired.code(), "sign_in_code_rejected");

    fixture.sign_in().await;
    assert!(fixture.is_signed_in().await);
}

#[tokio::test]
async fn a_code_that_cannot_be_sent_says_why() {
    let fixture = Fixture::new().await;
    let too_long = format!("{}@example.com", "a".repeat(250));
    for address in [
        "",
        "user",
        "@example.com",
        "user@",
        "a b@example.com",
        &too_long,
    ] {
        let result = fixture.session.request_code(address, "en").await;
        assert!(matches!(result, Err(Error::InvalidAddress)), "{address}");
    }
    assert!(fixture.server.requests().is_empty());
    // Only the server finds this one wrong.
    let result = fixture
        .session
        .request_code("user@exa_mple.com", "en")
        .await;
    assert!(matches!(result, Err(Error::InvalidAddress)));

    let reply = |status, code: &str| {
        let body = format!(r#"{{"code":"{code}","message":"Error sending to user@example.com"}}"#);
        UserFault::Reply(status, body)
    };
    for (fault, expected) in [
        (reply(500, "unexpected_failure"), "sign_in_mail_not_sent"),
        (
            reply(400, "email_address_not_authorized"),
            "sign_in_mail_not_sent",
        ),
        (reply(429, "over_request_rate_limit"), "sign_in_too_often"),
        (reply(503, "x"), "sign_in_unreachable"),
        (reply(422, "signup_disabled"), "sign_in_failed"),
        (UserFault::Lose, "sign_in_unreachable"),
    ] {
        fixture.server.fail(fault.clone());
        let error = fixture.session.request_code("a@example.com", "en").await;
        let error = error.unwrap_err();
        assert_eq!(error.code(), expected, "{fault:?}");
        assert!(!format!("{error} {error:?}").contains('@'), "{error:?}");
        fixture.server.pass_minute();
    }
}

/// Signs in with what Google has returned, after the browser is done with it.
async fn use_google(session: &UserSession, browser: impl Future<Output = ()>) -> Result<(), Error> {
    let login = async {
        browser.await;
        Ok::<_, Error>(GoogleLogin {
            id_token: "id".into(),
            access_token: "access".into(),
            nonce: "nonce".into(),
        })
    };
    session.sign_in_with_google(login, "en").await
}

#[tokio::test]
async fn a_login_at_google_signs_in() {
    let fixture = Fixture::new().await;
    let server = &fixture.server;
    server.expect_google("id", "access", HASHED_NONCE, EMAIL);
    use_google(&fixture.session, async {}).await.unwrap();
    assert!(fixture.is_signed_in().await);
    fixture.check_token().await;

    server.expect_google("id", "access", "another", EMAIL);
    let refused = use_google(&fixture.session, async {}).await;
    assert!(matches!(refused, Err(Error::Refused("unknown"))));
    assert!(fixture.is_signed_in().await);
}

#[tokio::test]
async fn a_login_at_google_that_fails_leaves_nothing() {
    let fixture = Fixture::new().await;
    // What the real server says if it does not know the client.
    let audience = r#"{"error":"invalid request",
        "error_description":"Unacceptable audience in id_token: [id]"}"#;
    for (fault, code) in [
        (UserFault::Reply(400, audience.to_owned()), "sign_in_failed"),
        (UserFault::Reply(503, "x".to_owned()), "sign_in_unreachable"),
        (UserFault::Reply(200, "{}".to_owned()), "sign_in_failed"),
    ] {
        fixture.server.fail(fault);
        let error = use_google(&fixture.session, async {}).await.unwrap_err();
        assert_eq!(error.code(), code);
        assert!(!fixture.is_signed_in().await);
        assert_eq!(fixture.keyring.content(), None);
        assert_eq!(fixture.server.session_count(), 0);
    }
    fixture
        .server
        .expect_google("id", "access", HASHED_NONCE, EMAIL);
    use_google(&fixture.session, async {}).await.unwrap();
    assert!(fixture.is_signed_in().await);
}

#[tokio::test]
async fn a_second_login_at_google_does_not_disturb_the_first() {
    let fixture = Fixture::new().await;
    fixture
        .server
        .expect_google("id", "access", HASHED_NONCE, EMAIL);
    let second = async {
        let error = use_google(&fixture.session, async {}).await.unwrap_err();
        assert_eq!(error.code(), "user_sign_in_running");
    };
    use_google(&fixture.session, second).await.unwrap();
    assert!(fixture.is_signed_in().await);
}

#[tokio::test]
async fn a_login_at_google_can_be_cancelled_in_the_browser() {
    let fixture = Fixture::new().await;
    // There is nothing to cancel.
    fixture.session.cancel_sign_in().await;
    for is_dropped in [false, true] {
        let opened = Notify::new();
        let browser = async {
            opened.notify_one();
            std::future::pending().await
        };
        let signing_in = use_google(&fixture.session, browser);
        if is_dropped {
            tokio::select! {
                _ = signing_in => panic!("nobody has logged in"),
                () = opened.notified() => {}
            }
        } else {
            let cancel = async {
                opened.notified().await;
                fixture.session.cancel_sign_in().await;
            };
            let (result, ()) = tokio::join!(signing_in, cancel);
            assert_eq!(result.unwrap_err().code(), "cancelled");
        }
        assert!(fixture.server.requests().is_empty());
    }
    fixture
        .server
        .expect_google("id", "access", HASHED_NONCE, EMAIL);
    use_google(&fixture.session, async {}).await.unwrap();
    assert!(fixture.is_signed_in().await);
}

/// The server has started a session by then.
#[tokio::test]
async fn a_cancelled_login_at_google_does_not_sign_in_later() {
    let fixture = Fixture::new().await;
    fixture.sign_in().await;
    let content = fixture.keyring.content();
    let count = fixture.server.requests().len();
    let server = &fixture.server;
    server.expect_google("id", "access", HASHED_NONCE, "other@example.com");
    server.fail(UserFault::Hold);
    let cancel = async {
        server.received(count + 1).await;
        fixture.session.cancel_sign_in().await;
    };
    let (result, ()) = tokio::join!(use_google(&fixture.session, async {}), cancel);
    assert_eq!(result.unwrap_err().code(), "cancelled");
    assert_eq!(server.session_count(), 2);

    // Another one does not have to wait for that, and is not mistaken for the cancelled one.
    let browser = async {
        server.release();
        until("the session has ended", || server.session_count() == 1).await;
        assert_eq!(fixture.keyring.content(), content);
        assert!(fixture.is_signed_in().await);
        server.expect_google("id", "access", HASHED_NONCE, EMAIL);
    };
    use_google(&fixture.session, browser).await.unwrap();
    assert_ne!(fixture.keyring.content(), content);
    fixture.check_token().await;
}

/// Otherwise somebody who has given up would be signed in a moment later.
#[tokio::test]
async fn a_cancelled_sign_in_with_a_code_does_not_sign_in_later() {
    for is_dropped in [false, true] {
        let fixture = Fixture::new().await;
        let (server, session) = (&fixture.server, &fixture.session);
        session.request_code(EMAIL, "en").await.unwrap();
        let code = SecretString::from(server.code(EMAIL).unwrap());
        let count = server.requests().len();
        server.fail(UserFault::Hold);
        let signing_in = session.sign_in_with_code(EMAIL, &code, "en");
        if is_dropped {
            tokio::select! {
                _ = signing_in => panic!("there is no answer yet"),
                () = server.received(count + 1) => {}
            }
        } else {
            let cancel = async {
                server.received(count + 1).await;
                session.cancel_sign_in().await;
            };
            let (result, ()) = tokio::join!(signing_in, cancel);
            assert_eq!(result.unwrap_err().code(), "cancelled");
        }
        assert_eq!(server.session_count(), 1);
        server.release();
        until("the session has ended", || server.session_count() == 0).await;
        assert!(!fixture.is_signed_in().await);
        assert_eq!(fixture.keyring.content(), None);
    }
}

#[tokio::test]
async fn a_login_at_google_cannot_be_cancelled_while_it_is_saved() {
    let fixture = Fixture::new().await;
    fixture
        .server
        .expect_google("id", "access", HASHED_NONCE, EMAIL);
    let started = Arc::new(Notify::new());
    let (go_on, paused) = mpsc::channel();
    *fixture.keyring.pause.lock().unwrap() = Some((Arc::clone(&started), paused));
    let cancel = async {
        started.notified().await;
        let mut cancelling = pin!(fixture.session.cancel_sign_in());
        tokio::select! {
            biased;
            () = &mut cancelling => panic!("it has not ended"),
            () = std::future::ready(()) => {}
        }
        go_on.send(()).unwrap();
        cancelling.await;
    };
    let (result, ()) = tokio::join!(use_google(&fixture.session, async {}), cancel);
    result.unwrap();
    assert!(fixture.is_signed_in().await);
    fixture.check_token().await;
}

#[tokio::test]
async fn the_server_is_only_asked_if_a_token_is_needed() {
    let fixture = Fixture::new().await;
    assert!(!fixture.is_signed_in().await);
    let token = fixture.session.access_token().await;
    assert!(matches!(token, Err(Error::SignedOut)));
    fixture.session.sign_out().await.unwrap();
    assert!(fixture.server.requests().is_empty());

    fixture.sign_in().await;
    let count = fixture.server.requests().len();
    let next = start(&fixture.server, &fixture.keyring);
    let email = EMAIL.to_owned();
    assert_eq!(next.status().await.unwrap(), Status::SignedIn { email });
    let token = next.access_token().await.unwrap();
    assert!(fixture.server.accepts(token.expose_secret()));
    assert_eq!(fixture.server.requests().len(), count);

    // Also if the session is old.
    let stale = Fixture::stale().await;
    let count = stale.server.requests().len();
    let next = start(&stale.server, &stale.keyring);
    let _changes = next.changes();
    next.status().await.unwrap();
    assert_eq!(stale.server.requests().len(), count);
}

#[tokio::test]
async fn simultaneous_callers_share_one_refresh() {
    let fixture = Fixture::stale().await;
    fixture.server.fail(UserFault::Hold);
    let count = fixture.server.requests().len();
    let callers: Vec<_> = (0..10)
        .map(|_| {
            let session = fixture.session.clone();
            tokio::spawn(async move { session.access_token().await.unwrap() })
        })
        .collect();
    fixture.server.received(count + 1).await;
    assert!(callers.iter().all(|caller| !caller.is_finished()));
    fixture.server.release();
    let mut tokens = Vec::new();
    for caller in callers {
        tokens.push(caller.await.unwrap().expose_secret().to_owned());
    }
    tokens.dedup();
    assert_eq!(tokens.len(), 1);
    assert!(fixture.server.accepts(&tokens[0]));
    assert_eq!(fixture.count(REFRESH), 1);
}

#[tokio::test]
async fn trouble_with_the_server_does_not_sign_out() {
    let fixture = Fixture::stale().await;
    let reply = |status, body: &str| UserFault::Reply(status, body.to_owned());
    let content = fixture.keyring.content();
    for (fault, expected) in [
        (UserFault::Lose, "sign_in_unreachable"),
        (
            reply(500, r#"{"code":"session_not_found"}"#),
            "sign_in_unreachable",
        ),
        (reply(503, "<html>"), "sign_in_unreachable"),
        (reply(408, ""), "sign_in_unreachable"),
        (
            reply(429, r#"{"code":"over_request_rate_limit"}"#),
            "sign_in_too_often",
        ),
        // The gateway, or something else on the way.
        (
            reply(401, r#"{"message":"Invalid API key"}"#),
            "sign_in_failed",
        ),
        (reply(403, "<html>"), "sign_in_failed"),
        (reply(302, ""), "sign_in_failed"),
        (reply(400, r#"{"code":"bad_json"}"#), "sign_in_failed"),
        (reply(200, "<html>"), "sign_in_failed"),
        (reply(200, "{}"), "sign_in_failed"),
        (
            reply(
                200,
                r#"{"access_token":"a","refresh_token":"","user":{"id":"1","email":"a@b.c"}}"#,
            ),
            "sign_in_failed",
        ),
    ] {
        fixture.server.fail(fault.clone());
        let error = fixture.session.access_token().await.unwrap_err();
        assert_eq!(error.code(), expected, "{fault:?}");
        assert!(fixture.is_signed_in().await, "{fault:?}");
        assert_eq!(fixture.keyring.content(), content, "{fault:?}");
    }
    fixture.check_token().await;
    assert_eq!(fixture.server.session_count(), 1);
}

#[tokio::test]
async fn without_a_network_the_user_stays_signed_in() {
    let Fixture {
        server,
        keyring,
        session,
    } = Fixture::stale().await;
    let address = server.url();
    drop(server);
    until("the server has ended", || {
        std::net::TcpListener::bind(address.trim_start_matches("http://")).is_ok()
    })
    .await;
    let error = session.access_token().await.unwrap_err();
    assert!(matches!(error, Error::Unreachable(_)), "{error}");
    assert!(!error.to_string().contains("127"), "{error}");
    assert!(matches!(
        session.status().await.unwrap(),
        Status::SignedIn { .. }
    ));
    // Signing out works all the same.
    session.sign_out().await.unwrap();
    assert_eq!(session.status().await.unwrap(), Status::SignedOut);
    assert!(keyring.content().is_none());
}

#[tokio::test]
async fn a_clear_refusal_signs_out() {
    for code in [
        "refresh_token_not_found",
        "refresh_token_already_used",
        "session_not_found",
        "session_expired",
        "user_banned",
        "user_not_found",
        "validation_failed",
    ] {
        let fixture = Fixture::stale().await;
        let mut changes = fixture.session.changes();
        changes.mark_unchanged();
        let reply = UserFault::Reply(400, format!(r#"{{"code":"{code}"}}"#));
        fixture.server.fail(reply);
        let result = fixture.session.access_token().await;
        assert!(matches!(result, Err(Error::SignedOut)), "{code}");
        assert!(!fixture.is_signed_in().await);
        assert!(fixture.keyring.content().is_none());
        assert!(changes.has_changed().unwrap());
        // It does not ask again.
        let count = fixture.server.requests().len();
        fixture.session.access_token().await.unwrap_err();
        assert_eq!(fixture.server.requests().len(), count);
    }

    let fixture = Fixture::stale().await;
    fixture.server.end_sessions();
    let result = fixture.session.access_token().await;
    assert!(matches!(result, Err(Error::SignedOut)));
}

#[tokio::test]
async fn a_refresh_works_after_answers_were_lost() {
    let fixture = Fixture::stale().await;
    for _ in 0..3 {
        // The server has replaced the token by then.
        fixture.server.fail(UserFault::Lose);
        let result = fixture.session.access_token().await;
        assert!(matches!(result, Err(Error::Unreachable(_))));
    }
    fixture.check_token().await;
    // With the token that was saved now.
    fixture.server.set_lifetime(60);
    let next = start(&fixture.server, &fixture.keyring);
    next.access_token().await.unwrap();
    assert_eq!(fixture.server.session_count(), 1);
}

#[tokio::test]
async fn a_token_that_cannot_be_saved_is_not_used() {
    let fixture = Fixture::stale().await;
    let content = fixture.keyring.content();
    fixture.keyring.refuse(true);
    for _ in 0..3 {
        let error = fixture.session.access_token().await.unwrap_err();
        assert_eq!(error.code(), "keyring_failed");
        assert_eq!(fixture.keyring.content(), content);
    }
    fixture.keyring.refuse(false);
    fixture.check_token().await;
    assert_eq!(fixture.server.session_count(), 1);

    // Neither is a new session, and nobody is signed out who was not signed out here.
    let fixture = Fixture::new().await;
    fixture.session.request_code(EMAIL, "en").await.unwrap();
    let code = fixture.server.code(EMAIL).unwrap().into();
    fixture.keyring.refuse(true);
    let result = fixture.session.sign_in_with_code(EMAIL, &code, "en").await;
    assert!(matches!(result, Err(Error::Secret(_))));
    assert!(!fixture.is_signed_in().await);
    fixture.keyring.refuse(false);
    fixture.sign_in().await;
    fixture.keyring.refuse(true);
    fixture.session.sign_out().await.unwrap_err();
    assert!(fixture.is_signed_in().await);
    fixture.check_token().await;
}

#[tokio::test]
async fn a_caller_that_stops_waiting_does_not_lose_the_new_token() {
    let fixture = Fixture::stale().await;
    let content = fixture.keyring.content();
    let count = fixture.server.requests().len();
    fixture.server.fail(UserFault::Hold);
    {
        let mut waiting = pin!(fixture.session.access_token());
        tokio::select! {
            _ = &mut waiting => panic!("the answer is held"),
            () = fixture.server.received(count + 1) => {}
        }
    }
    fixture.server.release();
    until("the new token is saved", || {
        fixture.keyring.content() != content
    })
    .await;
    fixture.check_token().await;
    assert_eq!(fixture.count(REFRESH), 1);
}

#[tokio::test]
async fn a_damaged_entry_counts_as_signed_out_until_the_next_sign_in() {
    let sealed = b"\0colimail sealed 1\0something".as_slice();
    for damage in [
        Some(b"".as_slice()),
        Some(b"{}"),
        Some(b"\xff"),
        Some(sealed),
        None,
    ] {
        let fixture = Fixture::new().await;
        fixture.sign_in().await;
        match damage {
            Some(content) => fixture.keyring.entries.set(USER_SESSION, content).unwrap(),
            None => fixture.keyring.is_malformed.store(true, Ordering::Relaxed),
        }
        let content = fixture.keyring.content();
        let count = fixture.server.requests().len();
        assert!(!fixture.is_signed_in().await);
        let token = fixture.session.access_token().await;
        assert!(matches!(token, Err(Error::SignedOut)));
        assert_eq!(fixture.server.requests().len(), count);
        // It can be what only the master password opens.
        assert_eq!(fixture.keyring.content(), content);

        fixture.sign_in().await;
        assert!(fixture.is_signed_in().await);
        fixture.check_token().await;
    }
}

#[tokio::test]
async fn signing_out_ends_the_session_on_the_server() {
    let fixture = Fixture::new().await;
    fixture.sign_in().await;
    let mut changes = fixture.session.changes();
    changes.mark_unchanged();
    let count = fixture.server.requests().len();
    fixture.session.sign_out().await.unwrap();
    assert!(!fixture.is_signed_in().await);
    assert!(fixture.keyring.content().is_none());
    assert!(changes.has_changed().unwrap());
    fixture.server.received(count + 1).await;
    assert_eq!(fixture.server.session_count(), 0);

    // The server only takes a valid token for it.
    let fixture = Fixture::stale().await;
    let count = fixture.server.requests().len();
    fixture.session.sign_out().await.unwrap();
    fixture.server.received(count + 2).await;
    assert_eq!(fixture.server.requests()[count..], [REFRESH, LOGOUT]);
    assert_eq!(fixture.server.session_count(), 0);
    assert!(fixture.keyring.content().is_none());
}

#[tokio::test]
async fn signing_in_again_ends_the_previous_session() {
    let fixture = Fixture::new().await;
    fixture.sign_in().await;
    fixture.sign_in().await;
    until("one session", || fixture.server.session_count() == 1).await;
    assert!(fixture.is_signed_in().await);
    fixture.check_token().await;
}

#[tokio::test]
async fn a_new_address_is_noticed() {
    let fixture = Fixture::stale().await;
    let mut changes = fixture.session.changes();
    changes.mark_unchanged();
    fixture.server.rename(EMAIL, "new@example.com");
    fixture.check_token().await;
    assert!(changes.has_changed().unwrap());
    let email = "new@example.com".to_owned();
    let status = fixture.session.status().await.unwrap();
    assert_eq!(status, Status::SignedIn { email });
}

#[tokio::test]
async fn a_user_can_be_deleted() {
    let fixture = Fixture::new().await;
    fixture.sign_in().await;
    // As with a clock that was set back. The client cannot know it before.
    fixture.server.expire_access_tokens();
    fixture.server.fail(UserFault::Reply(503, String::new()));
    let result = fixture.session.delete_user().await;
    assert!(matches!(result, Err(Error::Unavailable(503))));
    assert!(fixture.is_signed_in().await && fixture.server.has_user(EMAIL));

    let count = fixture.server.requests().len();
    fixture.session.delete_user().await.unwrap();
    let requests = fixture.server.requests();
    assert_eq!(requests[count..], [DELETE, REFRESH, DELETE]);
    assert!(!fixture.server.has_user(EMAIL));
    assert!(!fixture.is_signed_in().await);
    let result = fixture.session.delete_user().await;
    assert!(matches!(result, Err(Error::SignedOut)));
}

#[tokio::test]
async fn a_user_can_be_deleted_again_if_that_was_not_noticed() {
    let fixture = Fixture::new().await;
    fixture.sign_in().await;
    fixture.server.fail(UserFault::Lose);
    fixture.session.delete_user().await.unwrap_err();
    assert!(!fixture.server.has_user(EMAIL));
    assert!(fixture.is_signed_in().await);
    fixture.session.delete_user().await.unwrap();
    assert!(!fixture.is_signed_in().await);
}

#[tokio::test]
async fn signing_in_sets_the_language_of_later_messages() {
    let fixture = Fixture::new().await;
    let server = &fixture.server;
    server.add_user(EMAIL);
    let sign_in = async |language: &str| {
        server.pass_minute();
        fixture.session.request_code(EMAIL, language).await.unwrap();
        let code = server.code(EMAIL).unwrap().into();
        let session = &fixture.session;
        session.sign_in_with_code(EMAIL, &code, language).await
    };
    sign_in("zh").await.unwrap();
    until("it is Chinese", || {
        server.language(EMAIL).as_deref() == Some("zh")
    })
    .await;
    sign_in("en").await.unwrap();
    until("it is English", || {
        server.language(EMAIL).as_deref() == Some("en")
    })
    .await;
    assert_eq!(fixture.count(USER), 2);

    // It is not told what it knows.
    fixture.session.sign_out().await.unwrap();
    until("the session has ended", || server.session_count() == 0).await;
    sign_in("en").await.unwrap();
    fixture.session.sign_out().await.unwrap();
    until("the session has ended", || server.session_count() == 0).await;
    assert_eq!(fixture.count(USER), 2);

    // A failure has no consequences.
    server.pass_minute();
    fixture.session.request_code(EMAIL, "zh").await.unwrap();
    let code = server.code(EMAIL).unwrap().into();
    // The first one is for the code, and its answer may go on at once.
    server.fail(UserFault::Hold);
    server.release();
    server.fail(UserFault::Reply(503, String::new()));
    let session = &fixture.session;
    session.sign_in_with_code(EMAIL, &code, "zh").await.unwrap();
    until("it was told", || fixture.count(USER) == 3).await;
    assert!(fixture.is_signed_in().await);
    fixture.check_token().await;
}

#[test]
fn the_live_server_is_used_with_encryption() {
    assert!(Server::live().url().starts_with("https://"));
}
