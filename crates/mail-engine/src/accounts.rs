//! Adding, listing and removing accounts, and the credentials to connect with.

use std::{
    collections::HashMap,
    panic::resume_unwind,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mail_proto::{
    ErrorKind,
    imap::{Connection, Connector, ImapError, Login, ServerAddress, TlsMode as ImapTls},
    oauth::{IdentityProof, PendingIdentityLogin, PendingLogin, Tokens},
    smtp::{SmtpConnector, SmtpError, SmtpSession},
};
use mail_store::{
    SecretError, SecretStore, Store,
    accounts::{self, Account, AccountState, AuthKind, NewAccount, Provider, Server, TlsMode},
    folders,
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, watch};
use tracing::{info, warn};
use zeroize::Zeroizing;

use crate::{
    Error, OAuthClients, Result,
    servers::{check_password_server, preset, requires_oauth},
};

/// Tokens are replaced this long before they expire, so that they last for a whole login.
const EXPIRY_MARGIN: Duration = Duration::from_secs(5 * 60);

/// What to log in with. The user name is [`Account::login_name`].
#[derive(Debug)]
pub enum Credentials {
    Password(SecretString),
    /// An OAuth access token, for XOAUTH2.
    AccessToken(SecretString),
}

/// The settings of an account that logs in with a password. They can only be created for servers
/// that allow passwords.
#[derive(Debug)]
pub struct PasswordAccount(NewAccount);

impl PasswordAccount {
    pub fn new(
        provider: Provider,
        email: &str,
        login_name: Option<&str>,
        display_name: Option<String>,
        imap: Server,
        smtp: Server,
    ) -> Result<Self> {
        if requires_oauth(provider) {
            return Err(Error::OAuthRequired(provider));
        }
        let imap = check_password_server(imap)?;
        let smtp = check_password_server(smtp)?;
        new_account(provider, AuthKind::Password, email, login_name, imap, smtp).map(|account| {
            Self(NewAccount {
                display_name,
                ..account
            })
        })
    }

    /// Whether an account already connects like this.
    pub(crate) fn connects_like(&self, account: &Account) -> bool {
        self.login_name() == account.login_name()
            && self.0.imap == account.imap
            && self.0.smtp == account.smtp
    }

    pub(crate) fn login_name(&self) -> &str {
        self.0.login_name.as_deref().unwrap_or(&self.0.email)
    }

    pub(crate) fn imap(&self) -> &Server {
        &self.0.imap
    }

    pub(crate) fn smtp(&self) -> &Server {
        &self.0.smtp
    }
}

/// A login that waits for the user to open [`OAuthLogin::url`] in a browser.
pub struct OAuthLogin {
    provider: Provider,
    pending: PendingLogin,
    _turn: OwnedRwLockReadGuard<()>,
}

impl OAuthLogin {
    pub fn url(&self) -> &str {
        self.pending.url()
    }
}

/// A login that only tells who the user is. Like [`OAuthLogin`], but it is never for mail.
pub struct IdentityLogin {
    pending: PendingIdentityLogin,
    _turn: OwnedRwLockWriteGuard<()>,
}

impl IdentityLogin {
    pub fn url(&self) -> &str {
        self.pending.url()
    }

    /// Waits for the user. Dropping the future cancels the login.
    pub async fn finish(self) -> Result<IdentityProof> {
        Ok(self.pending.finish().await?)
    }
}

/// The form in which credentials are kept in the secret store.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredCredentials {
    Password {
        password: Zeroizing<String>,
    },
    OAuth {
        access_token: Zeroizing<String>,
        refresh_token: Zeroizing<String>,
        /// Unix seconds.
        expires_at: i64,
    },
}

impl StoredCredentials {
    fn oauth(tokens: &Tokens, refresh: &SecretString) -> Self {
        Self::OAuth {
            access_token: expose(&tokens.access),
            refresh_token: expose(refresh),
            expires_at: unix_seconds(tokens.expires_at),
        }
    }
}

