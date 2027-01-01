//! The registrations of this application with Google and Microsoft.

use std::{fs, path::Path, sync::Arc};

use mail_proto::oauth::{DEFAULT_REDIRECT_PORT, OAuthClient, OAuthServer};
use mail_store::{accounts::Provider, describe_io};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

use crate::{Error, Result};

/// The clients that are configured. Without any, accounts with a password still work.
#[derive(Clone, Default)]
pub struct OAuthClients {
    pub google: Option<OAuthClient>,
    pub microsoft: Option<OAuthClient>,
    /// For signing in to Colimail itself, and never for mail.
    pub google_identity: Option<OAuthClient>,
    pub turn: BrowserTurn,
}

/// Keeps logins for mail and for Colimail itself apart, because both wait on the same port. Clones
/// share their state. It is not about several logins of the same kind.
#[derive(Clone, Default)]
pub struct BrowserTurn(Arc<RwLock<()>>);

impl BrowserTurn {
    pub(crate) fn for_mail(&self) -> Result<OwnedRwLockReadGuard<()>> {
        let turn = Arc::clone(&self.0).try_read_owned();
        turn.map_err(|_| Error::UserSignInRunning)
    }

    pub(crate) fn for_identity(&self) -> Result<OwnedRwLockWriteGuard<()>> {
        let turn = Arc::clone(&self.0).try_write_owned();
        turn.map_err(|_| Error::MailSignInRunning)
    }
}

/// The format of `oauth2_credentials.json`.
#[derive(Deserialize)]
struct File {
    google: Option<Entry>,
    outlook: Option<Entry>,
}

#[derive(Clone, Deserialize)]
struct Entry {
    client_id: String,
    client_secret: Option<SecretString>,
}

impl OAuthClients {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .map_err(|error| Error::OAuthCredentialsFile(describe_io(&error)))?;
        Self::parse(&text)
    }

    /// For what a build has with it.
    pub fn parse(text: &str) -> Result<Self> {
        // The message of the parser can quote the file, so only say where the problem is.
        let file: File = serde_json::from_str(text).map_err(|error| {
            let (line, column) = (error.line(), error.column());
            Error::OAuthCredentialsFile(format!("line {line}, column {column}"))
        })?;
        Ok(Self {
            google_identity: client(OAuthServer::google_identity(), file.google.clone())?,
            google: client(OAuthServer::google(), file.google)?,
            microsoft: client(OAuthServer::microsoft(), file.outlook)?,
            turn: BrowserTurn::default(),
        })
    }

    pub(crate) fn get(&self, provider: Provider) -> Result<&OAuthClient> {
        match provider {
            Provider::Gmail => self.google.as_ref(),
            Provider::Outlook => self.microsoft.as_ref(),
            Provider::Gmx | Provider::Other => return Err(Error::OAuthUnsupported(provider)),
        }
        .ok_or(Error::OAuthNotConfigured(provider))
    }

    pub(crate) fn identity(&self) -> Result<&OAuthClient> {
        let client = self.google_identity.as_ref();
        client.ok_or(Error::OAuthNotConfigured(Provider::Gmail))
    }
}

fn client(server: OAuthServer, entry: Option<Entry>) -> Result<Option<OAuthClient>> {
    // The example file that people copy has placeholders like `YOUR_OUTLOOK_CLIENT_ID`.
    let is_set = |value: &str| !value.is_empty() && !value.starts_with("YOUR_");
    let Some(entry) = entry.filter(|entry| is_set(&entry.client_id)) else {
        return Ok(None);
    };
    let secret = entry
        .client_secret
        .filter(|secret| is_set(secret.expose_secret()));
    let client = OAuthClient::new(server, entry.client_id, secret, DEFAULT_REDIRECT_PORT)?;
    Ok(Some(client))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_count_as_not_configured() {
        let clients = OAuthClients::parse(
            r#"{"google": {"client_id": "id", "client_secret": "secret", "note": "x"},
                "outlook": {"client_id": "YOUR_OUTLOOK_CLIENT_ID", "client_secret": "YOUR_X"}}"#,
        )
        .unwrap();
        assert!(clients.get(Provider::Gmail).is_ok());
        assert!(matches!(
            clients.get(Provider::Outlook),
            Err(Error::OAuthNotConfigured(Provider::Outlook))
        ));
        assert!(matches!(
            clients.get(Provider::Gmx),
            Err(Error::OAuthUnsupported(Provider::Gmx))
        ));
    }

    #[tokio::test]
    async fn signing_in_to_colimail_asks_for_no_mail() {
        let clients = OAuthClients::parse(r#"{"google": {"client_id": "id"}}"#).unwrap();
        // On any free port, because another test or the application may use the real one.
        let client =
            OAuthClient::new(OAuthServer::google_identity(), "id".to_owned(), None, 0).unwrap();
        assert!(clients.google_identity.is_some());
        let login = client.start_identity_login().await.unwrap();
        let url = url::Url::parse(login.url()).unwrap();
        let of = |name: &str| {
            let mut pairs = url.query_pairs();
            pairs
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let scopes = "openid https://www.googleapis.com/auth/userinfo.email";
        assert_eq!(of("scope").as_deref(), Some(scopes));
        assert_eq!(of("prompt").as_deref(), Some("select_account"));
        assert_eq!(of("access_type"), None);
        assert_eq!(of("nonce").unwrap().len(), 64);
    }

    #[test]
    fn errors_do_not_quote_the_file() {
        let Err(error) = OAuthClients::parse(r#"{"google": "top-secret"}"#) else {
            panic!("accepted an invalid file");
        };
        assert!(!format!("{error} {error:?}").contains("top-secret"));
    }
}
