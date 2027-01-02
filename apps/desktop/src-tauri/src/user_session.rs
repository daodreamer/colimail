//! Lets the interface sign the user in to Colimail itself. Tokens are for Rust only: no command may
//! return one.

use std::{env, sync::Arc};

use mail_engine::{Accounts, Vault, api::ApiError, edition::Edition, secrecy::SecretString};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
use tracing::info;
use user_session::{GoogleLogin, Server, Status, UserSession};

use crate::{Answer, come_back, language, open_browser};

/// Tells the pages that somebody has signed in or out.
const CHANGED_EVENT: &str = "user-session";
/// The address of a server for tests, and its key. Only for development builds.
const SERVER: &str = "COLIMAIL_USER_SERVER";
const SERVER_KEY: &str = "COLIMAIL_USER_SERVER_KEY";

fn server(edition: Edition, variable: impl Fn(&str) -> Option<String>) -> Server {
    match variable(SERVER) {
        Some(url) if edition == Edition::Development => {
            Server::new(&url, &variable(SERVER_KEY).unwrap_or_default())
        }
        _ => Server::live(),
    }
}

/// Makes the session available. This neither reads it nor asks the server.
pub fn start(app: &AppHandle, vault: Arc<Vault>, accounts: Accounts) {
    let edition = Edition::of_identifier(&app.config().identifier);
    let server = server(edition, |name| env::var(name).ok());
    provide(app, UserSession::new(server, vault), accounts);
}

/// The login at Google is where those for mail are, because only one of them can run.
struct Google(Accounts);

fn provide<R: Runtime>(app: &AppHandle<R>, session: UserSession, accounts: Accounts) {
    let mut changes = session.changes();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            // Only fails if no window is left, and then nobody needs it.
            let _ = handle.emit(CHANGED_EVENT, ());
        }
    });
    app.manage(Google(accounts));
    app.manage(session);
}

/// There is none while the data is locked or cannot be opened.
fn session<R: Runtime>(app: &AppHandle<R>) -> Answer<UserSession> {
    let session = app.try_state::<UserSession>();
    let session = session.ok_or_else(|| api_error("locked"))?;
    Ok(session.inner().clone())
}

fn api_error(code: &str) -> ApiError {
    ApiError {
        code: code.to_owned(),
        server_text: None,
        provider: None,
    }
}

/// Like the conversion of the errors of the engine.
fn refuse(error: user_session::Error) -> ApiError {
    info!(code = error.code(), %error, "the interface got an error");
    api_error(error.code())
}

#[tauri::command]
pub async fn query_user_session<R: Runtime>(app: AppHandle<R>) -> Answer<Status> {
    session(&app)?.status().await.map_err(refuse)
}

/// Waits for the server.
#[tauri::command]
pub async fn action_request_code<R: Runtime>(app: AppHandle<R>, email: String) -> Answer<()> {
    let language = language::current(&app).tag();
    let sent = session(&app)?.request_code(&email, language).await;
    sent.map_err(refuse)
}

/// Waits for the server.
#[tauri::command]
pub async fn action_sign_in_with_code<R: Runtime>(
    app: AppHandle<R>,
    email: String,
    code: SecretString,
) -> Answer<()> {
    let language = language::current(&app).tag();
    let session = session(&app)?;
    let signed_in = session.sign_in_with_code(&email, &code, language);
    signed_in.await.map_err(refuse)
}

/// Opens the browser and waits until the user has logged in there.
#[tauri::command]
pub async fn action_sign_in_with_google<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
) -> Answer<()> {
    // Tauri copies the whole future several times on the stack of the main thread, which is small on
    // Windows, and this one is large.
    let result = Box::pin(sign_in_with_google(&app, open_browser)).await;
    if !matches!(&result, Err(error) if error.code == "cancelled") {
        come_back(&window);
    }
    result
}

/// Returns when the user can start again. Changes nothing if the sign-in is as good as done.
#[tauri::command]
pub async fn action_cancel_sign_in<R: Runtime>(app: AppHandle<R>) -> Answer<()> {
    session(&app)?.cancel_sign_in().await;
    Ok(())
}

