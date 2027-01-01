//! OAuth login with PKCE and a local callback, and token refresh. Errors and logs never contain
//! codes, tokens, addresses or text written by the server.

mod callback;

use std::{
    fmt, io,
    time::{Duration, SystemTime},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use oauth2::{
    AuthUrl, AuthorizationCode, Client, ClientId, ClientSecret, CsrfToken, EndpointNotSet,
    EndpointSet, ExtraTokenFields, HttpRequest, HttpResponse, PkceCodeChallenge, PkceCodeVerifier,
    RedirectUrl, RefreshToken, RequestTokenError, Scope, StandardRevocableToken,
    StandardTokenResponse, TokenResponse as _, TokenUrl,
    basic::{
        BasicErrorResponse, BasicRevocationErrorResponse, BasicTokenIntrospectionResponse,
        BasicTokenType,
    },
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crate::ErrorKind;

/// The port of the callback address that is registered with Google and Microsoft.
pub const DEFAULT_REDIRECT_PORT: u16 = 8765;

/// How long the user has to finish logging in. The codes expire within minutes anyway.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Used if the server does not say how long a token is valid.
const DEFAULT_LIFETIME: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("the authorization server cannot be reached: {0}")]
    Network(String),
    #[error("the authorization server is temporarily unavailable (HTTP status {0})")]
    Unavailable(u16),
    /// The server refused a token request.
    #[error("the authorization server refused the request: {0}")]
    Rejected(String),
    /// The user cancelled, or the server refused to let them log in.
    #[error("the login was not authorized: {0}")]
    Denied(String),
    #[error("the login was not completed in time")]
    TimedOut,
    #[error("access to mail was not granted")]
    MailScopeMissing,
    #[error("the authorization server sent an incomplete or malformed response")]
    InvalidResponse,
    #[error("the OAuth client is not configured correctly: {0}")]
    InvalidConfig(String),
    #[error("cannot listen for the login result on port {port}: {}", .error.kind())]
    Listen { port: u16, error: io::Error },
}

impl OAuthError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Network(_) | Self::Unavailable(_) | Self::Listen { .. } => ErrorKind::Retry,
            Self::Rejected(code) => match code.as_str() {
                "invalid_grant"
                | "interaction_required"
                | "login_required"
                | "consent_required" => ErrorKind::LoginRequired,
                "temporarily_unavailable" | "server_error" => ErrorKind::Retry,
                _ => ErrorKind::Permanent,
            },
            Self::Denied(_) | Self::TimedOut | Self::MailScopeMissing => ErrorKind::LoginRequired,
            Self::InvalidResponse | Self::InvalidConfig(_) => ErrorKind::Permanent,
        }
    }
}

/// Those of RFC 6749, OpenID Connect and what Microsoft adds.
const ERROR_CODES: [&str; 18] = [
    "access_denied",
    "account_selection_required",
    "consent_required",
    "interaction_required",
    "invalid_client",
    "invalid_grant",
    "invalid_request",
    "invalid_resource",
    "invalid_scope",
    "login_required",
    "org_internal",
    "server_error",
    "temporarily_unavailable",
    "unauthorized_client",
    "unsupported_grant_type",
    "unsupported_response_type",
    "deleted_client",
    "admin_policy_enforced",
];

/// Keeps a known error code and drops anything else a server may put there.
fn error_code(code: &str) -> String {
    let known = ERROR_CODES.into_iter().find(|known| *known == code);
    known.unwrap_or("unknown").to_owned()
}

/// The endpoints and requirements of an authorization server.
#[derive(Clone, Debug)]
pub struct OAuthServer {
    pub auth_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    /// A scope that the user can deselect, but without which the login is useless.
    pub mail_scope: Option<String>,
    pub extra_params: Vec<(String, String)>,
}

impl OAuthServer {
    pub fn google() -> Self {
        const MAIL: &str = "https://mail.google.com/";
        Self {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
            token_url: "https://oauth2.googleapis.com/token".to_owned(),
            scopes: strings([
                "openid",
                "https://www.googleapis.com/auth/userinfo.email",
                MAIL,
            ]),
            mail_scope: Some(MAIL.to_owned()),
            // Asks for a refresh token. Google may send one without this, but does not promise it.
            extra_params: pairs([("access_type", "offline"), ("prompt", "consent")]),
        }
    }

    /// Only says who the user is. Nobody gets access to mail with it.
    pub fn google_identity() -> Self {
        let google = Self::google();
        Self {
            scopes: strings(["openid", "https://www.googleapis.com/auth/userinfo.email"]),
            mail_scope: None,
            extra_params: pairs([("prompt", "select_account")]),
            ..google
        }
    }

