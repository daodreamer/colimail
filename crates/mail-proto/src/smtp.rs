//! SMTP: checking a login, and sending messages.
//!
//! What matters most about sending is to know whether a message can have been delivered. That only
//! becomes uncertain with the line that ends the message: before it, no server delivers anything,
//! and after it, only a clear answer tells. So the steps are driven one by one here, instead of by
//! [`AsyncSmtpConnection::send`], which has the same error for both. Its pool, which checks and
//! replaces connections by itself, is not used either. Nothing here ever repeats anything.
//!
//! `lettre` puts the text of the server into its errors, so they are converted here and never
//! passed on or logged.

use std::{
    error::Error as StdError,
    fmt,
    future::Future,
    io,
    pin::pin,
    sync::Arc,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use lettre::{
    Address,
    transport::smtp::{
        self,
        authentication::{Credentials, Mechanism},
        client::{AsyncSmtpConnection, Certificate, TlsParameters},
        commands::{Auth, Data, Ehlo, Mail, Quit, Rcpt},
        extension::{ClientId, MailParameter},
        response::{Response, Severity},
    },
};
use secrecy::{ExposeSecret, SecretString};
use tokio::time::{sleep, timeout};

use crate::{
    ErrorKind,
    imap::{Login, ServerAddress, TlsMode},
};

/// For each address of the server.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// For the whole check, because `lettre` waits for answers without a limit.
const CHECK_TIMEOUT: Duration = Duration::from_secs(40);
/// A message is written in parts of this size, to notice whether it gets on.
const PART: usize = 32 * 1024;
/// How long to look for the reason after a server has ended the connection within a message.
const REASON_TIMEOUT: Duration = Duration::from_secs(2);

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
    /// It has more bytes than the server has announced to take. Nothing of it was sent.
    #[error("the message is too large for the outgoing server")]
    TooLarge,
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
            Self::Refused(_)
            | Self::InvalidResponse
            | Self::Unsupported(_)
            | Self::TooLarge
            | Self::TlsSetup => ErrorKind::Permanent,
        }
    }
}

/// Why a message was not sent, or may not have been.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// Nobody has got the message.
    #[error(transparent)]
    NotSent(#[from] SmtpError),
    /// Nobody has got the message, because the server does not take it for all recipients.
    #[error("the outgoing server refused {} recipients ({})", .0.len(), .0[0].reply)]
    Recipients(Vec<Rejection>),
    /// The server got all of the message, but its answer did not arrive or makes no sense.
    #[error("nobody knows whether the message was sent: {0}")]
    Unknown(SmtpError),
}

impl SendError {
    /// Whether the server has refused the message for good.
    pub fn is_permanent(&self) -> bool {
        match self {
            Self::NotSent(
                SmtpError::Refused(_) | SmtpError::Unsupported(_) | SmtpError::TooLarge,
            ) => true,
            Self::Recipients(rejections) => rejections.iter().any(|r| r.is_permanent),
            Self::NotSent(_) | Self::Unknown(_) => false,
        }
    }
}

/// A recipient that a server does not accept.
#[derive(Clone, PartialEq, Eq)]
pub struct Rejection {
    pub address: String,
    pub reply: Reply,
    pub is_permanent: bool,
}

/// Without the address, because this can end up in logs.
impl fmt::Debug for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Rejection({})", self.reply)
    }
}

/// How long to wait for a server.
#[derive(Clone, Copy, Debug)]
pub struct SmtpTimeouts {
    /// For the connection with TLS and the login.
    pub login: Duration,
    /// For the answer to a command, and for each part of a message to be taken.
    pub command: Duration,
    /// For the answer to a whole message. Giving up too early means not to know the result, so this
    /// is what RFC 5321 asks for.
    pub delivery: Duration,
}

impl Default for SmtpTimeouts {
    fn default() -> Self {
        Self {
            login: Duration::from_mins(1),
            command: Duration::from_mins(5),
            delivery: Duration::from_mins(10),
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

    /// The code that says more than the first one, such as `5.3.4` (RFC 3463).
    fn details(&self) -> Option<&str> {
        let word = self.text.split_whitespace().next()?;
        let mut parts = word.split('.');
        let is_number = |part: &str| part.len() <= 3 && part.parse::<u16>().is_ok();
        let is_code = parts.clone().count() == 3 && parts.all(is_number);
        is_code.then_some(word)
    }

    /// Whether the message was too large. 552 alone means that too, but servers also use it when a
    /// mailbox is full or for something in the message, and explain that then.
    pub fn is_about_size(&self) -> bool {
        match self.details() {
            Some(details) => details == "5.3.4" || details == "5.2.3",
            None => self.code == "552",
        }
    }

    /// Whether something in the message is not allowed, such as a program among the attachments.
    pub fn is_about_content(&self) -> bool {
        self.code == "552" && self.details() == Some("5.7.0")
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
    timeouts: SmtpTimeouts,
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
            timeouts: SmtpTimeouts::default(),
        })
    }

