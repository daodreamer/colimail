use std::{fmt, io, sync::Arc, time::Duration};

use async_imap::{
    Authenticator, Client,
    imap_proto::{Response, Status},
    types::UnsolicitedResponse,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls::pki_types::ServerName;
use secrecy::{ExposeSecret, SecretString};
use socket2::{SockRef, TcpKeepalive};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsConnector;

use super::{
    Capabilities, Connection, ImapError, Result,
    connection::{capability_names, refusal},
    patience::{Patience, PatientStream},
};
use crate::tls;

/// For each address of the server, so that a broken IPv6 route does not take up all the time.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest silence while an answer is due. Slow transfers are fine as long as data arrives.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// After this much silence, the operating system starts to check whether the other side is still
/// there. Nothing else would notice it while a connection waits in IDLE. It also keeps routers from
/// forgetting the connection.
const KEEPALIVE_AFTER: Duration = Duration::from_secs(60);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// TLS from the first byte.
    Implicit,
    /// Upgrades a plain connection before logging in.
    StartTls,
}

#[derive(Clone, Debug)]
pub struct ServerAddress {
    /// A host name, or an IP address without brackets.
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
}

#[derive(Clone, Debug)]
pub enum Login {
    Password {
        user: String,
        password: SecretString,
    },
    /// An OAuth access token, sent with XOAUTH2.
    AccessToken { user: String, token: SecretString },
}

pub(super) trait Io: AsyncRead + AsyncWrite + fmt::Debug + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + fmt::Debug + Send + Unpin> Io for T {}

pub(super) type Stream = Box<dyn Io>;

/// Opens connections that are logged in.
#[derive(Clone)]
pub struct Connector {
    tls: TlsConnector,
    answer_timeout: Duration,
}

impl Connector {
    /// Trusts the authorities that the operating system trusts.
    pub fn new() -> Result<Self> {
        Self::with_config(tls::client_config())
    }

    /// Also trusts `authority`, one or more PEM certificates. This is for test servers.
    pub fn trusting(authority: &str) -> Result<Self> {
        Self::with_config(tls::client_config_with_authority(authority))
    }

    fn with_config(
        config: std::result::Result<rustls::ClientConfig, rustls::Error>,
    ) -> Result<Self> {
        let config =
            config.map_err(|_| ImapError::TlsSetup("the certificates of the system".to_owned()))?;
        Ok(Self {
            tls: Arc::new(config).into(),
            answer_timeout: ANSWER_TIMEOUT,
        })
    }

    /// Changes how long the server may stay silent while an answer is due.
    #[must_use]
    pub fn answer_timeout(mut self, timeout: Duration) -> Self {
        self.answer_timeout = timeout;
        self
    }

    /// Connects and logs in. Dropping the future closes the connection.
    pub async fn connect(&self, server: &ServerAddress, login: &Login) -> Result<Connection> {
        let tcp = connect_tcp(server).await?;
        // Commands are small and sent one at a time, so waiting for more data only adds delay.
        tcp.set_nodelay(true)
            .map_err(|error| ImapError::from_io(&error))?;
        let keepalive = TcpKeepalive::new()
            .with_time(KEEPALIVE_AFTER)
            .with_interval(KEEPALIVE_INTERVAL);
        SockRef::from(&tcp)
            .set_tcp_keepalive(&keepalive)
            .map_err(|error| ImapError::from_io(&error))?;
        let patience = Patience::default();
        let stream = PatientStream::new(tcp, self.answer_timeout, patience.clone());
        let stream: Stream = Box::new(stream);

        let mut client = match server.tls {
            TlsMode::Implicit => {
                let mut client = Client::new(self.start_tls(server, stream).await?);
                read_greeting(&mut client).await?;
                client
            }
            TlsMode::StartTls => {
                let mut client = Client::new(stream);
                read_greeting(&mut client).await?;
                client
                    .run_command_and_check_ok("STARTTLS", None)
                    .await
                    .map_err(|error| match ImapError::from_login(error) {
                        ImapError::Refused(_) | ImapError::LoginRefused(_) => {
                            ImapError::Unsupported("STARTTLS")
                        }
                        other => other,
                    })?;
                // This discards everything that was received in plain text, so that an attacker
                // cannot slip in answers before the encryption starts.
                Client::new(self.start_tls(server, client.into_inner()).await?)
            }
        };
        let capabilities = capabilities(&mut client).await?;
        let session = match login {
            Login::Password { user, password } => {
                log_in_with_password(client, &capabilities, user, password.expose_secret()).await
            }
            Login::AccessToken { user, token } => {
                if !capabilities.has("AUTH=XOAUTH2") {
                    return Err(ImapError::Unsupported("XOAUTH2"));
                }
                // These characters separate the fields.
                if [user, token.expose_secret()]
                    .iter()
                    .any(|s| s.contains(char::is_control))
                {
                    return Err(ImapError::InvalidInput);
                }
                let token = token.expose_secret();
                let response = format!("user={user}\x01auth=Bearer {token}\x01\x01");
                authenticate(client, &capabilities, "XOAUTH2", response).await
            }
        }?;
        Connection::new(session, patience).await
    }