    pub fn microsoft() -> Self {
        const BASE: &str = "https://login.microsoftonline.com/common/oauth2/v2.0";
        Self {
            auth_url: format!("{BASE}/authorize"),
            token_url: format!("{BASE}/token"),
            scopes: strings([
                "openid",
                "email",
                "profile",
                "offline_access",
                "https://outlook.office.com/IMAP.AccessAsUser.All",
                "https://outlook.office.com/SMTP.Send",
            ]),
            // Microsoft does not let users deselect single scopes.
            mail_scope: None,
            extra_params: pairs([("prompt", "select_account")]),
        }
    }
}

fn strings<const N: usize>(values: [&str; N]) -> Vec<String> {
    values.map(str::to_owned).to_vec()
}

fn pairs<const N: usize>(values: [(&str, &str); N]) -> Vec<(String, String)> {
    values
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .to_vec()
}

pub struct Tokens {
    pub access: SecretString,
    /// A refresh only returns one if it replaces the previous one. After a login it is in
    /// [`Authorization::refresh`] instead.
    pub refresh: Option<SecretString>,
    pub expires_at: SystemTime,
}

/// Who logged in, according to the authorization server.
#[derive(Clone)]
pub struct Identity {
    pub email: String,
    /// The user name for IMAP and SMTP. At Microsoft it can differ from the address.
    pub login_name: String,
}

pub struct Authorization {
    pub tokens: Tokens,
    pub refresh: SecretString,
    pub identity: Identity,
}

/// What proves to another server who logged in. Nothing else is kept of such a login.
pub struct IdentityProof {
    /// As the authorization server has signed it.
    pub id_token: SecretString,
    /// The ID token can name its hash.
    pub access_token: SecretString,
    /// The ID token has its SHA-256 as lowercase hexadecimal digits.
    pub nonce: SecretString,
}

/// The fields of a token response that the `oauth2` crate does not know.
#[derive(Clone, Deserialize, Serialize)]
struct IdToken {
    id_token: Option<String>,
}

impl fmt::Debug for IdToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IdToken(..)")
    }
}

impl ExtraTokenFields for IdToken {}

type TokenResponse = StandardTokenResponse<IdToken, BasicTokenType>;

type ConfiguredClient = Client<
    BasicErrorResponse,
    TokenResponse,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    BasicRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointSet,
>;

/// This application, as registered with one authorization server.
#[derive(Clone)]
pub struct OAuthClient {
    client: ConfiguredClient,
    http: reqwest::Client,
    server: OAuthServer,
    redirect_port: u16,
}

impl OAuthClient {
    /// `redirect_port` 0 picks a free port.
    pub fn new(
        server: OAuthServer,
        client_id: String,
        client_secret: Option<SecretString>,
        redirect_port: u16,
    ) -> Result<Self, OAuthError> {
        let invalid = |what: &str| OAuthError::InvalidConfig(what.to_owned());
        let mut client = Client::new(ClientId::new(client_id))
            .set_auth_uri(AuthUrl::new(server.auth_url.clone()).map_err(|_| invalid("auth URL"))?)
            .set_token_uri(
                TokenUrl::new(server.token_url.clone()).map_err(|_| invalid("token URL"))?,
            );
        if let Some(secret) = client_secret {
            client = client.set_client_secret(ClientSecret::new(secret.expose_secret().to_owned()));
        }
        let http = reqwest::Client::builder()
            // A redirect could send the code or the refresh token to another server.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| invalid("HTTP client"))?;
        Ok(Self {
            client,
            http,
            server,
            redirect_port,
        })
    }

    /// Starts to listen for the result of a login. The user then has to open [`PendingLogin::url`]
    /// in a browser.
    pub async fn start_login(&self, login_hint: Option<&str>) -> Result<PendingLogin, OAuthError> {
        self.start(login_hint.map(|hint| ("login_hint", hint)))
            .await
    }

    /// Like [`OAuthClient::start_login`], but only to find out who the user is.
    pub async fn start_identity_login(&self) -> Result<PendingIdentityLogin, OAuthError> {
        let nonce = CsrfToken::new_random_len(32).into_secret();
        let pending = self.start(Some(("nonce", &*hash(&nonce)))).await?;
        Ok(PendingIdentityLogin {
            pending,
            nonce: nonce.into(),
        })
    }