/// Manages the accounts. Clones share their state.
#[derive(Clone)]
pub struct Accounts(Arc<Inner>);

struct Inner {
    store: Arc<Store>,
    secrets: Arc<dyn SecretStore>,
    clients: OAuthClients,
    /// Held while the credentials of an account change, so that simultaneous connections do not all
    /// refresh the token.
    locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    changes: watch::Sender<()>,
}

impl Accounts {
    pub fn new(store: Arc<Store>, secrets: Arc<dyn SecretStore>, clients: OAuthClients) -> Self {
        Self(Arc::new(Inner {
            store,
            secrets,
            clients,
            locks: Mutex::default(),
            changes: watch::Sender::default(),
        }))
    }

    pub(crate) fn store(&self) -> &Arc<Store> {
        &self.0.store
    }

    pub async fn list(&self) -> Result<Vec<Account>> {
        Ok(self.0.store.read(accounts::list).await?)
    }

    /// Reports when an account was added or removed, or its state has changed.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.0.changes.subscribe()
    }

    pub async fn get(&self, id: i64) -> Result<Account> {
        self.0.account(id).await
    }

    /// Finds out whether an account can be added, as far as that is possible without its server.
    pub(crate) async fn check_new(
        &self,
        account: &PasswordAccount,
        password: &SecretString,
    ) -> Result<()> {
        if password.expose_secret().is_empty() {
            return Err(Error::EmptyPassword);
        }
        let email = account.0.email.to_ascii_lowercase();
        let is_known = |known: &Account| known.email.to_ascii_lowercase() == email;
        if self.list().await?.iter().any(is_known) {
            return Err(Error::DuplicateAccount);
        }
        Ok(())
    }

    /// Does not check whether the server accepts the password.
    pub async fn add_password(
        &self,
        account: PasswordAccount,
        password: &SecretString,
    ) -> Result<Account> {
        if password.expose_secret().is_empty() {
            return Err(Error::EmptyPassword);
        }
        let credentials = StoredCredentials::Password {
            password: expose(password),
        };
        let inner = Arc::clone(&self.0);
        detached(async move { inner.add(account.0, credentials).await }).await
    }

    /// Starts an OAuth login. `email` only preselects the account in the browser.
    pub async fn start_login(&self, provider: Provider, email: Option<&str>) -> Result<OAuthLogin> {
        let clients = &self.0.clients;
        let client = clients.get(provider)?;
        let turn = clients.turn.for_mail()?;
        Ok(OAuthLogin {
            provider,
            pending: client.start_login(email).await?,
            _turn: turn,
        })
    }

    /// Starts a login at Google for signing in to Colimail itself, which adds no account.
    pub async fn start_identity_login(&self) -> Result<IdentityLogin> {
        let clients = &self.0.clients;
        let client = clients.identity()?;
        let turn = clients.turn.for_identity()?;
        Ok(IdentityLogin {
            pending: client.start_identity_login().await?,
            _turn: turn,
        })
    }

    /// Waits for the user and adds the account they logged in to. Dropping the future cancels the
    /// login.
    pub async fn add_oauth(
        &self,
        login: OAuthLogin,
        display_name: Option<String>,
    ) -> Result<Account> {
        let provider = login.provider;
        let authorization = login.pending.finish().await?;
        let (imap, smtp) = preset(provider).ok_or(Error::OAuthUnsupported(provider))?;
        let identity = &authorization.identity;
        let account = new_account(
            provider,
            AuthKind::OAuth,
            &identity.email,
            Some(&identity.login_name),
            imap,
            smtp,
        )?;
        let account = NewAccount {
            display_name,
            ..account
        };
        let credentials = StoredCredentials::oauth(&authorization.tokens, &authorization.refresh);
        let inner = Arc::clone(&self.0);
        detached(async move { inner.add(account, credentials).await }).await
    }

    /// The password of an account, also if the server refused it. `None` if there is none.
    pub(crate) async fn password(&self, id: i64) -> Result<Option<SecretString>> {
        Ok(match self.0.load(id).await? {
            Some(StoredCredentials::Password { password }) => Some(conceal(&password)),
            _ => None,
        })
    }

    /// Replaces the settings of an account with a password, and the password if there is a new one.
    /// The address stays. Does not check whether the server accepts the login.
    pub async fn change_password_account(
        &self,
        id: i64,
        settings: PasswordAccount,
        password: Option<&SecretString>,
    ) -> Result<()> {
        if password.is_some_and(|password| password.expose_secret().is_empty()) {
            return Err(Error::EmptyPassword);
        }
        let new = password.map(|password| StoredCredentials::Password {
            password: expose(password),
        });
        let inner = Arc::clone(&self.0);
        detached(async move { inner.change(id, settings.0, new).await }).await
    }

    /// Changes the name that recipients see.
    pub async fn rename(&self, id: i64, name: Option<String>) -> Result<()> {
        self.get(id).await?;
        let write = move |tx: &mail_store::Transaction<'_>| {
            accounts::set_display_name(tx, id, name.as_deref())
        };
        Ok(self.0.store.write(write).await?)
    }

    /// Waits for the user and gives an existing account new tokens, for example after
    /// [`Error::LoginRequired`].
    pub async fn reauthorize(&self, id: i64, login: OAuthLogin) -> Result<()> {
        let provider = login.provider;
        let authorization = login.pending.finish().await?;
        let inner = Arc::clone(&self.0);
        detached(async move {
            let lock = inner.lock(id);
            let _guard = lock.lock().await;
            let account = inner.account(id).await?;
            let login_name = &authorization.identity.login_name;
            if account.provider != provider
                || account.login_name().to_lowercase() != login_name.to_lowercase()
            {
                return Err(Error::WrongAccount);
            }
            let credentials =
                StoredCredentials::oauth(&authorization.tokens, &authorization.refresh);
            inner.save(id, &credentials).await?;
            inner.set_state(id, AccountState::Active).await?;
            info!(account = id, "account authorized again");
            Ok(())
        })
        .await
    }

    /// Deletes the account with its credentials and all its local data.
    pub async fn remove(&self, id: i64) -> Result<()> {
        let inner = Arc::clone(&self.0);
        detached(async move {
            let lock = inner.lock(id);
            let _guard = lock.lock().await;
            inner.account(id).await?;
            // The secrets go first: without the account, nothing would lead to them.
            inner.delete_secret(id).await?;
            inner
                .store
                .write(move |tx| accounts::delete(tx, id))
                .await?;
            inner.changes.send_replace(());
            info!(account = id, "account removed");
            Ok(())
        })
        .await
    }

    /// Returns what to log in with, after refreshing an OAuth token that is about to expire. After
    /// [`Error::LoginRequired`], further calls fail without contacting the server until the user
    /// has logged in again.
    pub async fn credentials(&self, id: i64) -> Result<Credentials> {
        // A server may invalidate the old refresh token at once, so a caller that stops waiting
        // must not keep the new one from being saved.
        let inner = Arc::clone(&self.0);
        detached(async move { inner.credentials(id, None).await }).await
    }

    /// Opens an IMAP connection that is logged in. If the server refuses the login, further calls
    /// fail with [`Error::LoginRequired`] without contacting the server.
    pub async fn connect(&self, id: i64, connector: &Connector) -> Result<Connection> {
        loop {
            let account = self.get(id).await?;
            let mut credentials = self.credentials(id).await?;
            let refusal = match log_in(connector, &account, &credentials).await {
                Err(error @ ImapError::LoginRefused(_)) => error,
                other => return Ok(other?),
            };
            warn!(account = id, error = %refusal, "login refused");
            // Tokens can become invalid early, for example if the clock of this computer is wrong.
            // A new one shows whether the whole login is gone.
            if let Credentials::AccessToken(token) = credentials {
                let inner = Arc::clone(&self.0);
                credentials =
                    detached(async move { inner.credentials(id, Some(&token)).await }).await?;
                match log_in(connector, &account, &credentials).await {
                    Err(error @ ImapError::LoginRefused(_)) => {
                        warn!(account = id, %error, "login refused again");
                    }
                    other => return Ok(other?),
                }
            }
            let inner = Arc::clone(&self.0);
            if detached(async move { inner.give_up(&account, &credentials).await }).await? {
                return Err(Error::LoginRequired);
            }
            // The user has changed the account meanwhile, so this says nothing about it.
        }
    }

    /// Opens a connection to the outgoing server that is logged in. Unlike for [`Self::connect`], a
    /// refusal does not change the account, which can still receive mail: the provider may not
    /// allow sending like this.
    pub(crate) async fn connect_outgoing(
        &self,
        id: i64,
        connector: &SmtpConnector,
    ) -> Result<SmtpSession> {
        loop {
            let account = self.get(id).await?;
            let mut credentials = self.credentials(id).await?;
            let mut result = log_in_outgoing(connector, &account, &credentials).await;
            if let Err(SmtpError::LoginRefused(_)) = result
                && let Credentials::AccessToken(token) = credentials
            {
                let inner = Arc::clone(&self.0);
                credentials =
                    detached(async move { inner.credentials(id, Some(&token)).await }).await?;
                result = log_in_outgoing(connector, &account, &credentials).await;
            }
            match result {
                // The user may have changed the account meanwhile.
                Err(SmtpError::LoginRefused(_))
                    if !self.0.is_current(&account, &credentials).await? => {}
                other => return Ok(other?),
            }
        }
    }
}

