//! SMTP. So far this only checks whether a server accepts a login; sending comes later.
//!
//! `lettre` puts the text of the server into its errors, so they are converted here and never
//! passed on or logged.

use std::{error::Error as StdError, fmt, io, time::Duration};

use lettre::transport::smtp::{
    self,
    authentication::{Credentials, Mechanism},
    client::{AsyncSmtpConnection, Certificate, TlsParameters},
    extension::ClientId,
};
use secrecy::{ExposeSecret, SecretString};
use tokio::time::timeout;

use crate::{
    ErrorKind,
    imap::{ServerAddress, TlsMode},
};

/// For each address of the server.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// For the whole check, because `lettre` waits for answers without a limit.
const CHECK_TIMEOUT: Duration = Duration::from_secs(40);

type Result<T> = std::result::Result<T, SmtpError>;

/// Messages contain nothing that the server wrote. Use [`Reply::text`] to show it to the user.
#[derive(Debug, thiserror::Error)]
pub enum SmtpError {
    #[error("the outgoing server cannot be reached: {0}")]
    Network(String),
    #[error("the outgoing server did not answer in time")]
    TimedOut,
    #[error("the certificate of the outgoing server is not trusted")]
    Certificate,
    #[error("the outgoing server refused the login ({0})")]
    LoginRefused(Reply),
    /// The server says that it can work later.
    #[error("the outgoing server is not available at the moment ({0})")]
    Unavailable(Reply),
    #[error("the outgoing server refused a command ({0})")]
    Refused(Reply),
    #[error("the outgoing server sent something that is not valid SMTP")]
    InvalidResponse,
    #[error("the outgoing server does not support {0}")]
    Unsupported(&'static str),
    #[error("TLS cannot be set up for the outgoing server")]
    TlsSetup,
}

impl SmtpError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            // As for IMAP, public networks with a login page cause certificate errors too.
            Self::Network(_) | Self::TimedOut | Self::Certificate | Self::Unavailable(_) => {
                ErrorKind::Retry
            }
            Self::LoginRefused(_) => ErrorKind::LoginRequired,
            Self::Refused(_) | Self::InvalidResponse | Self::Unsupported(_) | Self::TlsSetup => {
                ErrorKind::Permanent
            }
        }
    }
}

/// A negative answer of the server.
#[derive(Clone, PartialEq, Eq)]
pub struct Reply {
    code: String,
    text: String,
}

impl Reply {
    /// The explanation of the server, for the user. It can contain addresses, so do not log it.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.code)
    }
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Reply({self})")
    }
}

/// Connects to SMTP servers.
#[derive(Clone, Debug, Default)]
pub struct SmtpConnector {
    authority: Option<Certificate>,
}

impl SmtpConnector {
    /// Trusts the authorities that the operating system trusts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Also trusts `authority`, a PEM certificate. This is for test servers.
    pub fn trusting(authority: &str) -> Result<Self> {
        let certificate =
            Certificate::from_pem(authority.as_bytes()).map_err(|_| SmtpError::TlsSetup)?;
        Ok(Self {
            authority: Some(certificate),
        })
    }

    /// Connects, logs in with a password, and disconnects. Nothing is sent to anybody.
    pub async fn check(
        &self,
        server: &ServerAddress,
        user: &str,
        password: &SecretString,
    ) -> Result<()> {
        let credentials = Credentials::new(user.to_owned(), password.expose_secret().to_owned());
        let check = async {
            let mut connection = self.connect(server).await?;
            // Which one is used depends on what the server offers.
            let mechanisms = [Mechanism::Plain, Mechanism::Login];
            let offered = connection.server_info();
            if !mechanisms
                .iter()
                .any(|&m| offered.supports_auth_mechanism(m))
            {
                return Err(SmtpError::Unsupported("logging in with a password"));
            }
            let result = connection.auth(&mechanisms, &credentials).await;
            // The answer to the login is what counts, not how the connection ends.
            connection.abort().await;
            match result.map_err(|error| convert(&error)) {
                Err(SmtpError::Refused(reply)) => Err(SmtpError::LoginRefused(reply)),
                other => other.map(drop),
            }
        };
        timeout(CHECK_TIMEOUT, check)
            .await
            .map_err(|_| SmtpError::TimedOut)?
    }

    async fn connect(&self, server: &ServerAddress) -> Result<AsyncSmtpConnection> {
        let mut tls = TlsParameters::builder(server.host.clone());
        if let Some(authority) = &self.authority {
            tls = tls.add_root_certificate(authority.clone());
        }
        let tls = tls.build_rustls().map_err(|_| SmtpError::TlsSetup)?;
        // Without a name of its own, because the name of the computer is nobody's business.
        let name = ClientId::default();
        let (implicit, upgrade) = match server.tls {
            TlsMode::Implicit => (Some(tls), None),
            TlsMode::StartTls => (None, Some(tls)),
        };
        let address = (server.host.as_str(), server.port);
        let mut connection = AsyncSmtpConnection::connect_tokio1(
            address,
            Some(CONNECT_TIMEOUT),
            &name,
            implicit,
            None,
        )
        .await
        .map_err(|error| convert(&error))?;
        if let Some(tls) = upgrade {
            if !connection.can_starttls() {
                connection.abort().await;
                return Err(SmtpError::Unsupported("STARTTLS"));
            }
            connection
                .starttls(tls, &name)
                .await
                .map_err(|error| convert(&error))?;
        }
        Ok(connection)
    }
}

fn convert(error: &smtp::Error) -> SmtpError {
    if let Some(code) = error.status() {
        let reply = Reply {
            code: code.to_string(),
            text: error.source().map(ToString::to_string).unwrap_or_default(),
        };
        return if error.is_transient() {
            SmtpError::Unavailable(reply)
        } else {
            SmtpError::Refused(reply)
        };
    }
    let mut source = error.source();
    while let Some(cause) = source {
        if let Some(error) = cause.downcast_ref::<io::Error>() {
            let rustls = error.get_ref().and_then(|error| error.downcast_ref());
            return match (rustls, error.kind()) {
                (Some(rustls::Error::InvalidCertificate(_)), _) => SmtpError::Certificate,
                (_, io::ErrorKind::TimedOut) => SmtpError::TimedOut,
                (_, kind) => SmtpError::Network(kind.to_string()),
            };
        }
        if let Some(rustls::Error::InvalidCertificate(_)) = cause.downcast_ref() {
            return SmtpError::Certificate;
        }
        source = cause.source();
    }
    if error.is_response() || error.is_client() {
        SmtpError::InvalidResponse
    } else {
        SmtpError::Network("the connection failed".to_owned())
    }
}