    async fn start(&self, parameter: Option<(&str, &str)>) -> Result<PendingLogin, OAuthError> {
        let listen_error = |error| OAuthError::Listen {
            port: self.redirect_port,
            error,
        };
        let listener = TcpListener::bind(("127.0.0.1", self.redirect_port))
            .await
            .map_err(listen_error)?;
        let port = listener.local_addr().map_err(listen_error)?.port();
        let redirect = RedirectUrl::new(format!("http://localhost:{port}/callback"))
            .map_err(|_| OAuthError::InvalidConfig("redirect URL".to_owned()))?;

        let client = Self {
            client: self.client.clone().set_redirect_uri(redirect),
            ..self.clone()
        };
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .client
            .authorize_url(CsrfToken::new_random)
            .set_pkce_challenge(challenge)
            .add_scopes(self.server.scopes.iter().cloned().map(Scope::new));
        for (key, value) in &self.server.extra_params {
            request = request.add_extra_param(key, value);
        }
        if let Some((key, value)) = parameter {
            request = request.add_extra_param(key, value);
        }
        let (url, state) = request.url();
        Ok(PendingLogin {
            url: url.to_string(),
            client,
            listener,
            state,
            verifier,
        })
    }

    pub async fn refresh(&self, refresh_token: &SecretString) -> Result<Tokens, OAuthError> {
        let token = RefreshToken::new(refresh_token.expose_secret().to_owned());
        let requested_at = SystemTime::now();
        let response = self
            .client
            .exchange_refresh_token(&token)
            .request_async(&|request| send(self.http.clone(), request))
            .await
            .map_err(convert_error)?;
        Ok(tokens(&response, requested_at))
    }
}

/// A login that waits for the user.
pub struct PendingLogin {
    url: String,
    client: OAuthClient,
    listener: TcpListener,
    state: CsrfToken,
    verifier: PkceCodeVerifier,
}

impl PendingLogin {
    /// The address the user has to open. Do not log it.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Waits for the user to log in. Dropping the future cancels the login.
    pub async fn finish(self) -> Result<Authorization, OAuthError> {
        let (response, requested_at) = self.exchange().await?;
        let mut tokens = tokens(&response, requested_at);
        Ok(Authorization {
            refresh: tokens.refresh.take().ok_or(OAuthError::InvalidResponse)?,
            identity: response
                .extra_fields()
                .id_token
                .as_deref()
                .and_then(identity)
                .ok_or(OAuthError::InvalidResponse)?,
            tokens,
        })
    }

    /// Waits for the code and gets the tokens for it. Nothing listens on the port anymore then.
    async fn exchange(self) -> Result<(TokenResponse, SystemTime), OAuthError> {
        let code = tokio::time::timeout(
            LOGIN_TIMEOUT,
            callback::receive_code(self.listener, self.state.secret()),
        )
        .await
        .map_err(|_| OAuthError::TimedOut)??;

        let requested_at = SystemTime::now();
        let response = self
            .client
            .client
            .exchange_code(AuthorizationCode::new(code))
            .set_pkce_verifier(self.verifier)
            .request_async(&|request| send(self.client.http.clone(), request))
            .await
            .map_err(convert_error)?;

        // A server that leaves the scopes out granted all of them.
        if let (Some(required), Some(granted)) = (&self.client.server.mail_scope, response.scopes())
            && !granted.iter().any(|scope| scope.as_str() == required)
        {
            return Err(OAuthError::MailScopeMissing);
        }
        Ok((response, requested_at))
    }
}

/// A login that waits for the user, and only tells who they are.
pub struct PendingIdentityLogin {
    pending: PendingLogin,
    nonce: SecretString,
}

impl PendingIdentityLogin {
    /// The address the user has to open. Do not log it.
    pub fn url(&self) -> &str {
        self.pending.url()
    }

    /// Waits for the user to log in. Dropping the future cancels the login. A refresh token is
    /// neither needed nor kept.
    pub async fn finish(self) -> Result<IdentityProof, OAuthError> {
        let (response, _) = self.pending.exchange().await?;
        let id_token = response.extra_fields().id_token.as_deref();
        let id_token = id_token.ok_or(OAuthError::InvalidResponse)?;
        #[derive(Deserialize)]
        struct Claims {
            nonce: String,
        }
        let claims: Claims = claims(id_token).ok_or(OAuthError::InvalidResponse)?;
        // Otherwise it is from another login.
        if claims.nonce != hash(self.nonce.expose_secret()) {
            return Err(OAuthError::InvalidResponse);
        }
        Ok(IdentityProof {
            id_token: id_token.into(),
            access_token: response.access_token().secret().as_str().into(),
            nonce: self.nonce,
        })
    }
}