/// Lets the two kinds of errors be one.
struct Refusal(ApiError);

impl From<user_session::Error> for Refusal {
    fn from(error: user_session::Error) -> Self {
        Self(refuse(error))
    }
}

impl From<mail_engine::Error> for Refusal {
    fn from(error: mail_engine::Error) -> Self {
        Self(error.into())
    }
}

/// `open` has to open the address it gets, which must not be logged.
async fn sign_in_with_google<R: Runtime>(
    app: &AppHandle<R>,
    open: impl AsyncFnOnce(String) -> mail_engine::Result<()>,
) -> Answer<()> {
    let session = session(app)?;
    let language = language::current(app).tag();
    let accounts = app.state::<Google>().0.clone();
    let login = async {
        let login = accounts.start_identity_login().await?;
        open(login.url().to_owned()).await?;
        let proof = login.finish().await?;
        Ok::<_, Refusal>(GoogleLogin {
            id_token: proof.id_token,
            access_token: proof.access_token,
            nonce: proof.nonce,
        })
    };
    let signed_in = session.sign_in_with_google(login, language).await;
    signed_in.map_err(|Refusal(error)| error)
}

#[tauri::command]
pub async fn action_sign_out<R: Runtime>(app: AppHandle<R>) -> Answer<()> {
    session(&app)?.sign_out().await.map_err(refuse)
}

/// Waits for the server. Only call this after the user has agreed.
#[tauri::command]
pub async fn action_delete_user<R: Runtime>(app: AppHandle<R>) -> Answer<()> {
    session(&app)?.delete_user().await.map_err(refuse)
}

#[cfg(test)]
mod tests {
    use std::{fs, net::TcpListener, path::Path, sync::mpsc, time::Duration};

    use mail_engine::{
        MemorySecretStore, OAuthClients, Provider, SecretStore, Store, secrecy::ExposeSecret,
    };
    use mail_proto::oauth::{OAuthClient, OAuthServer};
    use mail_test_server::{FakeOAuth, FakeSupabase, UserFault, give_up};
    use tauri::{
        Listener,
        test::{MockRuntime, mock_builder, mock_context, noop_assets},
    };
    use tempfile::TempDir;

    use super::*;

    const EMAIL: &str = "user@example.com";
    /// Only how long a test that fails can take.
    const PATIENCE: Duration = Duration::from_secs(60);

    /// Accounts that can log in at Google and Microsoft, which both are `google`.
    fn accounts(dir: &TempDir, google: &FakeOAuth, port: u16) -> Accounts {
        let client = |server: OAuthServer| {
            let server = OAuthServer {
                auth_url: format!("{}/authorize", google.url()),
                token_url: format!("{}/token", google.url()),
                ..server
            };
            Some(OAuthClient::new(server, "client-id".to_owned(), None, port).unwrap())
        };
        let clients = OAuthClients {
            google: client(OAuthServer::google()),
            microsoft: client(OAuthServer::microsoft()),
            google_identity: client(OAuthServer::google_identity()),
            ..OAuthClients::default()
        };
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Store::open(dir.path(), &*secrets).unwrap();
        Accounts::new(Arc::new(store), secrets, clients)
    }

    /// An application whose servers for signing in run in the test.
    struct Fixture {
        app: tauri::App<MockRuntime>,
        google: FakeOAuth,
        users: FakeSupabase,
        secrets: Arc<MemorySecretStore>,
        accounts: Accounts,
        port: u16,
        _dir: TempDir,
    }

    impl Fixture {
        async fn new() -> Self {
            let google = FakeOAuth::start().await;
            let users = FakeSupabase::start().await;
            users.trust_google(&google);
            let dir = TempDir::new().unwrap();
            // One port for all logins, as in the application.
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            let accounts = accounts(&dir, &google, port);
            let app = application();
            app.manage(language::CurrentLanguage::read(Path::new("missing")));
            let secrets = Arc::new(MemorySecretStore::default());
            let address = Server::new(&users.url(), FakeSupabase::KEY);
            let session = UserSession::new(address, Arc::clone(&secrets) as _);
            provide(app.handle(), session, accounts.clone());
            Self {
                app,
                google,
                users,
                secrets,
                accounts,
                port,
                _dir: dir,
            }
        }