async fn log_in_outgoing(
    connector: &SmtpConnector,
    account: &Account,
    credentials: &Credentials,
) -> std::result::Result<SmtpSession, SmtpError> {
    let server = address_of(&account.smtp);
    connector
        .log_in(&server, &login(account, credentials))
        .await
}

async fn log_in(
    connector: &Connector,
    account: &Account,
    credentials: &Credentials,
) -> std::result::Result<Connection, ImapError> {
    let server = address_of(&account.imap);
    connector
        .connect(&server, &login(account, credentials))
        .await
}

fn address_of(server: &Server) -> ServerAddress {
    ServerAddress {
        host: server.host.clone(),
        port: server.port,
        tls: imap_tls(server.tls),
    }
}

fn login(account: &Account, credentials: &Credentials) -> Login {
    let user = account.login_name().to_owned();
    match credentials {
        Credentials::Password(password) => Login::Password {
            user,
            password: password.clone(),
        },
        Credentials::AccessToken(token) => Login::AccessToken {
            user,
            token: token.clone(),
        },
    }
}

impl Inner {
    fn lock(&self, id: i64) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(id).or_default())
    }

    async fn account(&self, id: i64) -> Result<Account> {
        let account = self.store.read(move |tx| accounts::get(tx, id)).await?;
        account.ok_or(Error::AccountNotFound)
    }

    async fn set_state(&self, id: i64, state: AccountState) -> Result<()> {
        let update = move |tx: &mail_store::Transaction<'_>| accounts::set_state(tx, id, state);
        self.store.write(update).await?;
        self.changes.send_replace(());
        Ok(())
    }

    /// The database and the keyring cannot change together. The account therefore starts without a
    /// valid login, so that an interruption leaves one that asks the user to log in.
    async fn add(&self, account: NewAccount, credentials: StoredCredentials) -> Result<Account> {
        debug_assert_eq!(account.state, AccountState::LoginRequired);
        let id = self
            .store
            .write(move |tx| accounts::insert(tx, &account))
            .await?
            .ok_or(Error::DuplicateAccount)?;
        if let Err(error) = self.save(id, &credentials).await {
            self.store.write(move |tx| accounts::delete(tx, id)).await?;
            return Err(error);
        }
        self.set_state(id, AccountState::Active).await?;
        info!(account = id, "account added");
        self.account(id).await
    }

    /// The new password is saved first. If that fails, nothing has changed; if this is interrupted
    /// afterwards, the account has the old settings with the new password.
    async fn change(
        &self,
        id: i64,
        settings: NewAccount,
        new: Option<StoredCredentials>,
    ) -> Result<()> {
        let lock = self.lock(id);
        let _guard = lock.lock().await;
        let account = self.account(id).await?;
        if account.auth_kind != AuthKind::Password {
            return Err(Error::OAuthRequired(account.provider));
        }
        let old = self.load(id).await?;
        if let Some(new) = &new {
            self.save(id, new).await?;
        }
        let login_name = settings.login_name.as_deref().unwrap_or(&account.email);
        let is_same_mailbox =
            settings.imap.host == account.imap.host && login_name == account.login_name();
        let settings = NewAccount {
            state: AccountState::Active,
            ..settings
        };
        let write = self.store.write(move |tx| {
            accounts::update(tx, id, &settings)?;
            if !is_same_mailbox {
                folders::distrust(tx, id)?;
            }
            Ok(())
        });
        if let Err(error) = write.await {
            if let (Some(old), Some(_)) = (old, new) {
                self.save(id, &old).await?;
            }
            return Err(error.into());
        }
        self.changes.send_replace(());
        info!(account = id, "account changed");
        Ok(())
    }

    /// Records that the server refused a login, unless the account has another one by now. Returns
    /// whether it did.
    async fn give_up(&self, account: &Account, refused: &Credentials) -> Result<bool> {
        let lock = self.lock(account.id);
        let _guard = lock.lock().await;
        let is_current = self.is_current(account, refused).await?;
        if is_current {
            self.set_state(account.id, AccountState::LoginRefused)
                .await?;
        }
        Ok(is_current)
    }

    /// Whether an account still logs in like this.
    async fn is_current(&self, account: &Account, credentials: &Credentials) -> Result<bool> {
        let is_used = match (self.load(account.id).await?, credentials) {
            (Some(StoredCredentials::Password { password }), Credentials::Password(refused)) => {
                password.as_str() == refused.expose_secret()
            }
            (
                Some(StoredCredentials::OAuth { access_token, .. }),
                Credentials::AccessToken(refused),
            ) => access_token.as_str() == refused.expose_secret(),
            _ => false,
        };
        Ok(is_used && self.account(account.id).await? == *account)
    }

    /// `refused` is an access token that the server did not accept. It is replaced even if it
    /// should still be valid.
    async fn credentials(&self, id: i64, refused: Option<&SecretString>) -> Result<Credentials> {
        let lock = self.lock(id);
        let _guard = lock.lock().await;
        let account = self.account(id).await?;
        if account.state.needs_login() {
            return Err(Error::LoginRequired);
        }
        match (account.auth_kind, self.load(id).await?) {
            (AuthKind::Password, Some(StoredCredentials::Password { password })) => {
                Ok(Credentials::Password(conceal(&password)))
            }
            (
                AuthKind::OAuth,
                Some(StoredCredentials::OAuth {
                    access_token,
                    refresh_token,
                    expires_at,
                }),
            ) => {
                let is_refused =
                    refused.is_some_and(|token| token.expose_secret() == access_token.as_str());
                let is_fresh = expires_at > unix_seconds(SystemTime::now() + EXPIRY_MARGIN);
                let token = if is_fresh && !is_refused {
                    conceal(&access_token)
                } else {
                    self.refresh(&account, &conceal(&refresh_token)).await?
                };
                Ok(Credentials::AccessToken(token))
            }
            _ => {
                warn!(account = id, "the credentials are missing or unusable");
                self.set_state(id, AccountState::LoginRequired).await?;
                Err(Error::LoginRequired)
            }
        }
    }

    async fn refresh(&self, account: &Account, refresh: &SecretString) -> Result<SecretString> {
        let id = account.id;
        let tokens = match self.clients.get(account.provider)?.refresh(refresh).await {
            Ok(tokens) => tokens,
            Err(error) => {
                warn!(account = id, %error, "cannot refresh the access token");
                if error.kind() != ErrorKind::LoginRequired {
                    return Err(error.into());
                }
                self.set_state(id, AccountState::LoginRequired).await?;
                return Err(Error::LoginRequired);
            }
        };
        let refresh = tokens.refresh.as_ref().unwrap_or(refresh);
        self.save(id, &StoredCredentials::oauth(&tokens, refresh))
            .await?;
        info!(account = id, "access token refreshed");
        Ok(tokens.access)
    }

    /// Returns `None` if there are no credentials or they cannot be read.
    async fn load(&self, id: i64) -> Result<Option<StoredCredentials>> {
        match self.secret(move |s| s.get(&secret_name(id))).await {
            Ok(secret) => {
                Ok(secret.and_then(|secret| serde_json::from_slice(secret.expose()).ok()))
            }
            Err(Error::Secret(SecretError::Malformed)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn save(&self, id: i64, credentials: &StoredCredentials) -> Result<()> {
        let value = serde_json::to_vec(credentials).expect("plain strings and numbers serialize");
        let value = Zeroizing::new(value);
        self.secret(move |s| s.set(&secret_name(id), &value)).await
    }

    async fn delete_secret(&self, id: i64) -> Result<()> {
        self.secret(move |s| s.delete(&secret_name(id))).await
    }

    /// The keyring can block until the user unlocks it.
    async fn secret<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn SecretStore) -> std::result::Result<T, SecretError> + Send + 'static,
    {
        let secrets = Arc::clone(&self.secrets);
        Ok(join(
            tokio::task::spawn_blocking(move || work(&*secrets)).await,
        )??)
    }
}

pub(crate) fn secret_name(id: i64) -> String {
    format!("account-{id}")
}

/// Runs a future to its end even if the caller stops waiting.
pub(crate) async fn detached<T: Send + 'static>(
    future: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    join(tokio::spawn(future).await)?
}

