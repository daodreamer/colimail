//! Adding accounts from an interface: what an address needs, trying out the servers, and logins
//! that can be cancelled. Unlike everything else in the interface layer, this waits for servers.

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use mail_proto::{
    imap::{Connector, Login, ServerAddress},
    smtp::SmtpConnector,
};
use mail_store::accounts::{Account, Provider, Server, TlsMode};
use secrecy::SecretString;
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
    let display_name = input.display_name.map(|name| name.trim().to_owned());
    let account = PasswordAccount::new(
        provider_of(&input.imap.host),
        &input.email,
        input.login_name.as_deref(),
        display_name.filter(|name| !name.is_empty()),
        input.imap.into(),
        input.smtp.into(),
    )?;
    accounts.check_new(&account, &input.password).await?;

    let address = |server: &Server| ServerAddress {
        host: server.host.clone(),
        port: server.port,
        tls: imap_tls(server.tls),
    };
    let user = account.login_name();
    let login = Login::Password {
        user: user.to_owned(),
        password: input.password.clone(),
    };
    // One after the other, so that a wrong password only counts as one attempt.
    let imap = imap.clone().answer_timeout(ANSWER_TIMEOUT);
    drop(imap.connect(&address(account.imap()), &login).await?);
    if input.check_outgoing {
        smtp.check(&address(account.smtp()), user, &input.password)
            .await?;
    }
    accounts.add_password(account, &input.password).await
}

/// Lets one attempt to add an account run at a time. A new one ends the one before, whose window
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
