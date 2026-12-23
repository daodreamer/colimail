use std::{fmt, io};

use crate::ErrorKind;

/// Messages contain nothing that the server wrote, because that can include addresses. Use
/// [`Refusal::text`] to show it to the user.
#[derive(Debug, thiserror::Error)]
pub enum ImapError {
    #[error("the server cannot be reached: {0}")]
    Network(String),
    #[error("the server did not answer in time")]
    TimedOut,
    /// Also returned for every command after one that failed halfway or was cancelled.
    #[error("the connection was lost")]
    ConnectionLost,
    /// The server ended the session by itself, for example because there are too many.
    #[error("the server closed the connection ({0})")]
    Closed(Refusal),
    #[error("the certificate of the server is not trusted")]
    Certificate,
    #[error("the server refused the login ({0})")]
    LoginRefused(Refusal),
    /// The login failed for a reason that has nothing to do with the password or token.
    #[error("the server cannot log in anyone at the moment ({0})")]
    LoginUnavailable(Refusal),
    /// The server answered a command with NO or BAD.
    #[error("the server refused a command ({0})")]
    Refused(Refusal),
    #[error("the server sent something that is not valid IMAP")]
    InvalidResponse,
    #[error("the server does not support {0}")]
    Unsupported(&'static str),
    #[error("a name or password contains characters that cannot be sent")]
    InvalidInput,
    #[error("TLS cannot be set up: {0}")]
    TlsSetup(String),
}

impl ImapError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Network(_)
            | Self::TimedOut
            | Self::ConnectionLost
            | Self::Closed(_)
            | Self::LoginUnavailable(_) => ErrorKind::Retry,
            // Public networks with a login page cause this too, and it goes away by itself there.
            // No credentials have been sent at this point.
            Self::Certificate => ErrorKind::Retry,
            Self::LoginRefused(_) => ErrorKind::LoginRequired,
            Self::Refused(refusal) if refusal.is_temporary() => ErrorKind::Retry,
            Self::Refused(_)
            | Self::InvalidResponse
            | Self::Unsupported(_)
            | Self::InvalidInput
            | Self::TlsSetup(_) => ErrorKind::Permanent,
        }
    }

    /// Classifies an error that occurred while talking to the server.
    pub(super) fn from_io(error: &io::Error) -> Self {
        let rustls = error.get_ref().and_then(|error| error.downcast_ref());
        if let Some(rustls::Error::InvalidCertificate(_)) = rustls {
            return Self::Certificate;
        }
        match error.kind() {
            io::ErrorKind::TimedOut => Self::TimedOut,
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe => Self::ConnectionLost,
            // `async-imap` reports responses that it cannot parse like this, and quotes them.
            io::ErrorKind::Other => Self::InvalidResponse,
            kind => Self::Network(kind.to_string()),
        }
    }

    /// Classifies a command that could not be sent.
    pub(super) fn from_send(error: &async_imap::error::Error) -> Self {
        match error {
            async_imap::error::Error::Io(error) => Self::from_io(error),
            _ => Self::ConnectionLost,
        }
    }

    /// Classifies a failed login.
    pub(super) fn from_login(error: async_imap::error::Error) -> Self {
        use async_imap::error::Error;
        match error {
            Error::No(text) => {
                let refusal = Refusal::from_login_error(&text);
                if refusal.is_temporary() {
                    Self::LoginUnavailable(refusal)
                } else {
                    Self::LoginRefused(refusal)
                }
            }
            Error::Bad(text) => Self::Refused(Refusal::from_login_error(&text)),
            Error::Io(error) => Self::from_io(&error),
            Error::ConnectionLost => Self::ConnectionLost,
            Error::Validate(_) => Self::InvalidInput,
            _ => Self::InvalidResponse,
        }
    }
}

/// Why the server did not do something, in its own words.
#[derive(Clone, PartialEq, Eq)]
pub struct Refusal {
    code: Option<String>,
    text: String,
}

impl Refusal {
    /// `code` is the code that the parser recognized. It leaves others in the text.
    pub(super) fn new(code: Option<&str>, text: &str) -> Self {
        let in_text = || {
            let (code, rest) = text.strip_prefix('[')?.split_once(']')?;
            let name = code.split(' ').next()?;
            let valid = |c: char| c.is_ascii_alphanumeric() || c == '-';
            let is_code = (1..=32).contains(&name.len()) && name.chars().all(valid);
            is_code.then(|| (name.to_ascii_uppercase(), rest.trim_start()))
        };
        match (code, in_text()) {
            (Some(code), _) => Self {
                code: Some(code.to_ascii_uppercase()),
                text: text.to_owned(),
            },
            (None, Some((code, rest))) => Self {
                code: Some(code),
                text: rest.to_owned(),
            },
            (None, None) => Self {
                code: None,
                text: text.to_owned(),
            },
        }
    }