fn join<T>(result: std::result::Result<T, tokio::task::JoinError>) -> Result<T> {
    result.map_err(|error| match error.try_into_panic() {
        Ok(panic) => resume_unwind(panic),
        Err(_) => Error::ShuttingDown,
    })
}

pub(crate) fn imap_tls(tls: TlsMode) -> ImapTls {
    match tls {
        TlsMode::Implicit => ImapTls::Implicit,
        TlsMode::StartTls => ImapTls::StartTls,
    }
}

/// Returns the address without surrounding spaces.
pub(crate) fn check_address(email: &str) -> Result<&str> {
    let email = email.trim();
    let is_address = email
        .rsplit_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());
    if !is_address || email.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return Err(Error::InvalidAddress);
    }
    Ok(email)
}

fn new_account(
    provider: Provider,
    auth_kind: AuthKind,
    email: &str,
    login_name: Option<&str>,
    imap: Server,
    smtp: Server,
) -> Result<NewAccount> {
    let email = check_address(email)?;
    // User names can contain spaces, but line breaks would end up in IMAP commands.
    let login_name = login_name
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != email);
    if login_name.is_some_and(|name| name.contains(char::is_control)) {
        return Err(Error::InvalidLoginName);
    }
    Ok(NewAccount {
        email: email.to_owned(),
        display_name: None,
        login_name: login_name.map(str::to_owned),
        provider,
        auth_kind,
        imap,
        smtp,
        state: AccountState::LoginRequired,
        created_at: unix_seconds(SystemTime::now()),
    })
}

fn expose(secret: &SecretString) -> Zeroizing<String> {
    Zeroizing::new(secret.expose_secret().to_owned())
}

fn conceal(secret: &str) -> SecretString {
    SecretString::from(secret.to_owned())
}

pub(crate) fn unix_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}