/// The SHA-256 as lowercase hexadecimal digits.
fn hash(text: &str) -> String {
    let digest = Sha256::digest(text);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn tokens(response: &TokenResponse, requested_at: SystemTime) -> Tokens {
    let secret = |value: &String| SecretString::from(value.clone());
    Tokens {
        access: secret(response.access_token().secret()),
        refresh: response.refresh_token().map(|token| secret(token.secret())),
        expires_at: requested_at + response.expires_in().unwrap_or(DEFAULT_LIFETIME),
    }
}

/// Reads an ID token. The signature is not checked, which OpenID Connect allows for a token that
/// comes directly from the token endpoint over TLS.
fn claims<T: DeserializeOwned>(id_token: &str) -> Option<T> {
    let payload = URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
    serde_json::from_slice(&payload).ok()
}

fn identity(id_token: &str) -> Option<Identity> {
    #[derive(Deserialize)]
    struct Claims {
        email: Option<String>,
        preferred_username: Option<String>,
    }
    let claims: Claims = claims(id_token)?;
    // Microsoft also allows phone numbers as user names, and does not always know an address.
    let address = |claim: Option<String>| claim.filter(|value| value.contains('@'));
    let email = address(claims.email);
    let user_name = address(claims.preferred_username);
    Some(Identity {
        login_name: user_name.clone().or_else(|| email.clone())?,
        email: email.or(user_name)?,
    })
}

async fn send(client: reqwest::Client, request: HttpRequest) -> Result<HttpResponse, OAuthError> {
    let network = |error: reqwest::Error| OAuthError::Network(describe(&error));
    let response = client
        .execute(request.try_into().map_err(network)?)
        .await
        .map_err(network)?;
    let status = response.status();
    // Such responses often come from a proxy and are not JSON, so handle them before parsing.
    if status.is_server_error() || matches!(status.as_u16(), 408 | 429) {
        return Err(OAuthError::Unavailable(status.as_u16()));
    }
    let headers = response.headers().clone();
    let body = response.bytes().await.map_err(network)?;
    let mut converted = HttpResponse::new(body.to_vec());
    *converted.status_mut() = status;
    *converted.headers_mut() = headers;
    Ok(converted)
}

/// Does not use the texts of `reqwest`, which can name servers and proxies.
fn describe(error: &reqwest::Error) -> String {
    let what = if error.is_timeout() {
        "it did not answer in time"
    } else if error.is_connect() {
        "the connection failed"
    } else {
        "the request failed"
    };
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        if let Some(cause) = cause.downcast_ref::<io::Error>() {
            return format!("{what} ({})", cause.kind());
        }
        source = cause.source();
    }
    what.to_owned()
}

fn convert_error(error: RequestTokenError<OAuthError, BasicErrorResponse>) -> OAuthError {
    match error {
        RequestTokenError::Request(error) => error,
        RequestTokenError::ServerResponse(response) => {
            OAuthError::Rejected(error_code(response.error().as_ref()))
        }
        // These contain the response, and with it possibly tokens.
        RequestTokenError::Parse(..) | RequestTokenError::Other(_) => OAuthError::InvalidResponse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_token(claims: &str) -> String {
        format!("e30.{}.signature", URL_SAFE_NO_PAD.encode(claims))
    }

    #[test]
    fn identity_prefers_the_user_name_for_logging_in() {
        for (claims, email, login_name) in [
            (r#"{"email":"a@x.com"}"#, "a@x.com", "a@x.com"),
            (
                r#"{"email":"a@x.com","preferred_username":"b@x.com"}"#,
                "a@x.com",
                "b@x.com",
            ),
            (r#"{"preferred_username":"b@x.com"}"#, "b@x.com", "b@x.com"),
            (
                r#"{"email":"a@x.com","preferred_username":"+491234"}"#,
                "a@x.com",
                "a@x.com",
            ),
        ] {
            let identity = identity(&id_token(claims)).unwrap();
            assert_eq!(identity.email, email);
            assert_eq!(identity.login_name, login_name);
        }
    }

    #[test]
    fn unusable_id_tokens_are_rejected() {
        for token in ["", "a.b", "a.%%%.c", &id_token("{}"), &id_token("nonsense")] {
            assert!(identity(token).is_none(), "{token}");
        }
    }

    #[test]
    fn error_codes_cannot_carry_free_text() {
        assert_eq!(error_code("invalid_grant"), "invalid_grant");
        for text in ["", "user a@example.com is unknown", "Somebody"] {
            assert_eq!(error_code(text), "unknown");
        }
    }

    #[test]
    fn errors_are_classified() {
        for (code, kind) in [
            ("invalid_grant", ErrorKind::LoginRequired),
            ("interaction_required", ErrorKind::LoginRequired),
            ("temporarily_unavailable", ErrorKind::Retry),
            ("invalid_client", ErrorKind::Permanent),
        ] {
            assert_eq!(OAuthError::Rejected(code.to_owned()).kind(), kind);
        }
        assert_eq!(OAuthError::Unavailable(503).kind(), ErrorKind::Retry);
    }
}