    async fn start_tls(&self, server: &ServerAddress, stream: Stream) -> Result<Stream> {
        let name = ServerName::try_from(server.host.clone())
            .map_err(|_| ImapError::Network("invalid host name".to_owned()))?;
        let stream = self.tls.connect(name, stream).await;
        match stream {
            Ok(stream) => Ok(Box::new(stream)),
            Err(error) => Err(match ImapError::from_io(&error) {
                ImapError::InvalidResponse => ImapError::Network("TLS failed".to_owned()),
                other => other,
            }),
        }
    }
}

type Session = async_imap::Session<Stream>;

async fn connect_tcp(server: &ServerAddress) -> Result<TcpStream> {
    let network = |error: io::Error| ImapError::Network(error.kind().to_string());
    let lookup = tokio::net::lookup_host((&*server.host, server.port));
    let addresses = timeout(CONNECT_TIMEOUT, lookup)
        .await
        .map_err(|_| ImapError::TimedOut)?
        .map_err(|_| ImapError::Network("the host name cannot be resolved".to_owned()))?;
    let mut result = Err(ImapError::Network("the host has no address".to_owned()));
    for address in addresses {
        result = match timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => Err(network(error)),
            Err(_) => Err(ImapError::TimedOut),
        };
    }
    result
}

async fn read_greeting(client: &mut Client<Stream>) -> Result<()> {
    let greeting = client
        .read_response()
        .await
        .map_err(|error| ImapError::from_io(&error))?
        .ok_or(ImapError::ConnectionLost)?;
    match greeting.parsed() {
        Response::Data { status, outcome } => match status {
            Status::Ok => Ok(()),
            Status::Bye => Err(ImapError::Closed(refusal(outcome))),
            // The server takes us for somebody who is already logged in. Nobody is, so without
            // TLS this is an attempt to get around it.
            _ => Err(ImapError::Unsupported("logging in")),
        },
        _ => Err(ImapError::InvalidResponse),
    }
}

async fn capabilities(client: &mut Client<Stream>) -> Result<Capabilities> {
    let (sender, responses) = async_channel::unbounded();
    client
        .run_command_and_check_ok("CAPABILITY", Some(sender))
        .await
        .map_err(|error| match ImapError::from_login(error) {
            ImapError::LoginRefused(refusal) => ImapError::Refused(refusal),
            other => other,
        })?;
    let mut names = Vec::new();
    while let Ok(response) = responses.try_recv() {
        if let UnsolicitedResponse::Other(response) = response
            && let Response::Capabilities(capabilities) = response.parsed()
        {
            names.extend(capability_names(capabilities));
        }
    }
    Ok(names.into_iter().collect())
}

async fn log_in_with_password(
    client: Client<Stream>,
    capabilities: &Capabilities,
    user: &str,
    password: &str,
) -> Result<Session> {
    if [user, password]
        .iter()
        .any(|s| s.contains(['\0', '\r', '\n']))
    {
        return Err(ImapError::InvalidInput);
    }
    // Unlike LOGIN, this is defined for characters outside ASCII.
    if capabilities.has("AUTH=PLAIN") {
        let response = format!("\0{user}\0{password}");
        return authenticate(client, capabilities, "PLAIN", response).await;
    }
    if capabilities.has("LOGINDISABLED") {
        return Err(ImapError::Unsupported("logging in with a password"));
    }
    let result = client.login(user, password).await;
    result.map_err(|(error, _)| ImapError::from_login(error))
}

/// Sends one response, and empty ones after that: XOAUTH2 explains a failure in a challenge that
/// has to be answered before the command ends.
struct SingleResponse(Option<String>);

impl Authenticator for SingleResponse {
    type Response = String;

    fn process(&mut self, _challenge: &[u8]) -> String {
        self.0.take().unwrap_or_default()
    }
}

async fn authenticate(
    client: Client<Stream>,
    capabilities: &Capabilities,
    mechanism: &str,
    response: String,
) -> Result<Session> {
    let result = if capabilities.has("SASL-IR") {
        let command = format!("{mechanism} {}", STANDARD.encode(response));
        client.authenticate(command, SingleResponse(None)).await
    } else {
        let authenticator = SingleResponse(Some(response));
        client.authenticate(mechanism, authenticator).await
    };
    result.map_err(|(error, _)| ImapError::from_login(error))
}