        async fn sign_in(
            &self,
            open: impl AsyncFnOnce(String) -> mail_engine::Result<()>,
        ) -> Answer<()> {
            let signing_in = sign_in_with_google(self.app.handle(), open);
            let result = tokio::time::timeout(PATIENCE, signing_in).await;
            result.expect("it takes too long")
        }

        /// With a user who agrees.
        async fn approve(&self) -> Answer<()> {
            let browser = self.google.clone();
            self.sign_in(async move |url| {
                tokio::spawn(async move { browser.approve(&url).await });
                Ok(())
            })
            .await
        }

        /// Nothing is left of a sign-in that failed, and it can be tried again at once.
        async fn recovers(&self) {
            let status = query_user_session(self.app.handle().clone()).await;
            assert_eq!(status.unwrap(), Status::SignedOut);
            assert!(
                self.secrets
                    .get(mail_store::USER_SESSION)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(self.users.session_count(), 0);

            self.approve().await.unwrap();
            let status = query_user_session(self.app.handle().clone()).await;
            let email = EMAIL.to_owned();
            assert_eq!(status.unwrap(), Status::SignedIn { email });
            assert_eq!(self.users.session_count(), 1);
        }
    }

    fn code(result: Answer<()>) -> String {
        result.unwrap_err().code
    }

    /// The future of a command, which is not called.
    fn size<A, B, F>(_: impl FnOnce(A, B) -> F) -> usize {
        size_of::<F>()
    }

    #[test]
    fn signing_in_fits_on_the_stack_of_the_main_thread() {
        let google = size(action_sign_in_with_google::<MockRuntime>);
        let code = size(|app: AppHandle<MockRuntime>, email| {
            action_sign_in_with_code(app, email, SecretString::from(""))
        });
        assert!(google.max(code) < 8 * 1024, "{google} and {code}");
    }