    /// Changes how long to wait for servers, for tests.
    #[must_use]
    pub fn timeouts(mut self, timeouts: SmtpTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Opens a connection that is logged in, to send messages.
    pub async fn log_in(&self, server: &ServerAddress, login: &Login) -> Result<SmtpSession> {
        let work = async {
            let mut connection = self.connect(server).await?;
            match authenticate(&mut connection, login).await {
                Ok(()) => {
                    let max_size = max_size(&mut connection).await?;
                    Ok((connection, max_size))
                }
                Err(error) => {
                    connection.abort().await;
                    Err(error)
                }
            }
        };
        let (connection, max_size) = timeout(self.timeouts.login, work)
            .await
            .map_err(|_| SmtpError::TimedOut)??;
        Ok(SmtpSession {
            connection,
            max_size,
            timeouts: self.timeouts,
        })
    }

    /// Connects, logs in with a password, and disconnects. Nothing is sent to anybody.
    pub async fn check(
        &self,
        server: &ServerAddress,
        user: &str,
        password: &SecretString,
    ) -> Result<()> {
        let login = Login::Password {
            user: user.to_owned(),
            password: password.clone(),
        };
        let check = async {
            let mut connection = self.connect(server).await?;
            let result = authenticate(&mut connection, &login).await;
            // The answer to the login is what counts, not how the connection ends.
            connection.abort().await;
            result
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

async fn authenticate(connection: &mut AsyncSmtpConnection, login: &Login) -> Result<()> {
    let (user, secret, mechanisms) = match login {
        // Which one is used depends on what the server offers.
        Login::Password { user, password } => {
            (user, password, &[Mechanism::Plain, Mechanism::Login][..])
        }
        Login::AccessToken { user, token } => (user, token, &[Mechanism::Xoauth2][..]),
    };
    let offered = connection.server_info();
    if !mechanisms
        .iter()
        .any(|&m| offered.supports_auth_mechanism(m))
    {
        return Err(SmtpError::Unsupported(match login {
            Login::Password { .. } => "logging in with a password",
            Login::AccessToken { .. } => "logging in with OAuth",
        }));
    }
    let credentials = Credentials::new(user.clone(), secret.expose_secret().to_owned());
    let result = match login {
        Login::Password { .. } => connection.auth(mechanisms, &credentials).await,
        Login::AccessToken { .. } => {
            let command = Auth::new(Mechanism::Xoauth2, credentials, None);
            let command = command.map_err(|error| convert(&error))?;
            match connection.command(command).await {
                // Google explains a refusal in a challenge, and refuses after an empty answer.
                Ok(response) if response.has_code(334) => connection.command("\r\n").await,
                other => other,
            }
        }
    };
    match result {
        Ok(response) if response.is_positive() && !is_intermediate(&response) => Ok(()),
        Ok(_) => Err(SmtpError::InvalidResponse),
        Err(error) => Err(match convert(&error) {
            SmtpError::Refused(reply) => SmtpError::LoginRefused(reply),
            other => other,
        }),
    }
}

/// Asks how many bytes a message can have (RFC 1870). `lettre` does not keep that from the first
/// time, and it can depend on who has logged in. Asking again is always allowed.
async fn max_size(connection: &mut AsyncSmtpConnection) -> Result<Option<u64>> {
    let response = match connection.command(Ehlo::new(ClientId::default())).await {
        Ok(response) => response,
        // It can do without telling.
        Err(error) if error.status().is_some() => return Ok(None),
        Err(error) => return Err(convert(&error)),
    };
    let size = response.message().find_map(|line| {
        let (name, size) = line.split_once(' ')?;
        name.eq_ignore_ascii_case("SIZE").then_some(size)
    });
    // 0 means that there is no limit.
    Ok(size
        .and_then(|size| size.trim().parse().ok())
        .filter(|&size| size > 0))
}

fn is_intermediate(response: &Response) -> bool {
    response.code().severity == Severity::PositiveIntermediate
}

/// A connection that is logged in. Dropping it closes the connection.
pub struct SmtpSession {
    connection: AsyncSmtpConnection,
    max_size: Option<u64>,
    timeouts: SmtpTimeouts,
}

/// A server that has agreed to take a message, and waits for it. Dropping this ends the connection
/// without sending anything.
pub struct ReadySession(SmtpSession);

impl SmtpSession {
    /// The largest message that the server takes, in bytes, if it has said so.
    pub fn max_size(&self) -> Option<u64> {
        self.max_size
    }

    /// Announces a message of `size` bytes. Nothing of it is sent yet, so an error never means that
    /// somebody has got it. If the server does not accept some of the recipients, nobody will get
    /// it.
    pub async fn announce(
        mut self,
        sender: &str,
        recipients: &[String],
        size: usize,
    ) -> std::result::Result<ReadySession, SendError> {
        let mut parameters = Vec::new();
        if let Some(max_size) = self.max_size {
            if size as u64 > max_size {
                self.quit().await;
                return Err(SmtpError::TooLarge.into());
            }
            // So that it can refuse before it gets everything, for example if a mailbox is full.
            parameters.push(MailParameter::Size(size));
        }
        let parse = |address: &str| {
            let address = address.parse::<Address>();
            address.map_err(|_| SmtpError::Unsupported("an address"))
        };
        let mail = Mail::new(Some(parse(sender)?), parameters);
        self.command(mail, Severity::PositiveCompletion).await?;
        let mut rejections = Vec::new();
        for recipient in recipients {
            let command = Rcpt::new(parse(recipient)?, Vec::new());
            let result = self.command(command, Severity::PositiveCompletion).await;
            let (reply, is_permanent) = match result {
                Ok(()) => continue,
                Err(SmtpError::Refused(reply)) => (reply, true),
                Err(SmtpError::Unavailable(reply)) => (reply, false),
                // It said why before it hung up.
                Err(_) if !rejections.is_empty() => break,
                Err(error) => return Err(error.into()),
            };
            rejections.push(Rejection {
                address: recipient.clone(),
                reply,
                is_permanent,
            });
        }
        if !rejections.is_empty() {
            self.quit().await;
            return Err(SendError::Recipients(rejections));
        }
        self.command(Data, Severity::PositiveIntermediate).await?;
        Ok(ReadySession(self))
    }

    async fn command(&mut self, command: impl fmt::Display, expected: Severity) -> Result<()> {
        let response = timeout(self.timeouts.command, self.connection.command(command))
            .await
            .map_err(|_| SmtpError::TimedOut)?
            .map_err(|error| convert(&error))?;
        if response.code().severity == expected {
            Ok(())
        } else {
            Err(SmtpError::InvalidResponse)
        }
    }

    /// Ends the connection politely.
    pub async fn quit(mut self) {
        let _ = timeout(REASON_TIMEOUT, self.connection.command(Quit)).await;
    }
}

impl ReadySession {
    /// Sends a message, whose lines must end with CRLF. The result is only
    /// [unknown](SendError::Unknown) if the end of the message was sent, or tried to.
    pub async fn send(self, message: &[u8]) -> std::result::Result<SmtpSession, SendError> {
        let Self(mut session) = self;
        // `lettre` asks for the next part after the one before was written, and writes the end of
        // the message after there are no more.
        let asked = Arc::new(AtomicU32::new(0));
        let last = u32::try_from(message.len().div_ceil(PART)).unwrap_or(u32::MAX - 1) + 1;
        let mut parts = message.chunks(PART);
        let counter = Arc::clone(&asked);
        let parts = std::iter::from_fn(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            parts.next()
        });
        let timeouts = session.timeouts;
        let result = {
            let send = session.connection.message_iter(parts);
            watch(send, || {
                let asked = asked.load(Ordering::Relaxed);
                let limit = if asked == last {
                    timeouts.delivery
                } else {
                    timeouts.command
                };
                (asked, limit)
            })
            .await
        };
        let has_ended = asked.load(Ordering::Relaxed) >= last;
        let error = match result {
            Some(Ok(response)) if response.code().severity == Severity::PositiveCompletion => {
                return Ok(session);
            }
            Some(Ok(_)) => SmtpError::InvalidResponse,
            Some(Err(error)) => convert(&error),
            None => SmtpError::TimedOut,
        };
        match error {
            // The server has decided.
            SmtpError::Refused(_) | SmtpError::Unavailable(_) => Err(error.into()),
            _ if has_ended => Err(SendError::Unknown(error)),
            SmtpError::TimedOut => Err(error.into()),
            _ => {
                // Servers may hang up within a message that they do not want, after saying why.
                let reason = timeout(REASON_TIMEOUT, session.connection.read_response()).await;
                Err(SendError::NotSent(match reason {
                    Ok(Err(reason)) if reason.status().is_some() => convert(&reason),
                    _ => error,
                }))
            }
        }
    }
}

/// Waits for `work` as long as it gets on. `progress` returns something that changes then, and how
/// long to wait for the next change. Returns `None` if it takes longer.
async fn watch<T>(
    work: impl Future<Output = T>,
    progress: impl Fn() -> (u32, Duration),
) -> Option<T> {
    let mut work = pin!(work);
    loop {
        let (before, limit) = progress();
        tokio::select! {
            result = &mut work => return Some(result),
            () = sleep(limit) => {}
        }
        if progress().0 == before {
            return None;
        }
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
    // `lettre` calls it an invalid answer if the connection ends before there is one.
    let has_ended = error.source().map(ToString::to_string);
    if error.is_response() && has_ended.as_deref() == Some("incomplete response") {
        return SmtpError::Network("the connection was closed".to_owned());
    }
    if error.is_response() || error.is_client() {
        SmtpError::InvalidResponse
    } else {
        SmtpError::Network("the connection failed".to_owned())
    }
}
