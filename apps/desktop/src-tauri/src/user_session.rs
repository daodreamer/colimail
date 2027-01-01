//! Lets the interface sign the user in to Colimail itself. Tokens are for Rust only: no command may
//! return one.

use std::{env, sync::Arc};

use mail_engine::{Vault, api::ApiError, edition::Edition, secrecy::SecretString};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tracing::info;
use user_session::{Server, Status, UserSession};

use crate::{Answer, language};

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
pub fn start(app: &AppHandle, vault: Arc<Vault>) {
    let edition = Edition::of_identifier(&app.config().identifier);
    let server = server(edition, |name| env::var(name).ok());
    provide(app, UserSession::new(server, vault));
}

fn provide<R: Runtime>(app: &AppHandle<R>, session: UserSession) {
    let mut changes = session.changes();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            // Only fails if no window is left, and then nobody needs it.
            let _ = handle.emit(CHANGED_EVENT, ());
        }
    });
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
    use std::{fs, path::Path, sync::mpsc};

    use mail_engine::{MemorySecretStore, secrecy::ExposeSecret};
    use mail_test_server::FakeSupabase;
    use tauri::{
        Listener,
        test::{MockRuntime, mock_builder, mock_context, noop_assets},
    };

    use super::*;

    fn application() -> tauri::App<MockRuntime> {
        mock_builder().build(mock_context(noop_assets())).unwrap()
    }

    #[tokio::test]
    async fn the_interface_learns_who_is_signed_in_and_nothing_else() {
        let app = application();
        let app = app.handle();
        let locked = query_user_session(app.clone()).await.unwrap_err();
        assert_eq!(locked.code, "locked");

        let server = FakeSupabase::start().await;
        let address = Server::new(&server.url(), FakeSupabase::KEY);
        let session = UserSession::new(address, Arc::new(MemorySecretStore::default()));
        app.manage(language::CurrentLanguage::read(Path::new("missing")));
        provide(app, session.clone());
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
