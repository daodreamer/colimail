//! Who is signed in to Colimail itself. Nothing that has to do with mail depends on this.
//!
//! The server is only asked if the user signs in or out, or if somebody needs a token. Tokens stay
//! in Rust: the interface gets a [`Status`]. What a user may do is decided by the servers that
//! the token is for, and never here.

mod attempts;
mod error;
mod server;

use std::{
    panic::resume_unwind,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mail_store::{SecretError, SecretStore, USER_SESSION};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex, watch},
    task::{JoinError, spawn_blocking},
};
use tracing::{info, warn};
use ts_rs::TS;
use zeroize::Zeroizing;

use attempts::Attempts;
pub use error::{Error, Result};
pub use server::Server;
use server::SignedIn;

/// Tokens are replaced this long before they expire, so that there is time to use them.
const EXPIRY_MARGIN: Duration = Duration::from_secs(5 * 60);
/// The server refuses longer addresses.
const LONGEST_ADDRESS: usize = 255;

/// What the interface may know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(rename = "UserSessionStatus")]
pub enum Status {
    SignedOut,
    SignedIn { email: String },
}

/// What a login at Google has returned.
pub struct GoogleLogin {
    pub id_token: SecretString,
    pub access_token: SecretString,
    /// Google got its SHA-256 as lowercase hexadecimal digits.
    pub nonce: SecretString,
}

/// The form in which the session is kept in the secret store.
#[derive(Deserialize, Serialize)]
struct Session {
    access_token: Zeroizing<String>,
    /// Each can be used once. The server also takes the one before the current one, for clients
    /// that did not get or save its answer. With an older one, it ends the session.
    refresh_token: Zeroizing<String>,
    /// Unix seconds.
    expires_at: i64,
    user_id: String,
    email: String,
}

impl Session {
    fn is_fresh(&self) -> bool {
        self.expires_at > unix_seconds(SystemTime::now() + EXPIRY_MARGIN)
    }
}

/// The user who is signed in, if there is one. Clones share their state.
#[derive(Clone)]
pub struct UserSession(Arc<Inner>);

struct Inner {
    server: Server,
    secrets: Arc<dyn SecretStore>,
    /// Held while the session changes, so that a refresh token is never used twice.
    turn: Mutex<()>,
    attempts: Attempts,
    changes: watch::Sender<()>,
}

impl UserSession {
    /// Neither reads the session nor asks the server.
    pub fn new(server: Server, secrets: Arc<dyn SecretStore>) -> Self {
        Self(Arc::new(Inner {
            server,
            secrets,
            turn: Mutex::default(),
            attempts: Attempts::default(),
            changes: watch::Sender::default(),
        }))
    }

    /// Does not ask the server, which may have ended the session meanwhile.
    pub async fn status(&self) -> Result<Status> {
        Ok(match self.0.load().await? {
            Some(Session { email, .. }) => Status::SignedIn { email },
            None => Status::SignedOut,
        })
    }

