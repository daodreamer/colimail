//! Adding and changing accounts from an interface: what an address needs, trying out the servers,
//! and logins that can be cancelled. Unlike everything else in the interface layer, this waits for servers.

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use mail_proto::{
    imap::{Connector, Login, ServerAddress},
    smtp::SmtpConnector,
};
use mail_store::accounts::{Account, AccountState, AuthKind, Provider, Server, TlsMode};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use ts_rs::TS;

use crate::{
    Accounts, Error, PasswordAccount, Result,
    accounts::{check_address, imap_tls},
    servers::{Suggestion, provider_of, suggest},
};

/// Somebody is waiting, so a silent server gets less time than during a sync.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);

/// The providers with a login in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OAuthProvider {
    Gmail,
    Outlook,
}

impl From<OAuthProvider> for Provider {
    fn from(provider: OAuthProvider) -> Self {
        match provider {
            OAuthProvider::Gmail => Self::Gmail,
            OAuthProvider::Outlook => Self::Outlook,
        }
    }
}

impl OAuthProvider {
    pub(crate) fn of(provider: Provider) -> Option<Self> {
        match provider {
            Provider::Gmail => Some(Self::Gmail),
            Provider::Outlook => Some(Self::Outlook),
            Provider::Gmx | Provider::Other => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum Encryption {
    /// TLS from the first byte.
    Implicit,
    StartTls,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ServerSettings {
    pub host: String,
    pub port: u16,
    pub tls: Encryption,
}

impl From<Server> for ServerSettings {
    fn from(server: Server) -> Self {
        Self {
            host: server.host,
            port: server.port,
            tls: match server.tls {
                TlsMode::Implicit => Encryption::Implicit,
                TlsMode::StartTls => Encryption::StartTls,
            },
        }
    }
}

impl From<ServerSettings> for Server {
    fn from(settings: ServerSettings) -> Self {
        Self {
            host: settings.host,
            port: settings.port,
            tls: match settings.tls {
                Encryption::Implicit => TlsMode::Implicit,
                Encryption::StartTls => TlsMode::StartTls,
            },
        }
    }
}

/// How to add the account with some address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountSetup {
    /// Only with a login in the browser.
    #[serde(rename = "oauth")]
    OAuth { provider: OAuthProvider },
    Password {
        /// Whether the servers are those of a known provider. Otherwise they are a guess that the
        /// user has to check.
        known: bool,
        imap: ServerSettings,
        smtp: ServerSettings,
    },
}

/// What the user entered for an account with a password.
#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PasswordInput {
    pub email: String,
    pub display_name: Option<String>,
    /// The user name, if it is not the address.
    pub login_name: Option<String>,
    #[ts(as = "String")]
    pub password: SecretString,
    pub imap: ServerSettings,
    pub smtp: ServerSettings,
    /// Whether to try the outgoing server. Without it, the account may only be able to receive.
    pub check_outgoing: bool,
}

/// What the user can change about an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountSettings {
    /// The servers are fixed, and the login in the browser can only be repeated.
    #[serde(rename = "oauth", rename_all = "camelCase")]
    OAuth {
        provider: OAuthProvider,
        display_name: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Password {
        display_name: Option<String>,
        /// The user name, if it is not the address.
        login_name: Option<String>,
        imap: ServerSettings,
        smtp: ServerSettings,
    },
}

/// The new settings of an account with a password.
#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PasswordChange {
    pub display_name: Option<String>,
    /// The user name, if it is not the address.
    pub login_name: Option<String>,
    /// Without one, the account keeps its password. It is required for another server, so that the
    /// saved one never goes anywhere that the user did not enter it for.
    #[ts(as = "Option<String>")]
    pub password: Option<SecretString>,
    pub imap: ServerSettings,
    pub smtp: ServerSettings,
    /// Whether to try the outgoing server.
    pub check_outgoing: bool,
}

pub(crate) async fn account_settings(accounts: &Accounts, id: i64) -> Result<AccountSettings> {
    let account = accounts.get(id).await?;
    match (account.auth_kind, OAuthProvider::of(account.provider)) {
        (AuthKind::OAuth, Some(provider)) => Ok(AccountSettings::OAuth {
            provider,
            display_name: account.display_name,
        }),
        (AuthKind::OAuth, None) => Err(Error::OAuthUnsupported(account.provider)),
        (AuthKind::Password, _) => Ok(AccountSettings::Password {
            display_name: account.display_name,
            login_name: account.login_name,
            imap: account.imap.into(),
            smtp: account.smtp.into(),
        }),
    }
}

pub(crate) fn account_setup(email: &str) -> Result<AccountSetup> {
    Ok(match suggest(check_address(email)?)? {
        Suggestion::OAuth(provider) => AccountSetup::OAuth { provider },
        Suggestion::Password { known, imap, smtp } => AccountSetup::Password {
            known,
            imap: imap.into(),
            smtp: smtp.into(),
        },
    })
}

/// Adds the account if its servers accept the login.
pub(crate) async fn add_password_account(
    accounts: &Accounts,
    imap: &Connector,
    smtp: &SmtpConnector,
    input: PasswordInput,
) -> Result<Account> {
    let account = PasswordAccount::new(
        provider_of(&input.imap.host),
        &input.email,
        input.login_name.as_deref(),
        trimmed(input.display_name),
        input.imap.into(),
        input.smtp.into(),
    )?;
    accounts.check_new(&account, &input.password).await?;

    try_servers(imap, smtp, &account, &input.password, input.check_outgoing).await?;
    accounts.add_password(account, &input.password).await
}

/// Changes the account if its servers accept the login. Otherwise, everything stays as it was.
pub(crate) async fn change_password_account(
    accounts: &Accounts,
    imap: &Connector,
    smtp: &SmtpConnector,
    id: i64,
    input: PasswordChange,
) -> Result<()> {
    let current = accounts.get(id).await?;
    if current.auth_kind != AuthKind::Password {
        return Err(Error::OAuthRequired(current.provider));
    }
    let settings = PasswordAccount::new(
        provider_of(&input.imap.host),
        &current.email,
        input.login_name.as_deref(),
        trimmed(input.display_name),
        input.imap.into(),
        input.smtp.into(),
    )?;
    let new = input
        .password
        .filter(|password| !password.expose_secret().is_empty());
    // Changing the name works without a connection.
    let is_tested =
        new.is_none() && settings.connects_like(&current) && current.state == AccountState::Active;
    if !is_tested {
        let keeps_servers =
            settings.imap().host == current.imap.host && settings.smtp().host == current.smtp.host;
        let password = match &new {
            Some(password) => password.clone(),
            None if keeps_servers => accounts.password(id).await?.ok_or(Error::PasswordNeeded)?,
            None => return Err(Error::PasswordNeeded),
        };
        try_servers(imap, smtp, &settings, &password, input.check_outgoing).await?;
    }
    accounts
        .change_password_account(id, settings, new.as_ref())
        .await
}

pub(crate) fn trimmed(name: Option<String>) -> Option<String> {
    let name = name.map(|name| name.trim().to_owned());
    name.filter(|name| !name.is_empty())
}

async fn try_servers(
    imap: &Connector,
    smtp: &SmtpConnector,
    account: &PasswordAccount,
    password: &SecretString,
    check_outgoing: bool,
) -> Result<()> {
    let address = |server: &Server| ServerAddress {
        host: server.host.clone(),
        port: server.port,
        tls: imap_tls(server.tls),
    };
    let user = account.login_name();
    let login = Login::Password {
        user: user.to_owned(),
        password: password.clone(),
    };
    // One after the other, so that a wrong password only counts as one attempt.
    let imap = imap.clone().answer_timeout(ANSWER_TIMEOUT);
    drop(imap.connect(&address(account.imap()), &login).await?);
    if check_outgoing {
        smtp.check(&address(account.smtp()), user, password).await?;
    }
    Ok(())
}

/// Lets one attempt to add or change an account run at a time. A new one ends the one before, whose window
/// may be gone, and which would keep the port for the browser login busy.
#[derive(Default)]
pub(crate) struct Attempts {
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    running: tokio::sync::Mutex<()>,
}

impl Attempts {
    pub async fn run<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let (cancel, cancelled) = oneshot::channel();
        // Dropping the sender of the attempt before cancels it.
        *self.cancel.lock().unwrap_or_else(PoisonError::into_inner) = Some(cancel);
        let _guard = self.running.lock().await;
        tokio::select! {
            biased;
            _ = cancelled => Err(Error::Cancelled),
            result = work => result,
        }
    }

    pub fn cancel(&self) {
        *self.cancel.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}