    #[tokio::test]
    async fn google_signs_in_with_two_scopes_and_keeps_no_token_of_it() {
        for withholds_refresh in [false, true] {
            let fixture = Fixture::new().await;
            fixture.google.state().withholds_refresh = withholds_refresh;
            fixture.recovers().await;

            let state = fixture.google.state();
            let [login] = &state.logins[..] else {
                panic!("{:?}", state.logins);
            };
            let scopes = "openid https://www.googleapis.com/auth/userinfo.email";
            assert_eq!(login["scope"], scopes);
            assert_eq!(login["prompt"], "select_account");
            assert!(!login.contains_key("access_type"));
            let entry = fixture.secrets.get(mail_store::USER_SESSION).unwrap();
            let entry = String::from_utf8_lossy(entry.unwrap().expose()).into_owned();
            assert!(state.secrets.len() >= 6);
            for secret in &state.secrets {
                assert!(!entry.contains(secret), "{secret} was saved");
            }
        }
        // Nobody has added an account with it.
        let fixture = Fixture::new().await;
        fixture.approve().await.unwrap();
        assert!(fixture.accounts.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refusal_at_google_or_a_missing_browser_is_named() {
        let fixture = Fixture::new().await;
        let browser = fixture.google.clone();
        let refused = fixture.sign_in(async move |url| {
            tokio::spawn(async move { browser.refuse(&url).await });
            Ok(())
        });
        assert_eq!(code(refused.await), "oauth_denied");

        let error = || mail_engine::Error::Browser(std::io::Error::other("none"));
        let failed = fixture.sign_in(async |_| Err(error()));
        assert_eq!(code(failed.await), "browser_failed");

        fixture.google.state().failure = Some((503, String::new()));
        assert_eq!(code(fixture.approve().await), "oauth_unreachable");
        fixture.google.state().failure = None;
        fixture.recovers().await;
    }

    #[tokio::test]
    async fn a_sign_in_that_nobody_finishes_times_out() {
        let fixture = Fixture::new().await;
        let opened = tokio::sync::Notify::new();
        let open = async |_| {
            opened.notify_one();
            Ok(())
        };
        // Without the limit for tests, which the clock would reach first.
        let signing_in = sign_in_with_google(fixture.app.handle(), open);
        let result = give_up(opened.notified(), signing_in).await;
        assert_eq!(code(result), "oauth_timed_out");
        fixture.recovers().await;
    }

    #[tokio::test]
    async fn a_cancelled_sign_in_frees_the_port() {
        let fixture = Fixture::new().await;
        let open = async |_| {
            let app = fixture.app.handle().clone();
            tokio::spawn(action_cancel_sign_in(app));
            Ok(())
        };
        assert_eq!(code(fixture.sign_in(open).await), "cancelled");
        fixture.recovers().await;
    }

    #[tokio::test]
    async fn another_program_on_the_port_is_named() {
        let fixture = Fixture::new().await;
        let listener = TcpListener::bind(("127.0.0.1", fixture.port)).unwrap();
        assert_eq!(code(fixture.approve().await), "oauth_port_in_use");
        drop(listener);
        fixture.recovers().await;
    }

    #[tokio::test]
    async fn only_one_login_at_a_time_waits_for_the_browser() {
        let fixture = Fixture::new().await;
        for provider in [Provider::Gmail, Provider::Outlook] {
            let login = fixture.accounts.start_login(provider, None).await.unwrap();
            assert_eq!(code(fixture.approve().await), "mail_sign_in_running");
            drop(login);
        }

        // The first one goes on.
        let open = async |url: String| {
            for provider in [Provider::Gmail, Provider::Outlook] {
                let Err(error) = fixture.accounts.start_login(provider, None).await else {
                    panic!("both wait for the browser");
                };
                assert_eq!(error.code(), "user_sign_in_running");
            }
            let second = Box::pin(fixture.approve()).await;
            assert_eq!(code(second), "user_sign_in_running");
            let browser = fixture.google.clone();
            tokio::spawn(async move { browser.approve(&url).await });
            Ok(())
        };
        fixture.sign_in(open).await.unwrap();
        for provider in [Provider::Gmail, Provider::Outlook] {
            fixture.accounts.start_login(provider, None).await.unwrap();
        }
        action_sign_out(fixture.app.handle().clone()).await.unwrap();
        while fixture.users.session_count() > 0 {
            tokio::task::yield_now().await;
        }
        fixture.recovers().await;
    }

    #[tokio::test]
    async fn answers_to_other_logins_sign_nobody_in() {
        let fixture = Fixture::new().await;
        // A callback with a wrong state is ignored, and the right one still counts.
        let browser = fixture.google.clone();
        let open = async move |url: String| {
            tokio::spawn(async move {
                let target = url::Url::parse(&url).unwrap();
                let mut query: std::collections::HashMap<_, _> =
                    target.query_pairs().into_owned().collect();
                query.insert("state".to_owned(), "wrong".to_owned());
                for answer in [("code", "stolen"), ("error", "access_denied")] {
                    let page = browser.redirect(&query, &[answer]).await;
                    assert!(page.starts_with("HTTP/1.1 404"), "{page}");
                }
                browser.refuse(&url).await;
            });
            Ok(())
        };
        assert_eq!(code(fixture.sign_in(open).await), "oauth_denied");
        assert!(fixture.users.requests().is_empty());

        // An ID token from another login does not even get to the other server.
        fixture.google.state().nonce = Some("another".to_owned());
        assert_eq!(code(fixture.approve().await), "oauth_failed");
        assert!(fixture.users.requests().is_empty());
        fixture.google.state().nonce = None;
        fixture.recovers().await;
    }

    #[tokio::test]
    async fn a_refusal_of_the_user_server_signs_nobody_in() {
        let fixture = Fixture::new().await;
        let audience = r#"{"error":"invalid request",
            "error_description":"Unacceptable audience in id_token: [id]"}"#;
        for (fault, expected) in [
            (UserFault::Reply(400, audience.to_owned()), "sign_in_failed"),
            (UserFault::Reply(503, String::new()), "sign_in_unreachable"),
        ] {
            fixture.users.fail(fault);
            assert_eq!(code(fixture.approve().await), expected);
        }
        fixture.recovers().await;
    }

    fn application() -> tauri::App<MockRuntime> {
        mock_builder().build(mock_context(noop_assets())).unwrap()
    }

    #[tokio::test]
    async fn the_interface_learns_who_is_signed_in_and_nothing_else() {
        let app = application();
        let app = app.handle();
        let locked = query_user_session(app.clone()).await.unwrap_err();
        assert_eq!(locked.code, "locked");

        let google = sign_in_with_google(app, async |_| Ok(())).await;
        assert_eq!(google.unwrap_err().code, "locked");
        let google = action_cancel_sign_in(app.clone()).await;
        assert_eq!(google.unwrap_err().code, "locked");

        let server = FakeSupabase::start().await;
        let address = Server::new(&server.url(), FakeSupabase::KEY);
        let session = UserSession::new(address, Arc::new(MemorySecretStore::default()));
        let dir = TempDir::new().unwrap();
        let accounts = accounts(&dir, &FakeOAuth::start().await, 0);
        app.manage(language::CurrentLanguage::read(Path::new("missing")));
        provide(app, session.clone(), accounts);
        let (sender, events) = mpsc::channel();
        app.listen_any(CHANGED_EVENT, move |event| {
            sender.send(event.payload().to_owned()).unwrap();
        });
        // Blocks a thread, so that the runtime of the server goes on.
        let events = Arc::new(std::sync::Mutex::new(events));
        let event = async || {
            let events = Arc::clone(&events);
            let next = tokio::task::spawn_blocking(move || events.lock().unwrap().recv());
            next.await.unwrap().unwrap()
        };

        let status = query_user_session(app.clone()).await.unwrap();
        assert_eq!(status, Status::SignedOut);
        assert!(server.requests().is_empty());

        let email = "user@example.com".to_owned();
        let requested = action_request_code(app.clone(), email.clone()).await;
        requested.unwrap();
        assert!(["en", "zh"].contains(&&*server.language(&email).unwrap()));
        let code = || server.code(&email).unwrap_or_default();
        let wrong = action_sign_in_with_code(app.clone(), email.clone(), "1".into()).await;
        assert_eq!(wrong.unwrap_err().code, "sign_in_code_rejected");
        let signed_in = action_sign_in_with_code(app.clone(), email.clone(), code().into());
        signed_in.await.unwrap();
        assert_eq!(event().await, "null");
        let status = query_user_session(app.clone()).await.unwrap();
        let shown = serde_json::to_value(&status).unwrap();
        let expected = serde_json::json!({"state": "signed_in", "email": email});
        assert_eq!(shown, expected);
        let token = session.access_token().await.unwrap();
        assert!(server.accepts(token.expose_secret()));

        action_sign_out(app.clone()).await.unwrap();
        assert_eq!(event().await, "null");
        let status = query_user_session(app.clone()).await.unwrap();
        assert_eq!(status, Status::SignedOut);
    }

    #[test]
    fn no_command_handles_tokens() {
        let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut count = 0;
        for entry in fs::read_dir(sources).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
            let commands = text.split("\n#[tauri::command]\n").skip(1);
            for command in commands.map(|rest| rest.split("\n}\n").next().unwrap()) {
                count += 1;
                for forbidden in ["access_token", "expose_secret"] {
                    assert!(!command.contains(forbidden), "{path:?}: {command}");
                }
            }
        }
        assert!(count > 100, "{count}");
    }

    #[test]
    fn only_development_builds_use_another_server() {
        let set = |name: &str| {
            let value = match name {
                SERVER => "http://127.0.0.1:1/",
                _ => "key",
            };
            Some(value.to_owned())
        };
        let live = Server::live();
        let of = |edition| server(edition, set);
        assert_eq!(of(Edition::Development).url(), "http://127.0.0.1:1");
        assert_eq!(of(Edition::Release).url(), live.url());
        assert_eq!(server(Edition::Development, |_| None).url(), live.url());
    }
}