    /// Reports when the status may have changed.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.0.changes.subscribe()
    }

    /// Returns a token that is valid for some minutes, for servers that know the users. If there is
    /// none, [`Error::SignedOut`]. After every other error, the user stays signed in.
    pub async fn access_token(&self) -> Result<SecretString> {
        self.token(None).await
    }

    /// Sends a code to the address. Whoever has no account yet gets one with it. `language` is a tag
    /// such as `en`, for the message to a new user. Others get it in the language of their last sign-in.
    pub async fn request_code(&self, email: &str, language: &str) -> Result<()> {
        self.0
            .server
            .send_code(check_address(email)?, language)
            .await
    }

    /// Signs in with the code that was sent to the address. Fails with [`Error::AlreadyRunning`] instead
    /// if there is another sign-in. Dropping the future cancels it. `language` is for later messages.
    pub async fn sign_in_with_code(
        &self,
        email: &str,
        code: &SecretString,
        language: &str,
    ) -> Result<()> {
        let email = check_address(email)?.to_owned();
        let code = code.expose_secret().split_whitespace();
        let code = Zeroizing::new(code.collect::<String>());
        if code.is_empty() {
            return Err(Error::CodeRejected);
        }
        let inner = Arc::clone(&self.0);
        let check = async move { inner.server.check_code(&email, &code).await };
        self.sign_in(async { Ok(check) }, language).await
    }

    /// Signs in with what `login` returns, which waits for the user to log in at Google. Everything else
    /// is as in [`UserSession::sign_in_with_code`].
    pub async fn sign_in_with_google<E: From<Error>>(
        &self,
        login: impl Future<Output = std::result::Result<GoogleLogin, E>>,
        language: &str,
    ) -> std::result::Result<(), E> {
        let inner = Arc::clone(&self.0);
        let check = async {
            let login = login.await?;
            Ok(async move { inner.server.check_google(&login).await })
        };
        self.sign_in(check, language).await
    }

    /// `prepare` returns the request that starts the session.
    async fn sign_in<E: From<Error>, F>(
        &self,
        prepare: impl Future<Output = std::result::Result<F, E>>,
        language: &str,
    ) -> std::result::Result<(), E>
    where
        F: Future<Output = Result<SignedIn>> + Send + 'static,
    {
        let attempt = self.0.attempts.start()?;
        let number = attempt.number;
        let inner = Arc::clone(&self.0);
        let language = language.to_owned();
        let work = async {
            let check = prepare.await?;
            // Goes on after a cancellation, because the server may have started a session that has to
            // be ended.
            let signed_in = detached(async move {
                let signed_in = check.await?;
                inner.sign_in(signed_in, language, number).await
            });
            Ok(signed_in.await?)
        };
        tokio::select! {
            biased;
            () = attempt.cancelled() => Err(Error::Cancelled.into()),
            result = work => result,
        }
    }

    /// Ends the sign-in that is under way, which then fails with [`Error::Cancelled`]. Another one can
    /// start as soon as this returns. Changes nothing if the session is already being saved.
    pub async fn cancel_sign_in(&self) {
        self.0.attempts.cancel().await;
    }

    /// Forgets the session, and then tells the server without waiting for it.
    pub async fn sign_out(&self) -> Result<()> {
        let inner = Arc::clone(&self.0);
        detached(async move {
            let _turn = inner.turn.lock().await;
            let session = inner.load().await?;
            inner.forget().await?;
            info!("the user signed out");
            inner.end(session);
            Ok(())
        })
        .await
    }

    /// Deletes the user with everything that the server knows. If only forgetting the session fails
    /// afterwards, it can be done again.
    pub async fn delete_user(&self) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let mut token = self.token(None).await?;
        if !inner.server.delete_user(token.expose_secret()).await? {
            // It can be invalid early, for example if the clock of this computer was changed.
            token = self.token(Some(token)).await?;
            if !inner.server.delete_user(token.expose_secret()).await? {
                return Err(Error::Refused("bad_jwt"));
            }
        }
        detached(async move {
            let _turn = inner.turn.lock().await;
            inner.forget().await?;
            info!("the user was deleted");
            Ok(())
        })
        .await
    }

    /// `refused` is a token that a server did not accept. It is replaced even if it should still be
    /// valid.
    async fn token(&self, refused: Option<SecretString>) -> Result<SecretString> {
        // A caller that stops waiting must not keep a new refresh token from being saved.
        let inner = Arc::clone(&self.0);
        detached(async move { inner.token(refused).await }).await
    }
}

impl Inner {
    /// `number` is that of the attempt, which may have been cancelled meanwhile.
    async fn sign_in(
        self: &Arc<Self>,
        signed_in: SignedIn,
        language: String,
        number: u64,
    ) -> Result<()> {
        let SignedIn {
            session,
            language: known,
        } = signed_in;
        let _turn = self.turn.lock().await;
        let previous = self.load().await?;
        if !self.attempts.may_save(number) {
            self.end(Some(session));
            return Err(Error::Cancelled);
        }
        let access = conceal(&session.access_token);
        self.save(session).await?;
        self.changes.send_replace(());
        info!("the user signed in");
        self.end(previous);
        if known.as_ref() != Some(&language) {
            self.tell_language(access, language);
        }
        Ok(())
    }

    /// Nobody waits for it or has to know if it fails: the next sign-in tries it again.
    fn tell_language(self: &Arc<Self>, access: SecretString, language: String) {
        let inner = Arc::clone(self);
        tokio::spawn(async move {
            let told = inner.server.set_language(access.expose_secret(), &language);
            if let Err(error) = told.await {
                warn!(%error, "the server was not told the language of the user");
            }
        });
    }

