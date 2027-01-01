//! The requests to the server that knows the users, which is a project at Supabase.

use std::{
    io,
    time::{Duration, SystemTime},
};

use mail_store::describe_io;
use reqwest::{Client, Method, StatusCode, redirect::Policy};
use secrecy::ExposeSecret;
use serde::Deserialize;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::{Error, GoogleLogin, Result, Session, unix_seconds};

/// Both are public. What a user may do is decided by the server.
const LIVE_URL: &str = "https://pklsprzthaupazkkspwe.supabase.co";
const LIVE_KEY: &str = "sb_publishable_w3_wCx2YeqKL4gpVqLtC6A_8PqbxEGX";

/// Errors have another format without it.
const API_VERSION: (&str, &str) = ("x-supabase-api-version", "2024-01-01");

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Used if the server does not say how long a token is valid.
const DEFAULT_LIFETIME: u64 = 60 * 60;

/// The codes with which the server says that a session is over. Everything else can have other
/// reasons, such as a proxy or a mistake in the settings of the server.
const SESSION_IS_OVER: [&str; 7] = [
    "refresh_token_already_used",
    "refresh_token_not_found",
    "session_expired",
    "session_not_found",
    "user_banned",
    "user_not_found",
    // For a refresh token that it has never issued.
    "validation_failed",
];

/// More codes that can be in the log.
const OTHER_CODES: [&str; 19] = [
    // No permission for a function of the database.
    "42501",
    // There is no such function, or the token is not accepted.
    "PGRST202",
    "PGRST301",
    "PGRST303",
    "bad_json",
    "bad_jwt",
    "email_address_invalid",
    "email_address_not_authorized",
    "email_provider_disabled",
    "no_authorization",
    "otp_disabled",
    "otp_expired",
    "over_email_send_rate_limit",
    "over_request_rate_limit",
    "provider_disabled",
    "provider_email_needs_verification",
    "request_timeout",
    "signup_disabled",
    "unexpected_failure",
];

/// Keeps a known code and drops anything else a server may put there.
fn known(code: &str) -> &'static str {
    let mut codes = SESSION_IS_OVER.into_iter().chain(OTHER_CODES);
    codes.find(|known| *known == code).unwrap_or("unknown")
}

/// Why there is no usable answer.
enum Failure {
    Error(Error),
    Status(StatusCode, &'static str),
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Error(error) => error,
            Failure::Status(StatusCode::TOO_MANY_REQUESTS, _) => Self::TooManyRequests,
            Failure::Status(status, _)
                if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT =>
            {
                Self::Unavailable(status.as_u16())
            }
            Failure::Status(_, code) => Self::Refused(code),
        }
    }
}

/// A new session, and the language in which the server writes to the user, if it knows one.
pub(crate) struct SignedIn {
    pub session: Session,
    pub language: Option<String>,
}

/// Where the users are.
#[derive(Clone)]
pub struct Server {
    url: String,
    key: String,
}

impl Server {
    /// The one that the released application uses. Tests must never use it.
    pub fn live() -> Self {
        Self::new(LIVE_URL, LIVE_KEY)
    }

