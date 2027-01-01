use mail_store::SecretError;

pub type Result<T> = std::result::Result<T, Error>;

/// Messages are for developers and logs, and contain no addresses, codes, tokens or text written by
/// the server. The interface translates [`Error::code`] instead.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the user server cannot be reached: {0}")]
    Unreachable(String),
    #[error("the user server is temporarily unavailable (HTTP status {0})")]
    Unavailable(u16),
    /// Also if somebody asks for a second code within a minute.
    #[error("there were too many requests to the user server")]
    TooManyRequests,
    #[error("the address is invalid")]
    InvalidAddress,
    /// The server does not say which of the two it is.
    #[error("the code is wrong or has expired")]
    CodeRejected,
    #[error("the user server could not send the message with the code")]
    MailNotSent,
    /// Another sign-in waits for the browser.
    #[error("a sign-in is already running")]
    AlreadyRunning,
    #[error("the sign-in was cancelled")]
    Cancelled,
    /// Nobody is signed in, or not anymore.
    #[error("the user is not signed in")]
    SignedOut,
    #[error("the user server refused the request: {0}")]
    Refused(&'static str),
    #[error("the user server sent an incomplete or malformed response")]
    InvalidResponse,
    #[error("requests to the user server cannot be made")]
    Setup,
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error("the application is shutting down")]
    ShuttingDown,
}

impl Error {
    /// A stable identifier for the interface.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable(_) | Self::Unavailable(_) => "sign_in_unreachable",
            Self::TooManyRequests => "sign_in_too_often",
            Self::InvalidAddress => "invalid_address",
            Self::CodeRejected => "sign_in_code_rejected",
            Self::MailNotSent => "sign_in_mail_not_sent",
            Self::AlreadyRunning => "user_sign_in_running",
            Self::Cancelled => "cancelled",
            Self::SignedOut => "signed_out",
            Self::Refused(_) | Self::InvalidResponse | Self::Setup => "sign_in_failed",
            Self::Secret(SecretError::Unavailable(_)) => "keyring_unavailable",
            Self::Secret(_) => "keyring_failed",
            Self::ShuttingDown => "shutting_down",
        }
    }
}