    /// `async-imap` only returns the reason for a failed login as debug output of the form
    /// `code: Some(Alert), info: Some("text")`.
    fn from_login_error(debug: &str) -> Self {
        let (code, info) = debug.split_once(", info: ").unwrap_or(("", debug));
        let code = code
            .strip_prefix("code: Some(")
            .and_then(|code| code.split(['(', ')']).next());
        let text = info
            .strip_prefix("Some(\"")
            .and_then(|info| info.strip_suffix("\")"))
            .unwrap_or_default();
        Self::new(code, &text.replace("\\\"", "\"").replace("\\'", "'"))
    }

    /// The response code, such as `AUTHENTICATIONFAILED`.
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    /// The explanation of the server, for the user. It can contain addresses, so do not log it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the same request can succeed later. Without a code that says so, only phrases that
    /// providers are known to use count, because trying a wrong password again and again can get
    /// the account locked.
    fn is_temporary(&self) -> bool {
        const CODES: [&str; 4] = ["UNAVAILABLE", "INUSE", "LIMIT", "SERVERBUG"];
        const PHRASES: [&str; 4] = [
            "too many",
            "temporar",
            "try again later",
            "service unavailable",
        ];
        match self.code() {
            Some(code) if CODES.contains(&code) => true,
            // Gmail reports too many connections with ALERT.
            None | Some("ALERT") => {
                let text = self.text.to_ascii_lowercase();
                PHRASES.iter().any(|phrase| text.contains(phrase))
            }
            Some(_) => false,
        }
    }
}

/// Response codes that mean the same everywhere (RFC 3501, 5530 and extensions). Others could be
/// anything that a server puts into brackets.
const KNOWN_CODES: [&str; 40] = [
    "ALERT",
    "ALREADYEXISTS",
    "APPENDLIMIT",
    "AUTHENTICATIONFAILED",
    "AUTHORIZATIONFAILED",
    "BADCHARSET",
    "BADCOMPARATOR",
    "BADEVENT",
    "BADURL",
    "CANNOT",
    "CAPABILITY",
    "CLIENTBUG",
    "CLOSED",
    "COMPRESSIONACTIVE",
    "CONTACTADMIN",
    "CORRUPTION",
    "EXPIRED",
    "EXPUNGEISSUED",
    "HASCHILDREN",
    "INUSE",
    "LIMIT",
    "MAXCONVERTMESSAGES",
    "METADATA",
    "MODIFIED",
    "NONEXISTENT",
    "NOPERM",
    "NOTSAVED",
    "OVERQUOTA",
    "PARSE",
    "PRIVACYREQUIRED",
    "READ-ONLY",
    "READ-WRITE",
    "REFERRAL",
    "SERVERBUG",
    "THROTTLED",
    "TOOBIG",
    "TRYCREATE",
    "UNAVAILABLE",
    "UNKNOWN-CTE",
    "WEBALERT",
];

/// Only says what the server cannot have made up, because this goes into logs.
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.code() {
            Some(code) => KNOWN_CODES
                .into_iter()
                .find(|known| *known == code)
                .unwrap_or("unknown code"),
            None => "no code",
        })
    }
}

impl fmt::Debug for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Refusal({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_separated_from_the_text() {
        for (code, text, expected_code, expected_text) in [
            (
                None,
                "[AUTHENTICATIONFAILED] no",
                Some("AUTHENTICATIONFAILED"),
                "no",
            ),
            (None, "[unavailable]", Some("UNAVAILABLE"), ""),
            (None, "[a@example.com] no", None, "[a@example.com] no"),
            (None, "no", None, "no"),
            (Some("Alert"), "[x] no", Some("ALERT"), "[x] no"),
        ] {
            let refusal = Refusal::new(code, text);
            assert_eq!(refusal.code(), expected_code, "{text}");
            assert_eq!(refusal.text(), expected_text, "{text}");
        }
    }

    #[test]
    fn server_text_is_not_printed() {
        let refusal = Refusal::new(None, "[LIMIT] a@example.com has too many connections");
        let error = ImapError::Refused(refusal);
        assert_eq!(error.to_string(), "the server refused a command (LIMIT)");
        assert!(!format!("{error:?}").contains("example.com"));

        let error = ImapError::Refused(Refusal::new(None, "[SOMEBODY] no"));
        assert_eq!(
            format!("{error} {error:?}"),
            "the server refused a command (unknown code) Refused(Refusal(unknown code))"
        );
    }
}