    async fn token(&self, refused: Option<SecretString>) -> Result<SecretString> {
        let _turn = self.turn.lock().await;
        let session = self.load().await?.ok_or(Error::SignedOut)?;
        let is_refused =
            refused.is_some_and(|token| token.expose_secret() == session.access_token.as_str());
        if session.is_fresh() && !is_refused {
            return Ok(conceal(&session.access_token));
        }
        match self.server.refresh(&session.refresh_token).await {
            Ok(new) => {
                let access = conceal(&new.access_token);
                let is_renamed = new.email != session.email;
                self.save(new).await?;
                info!("the session was refreshed");
                if is_renamed {
                    self.changes.send_replace(());
                }
                Ok(access)
            }
            Err(Error::SignedOut) => {
                warn!("the server has ended the session");
                if let Err(error) = self.forget().await {
                    // The next time, the server says the same.
                    warn!(%error, "cannot forget the session");
                }
                Err(Error::SignedOut)
            }
            Err(error) => {
                warn!(%error, "cannot refresh the session");
                Err(error)
            }
        }
    }

    /// Tells the server that a session is not needed anymore. Nobody has to know if that fails: the
    /// tokens are gone.
    fn end(self: &Arc<Self>, session: Option<Session>) {
        let Some(session) = session else {
            return;
        };
        let inner = Arc::clone(self);
        tokio::spawn(async move {
            let ended = async {
                let session = if session.is_fresh() {
                    session
                } else {
                    // The server only accepts a valid token.
                    inner.server.refresh(&session.refresh_token).await?
                };
                inner.server.end(&session.access_token).await
            };
            match ended.await {
                Ok(()) | Err(Error::SignedOut) => {}
                Err(error) => warn!(%error, "the server was not told that a session has ended"),
            }
        });
    }

    async fn forget(&self) -> Result<()> {
        self.secret(|secrets| secrets.delete(USER_SESSION)).await?;
        self.changes.send_replace(());
        Ok(())
    }

    /// Returns `None` if there is no session or it cannot be read. Such an entry is left alone: the
    /// next sign-in replaces it.
    async fn load(&self) -> Result<Option<Session>> {
        let session = match self.secret(|secrets| secrets.get(USER_SESSION)).await {
            Ok(None) => return Ok(None),
            Ok(Some(secret)) => serde_json::from_slice(secret.expose()).ok(),
            Err(Error::Secret(SecretError::Malformed)) => None,
            Err(error) => return Err(error),
        };
        if session.is_none() {
            warn!("the saved session is unusable");
        }
        Ok(session)
    }

    async fn save(&self, session: Session) -> Result<()> {
        let value = serde_json::to_vec(&session).expect("plain strings and numbers serialize");
        let value = Zeroizing::new(value);
        self.secret(move |secrets| secrets.set(USER_SESSION, &value))
            .await
    }

    /// The keyring can block until the user unlocks it.
    async fn secret<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn SecretStore) -> std::result::Result<T, SecretError> + Send + 'static,
    ) -> Result<T> {
        let secrets = Arc::clone(&self.secrets);
        Ok(join(spawn_blocking(move || work(&*secrets)).await)??)
    }
}

/// Runs a future to its end even if the caller stops waiting.
async fn detached<T: Send + 'static>(
    future: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    join(tokio::spawn(future).await)?
}

fn join<T>(result: std::result::Result<T, JoinError>) -> Result<T> {
    result.map_err(|error| match error.try_into_panic() {
        Ok(panic) => resume_unwind(panic),
        Err(_) => Error::ShuttingDown,
    })
}

/// Returns the address without surrounding spaces. The server checks it more closely.
fn check_address(email: &str) -> Result<&str> {
    let email = email.trim();
    let is_address = email
        .rsplit_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());
    let is_unusual = |c: char| c.is_whitespace() || c.is_control();
    if !is_address || email.len() > LONGEST_ADDRESS || email.contains(is_unusual) {
        return Err(Error::InvalidAddress);
    }
    Ok(email)
}

fn conceal(text: &str) -> SecretString {
    SecretString::from(text.to_owned())
}

fn unix_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}