    pub fn new(url: &str, key: &str) -> Self {
        Self {
            url: url.trim_end_matches('/').to_owned(),
            key: key.to_owned(),
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub(crate) async fn send_code(&self, email: &str, language: &str) -> Result<()> {
        let body = json!({"email": email, "create_user": true, "data": {"lang": language}});
        match self.post("/auth/v1/otp", None, &body).await {
            Ok(_) => Ok(()),
            Err(Failure::Status(_, "validation_failed" | "email_address_invalid")) => {
                Err(Error::InvalidAddress)
            }
            // The only thing that it has to do.
            Err(Failure::Status(_, "unexpected_failure" | "email_address_not_authorized")) => {
                Err(Error::MailNotSent)
            }
            Err(failure) => Err(failure.into()),
        }
    }

    pub(crate) async fn check_code(&self, email: &str, code: &str) -> Result<SignedIn> {
        let body = json!({"type": "email", "email": email, "token": code});
        match self.session("/auth/v1/verify", &body).await {
            Err(Failure::Status(_, "otp_expired")) => Err(Error::CodeRejected),
            result => Ok(result?),
        }
    }

    pub(crate) async fn check_google(&self, login: &GoogleLogin) -> Result<SignedIn> {
        let body = json!({
            "provider": "google",
            "id_token": login.id_token.expose_secret(),
            "access_token": login.access_token.expose_secret(),
            "nonce": login.nonce.expose_secret(),
        });
        let path = "/auth/v1/token?grant_type=id_token";
        Ok(self.session(path, &body).await?)
    }

    /// Fails with [`Error::SignedOut`] only if the server says that the session is over.
    pub(crate) async fn refresh(&self, token: &str) -> Result<Session> {
        let body = json!({"refresh_token": token});
        let path = "/auth/v1/token?grant_type=refresh_token";
        match self.session(path, &body).await {
            Err(Failure::Status(status, code))
                if status.is_client_error() && SESSION_IS_OVER.contains(&code) =>
            {
                Err(Error::SignedOut)
            }
            result => Ok(result?.session),
        }
    }

    /// Sets the language of the messages to the user. The one in [`Server::send_code`] only counts for
    /// new users.
    pub(crate) async fn set_language(&self, access: &str, language: &str) -> Result<()> {
        let body = json!({"data": {"lang": language}});
        self.send(Method::PUT, "/auth/v1/user", Some(access), &body)
            .await?;
        Ok(())
    }

    /// Ends the session that the token belongs to, but not those on other computers.
    pub(crate) async fn end(&self, access: &str) -> Result<()> {
        let path = "/auth/v1/logout?scope=local";
        self.post(path, Some(access), &json!({})).await?;
        Ok(())
    }

    /// Returns whether the server has accepted the token. It also accepts that of a user who is deleted
    /// already, until it expires.
    pub(crate) async fn delete_user(&self, access: &str) -> Result<bool> {
        let path = "/rest/v1/rpc/delete_my_account";
        match self.post(path, Some(access), &json!({})).await {
            Ok(_) => Ok(true),
            Err(Failure::Status(StatusCode::UNAUTHORIZED, _)) => Ok(false),
            Err(failure) => Err(failure.into()),
        }
    }

    async fn session(&self, path: &str, body: &Value) -> std::result::Result<SignedIn, Failure> {
        #[derive(Deserialize)]
        struct Answer {
            access_token: Zeroizing<String>,
            refresh_token: Zeroizing<String>,
            expires_in: Option<u64>,
            user: User,
        }
        #[derive(Deserialize)]
        struct User {
            id: String,
            email: String,
            /// Users can write anything into it.
            #[serde(default)]
            user_metadata: Value,
        }
        let requested_at = SystemTime::now();
        let answer = self.post(path, None, body).await?;
        // The message of the parser can quote the answer.
        let invalid = || Failure::Error(Error::InvalidResponse);
        let answer: Answer = serde_json::from_slice(&answer).map_err(|_| invalid())?;
        if answer.access_token.is_empty() || answer.refresh_token.is_empty() {
            return Err(invalid());
        }
        // Not `expires_at`, because the clock of this computer can be wrong.
        let lifetime = answer.expires_in.unwrap_or(DEFAULT_LIFETIME);
        let expires_at = unix_seconds(requested_at).saturating_add_unsigned(lifetime);
        let language = answer.user.user_metadata["lang"].as_str();
        Ok(SignedIn {
            language: language.map(str::to_owned),
            session: Session {
                access_token: answer.access_token,
                refresh_token: answer.refresh_token,
                expires_at,
                user_id: answer.user.id,
                email: answer.user.email,
            },
        })
    }

    async fn post(
        &self,
        path: &str,
        bearer: Option<&str>,
        body: &Value,
    ) -> std::result::Result<Zeroizing<Vec<u8>>, Failure> {
        self.send(Method::POST, path, bearer, body).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        body: &Value,
    ) -> std::result::Result<Zeroizing<Vec<u8>>, Failure> {
        let unreachable = |error: reqwest::Error| {
            Failure::Error(if error.is_builder() {
                Error::Setup
            } else {
                Error::Unreachable(describe(&error))
            })
        };
        // There are few requests, so each can use the proxy that the system has by then.
        let client = Client::builder()
            // A redirect could send tokens to another server.
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| Failure::Error(Error::Setup))?;
        let mut request = client
            .request(method, format!("{}{path}", self.url))
            .header("apikey", &self.key)
            .header(API_VERSION.0, API_VERSION.1)
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(token) = bearer {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status();
        let answer = Zeroizing::new(response.bytes().await.map_err(unreachable)?.to_vec());
        if status.is_success() {
            return Ok(answer);
        }
        let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
        Err(Failure::Status(
            status,
            known(answer["code"].as_str().unwrap_or_default()),
        ))
    }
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
            return format!("{what}, {}", describe_io(cause));
        }
        source = cause.source();
    }
    what.to_owned()
}
