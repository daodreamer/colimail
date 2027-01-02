use mail_proto::{
    ErrorKind, imap::ImapError, oauth::OAuthError, smtp::SmtpError, unsubscribe::UnsubscribeError,
};
use mail_store::{
    Error as StoreError, SecretError, accounts::Provider, describe_io, folder_changes::Problem,
    rusqlite,
};

pub type Result<T> = std::result::Result<T, Error>;

/// Messages are for developers and logs, and contain no addresses or secrets. The interface
/// translates [`Error::code`] instead.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// This provider or one of its servers was combined with a password.
    #[error("{} accounts can only be added with OAuth", .0.as_str())]
    OAuthRequired(Provider),
    #[error("{} accounts cannot be added with OAuth", .0.as_str())]
    OAuthUnsupported(Provider),
    #[error("no OAuth client is configured for {}", .0.as_str())]
    OAuthNotConfigured(Provider),
    #[error("the OAuth credentials file is invalid: {0}")]
    OAuthCredentialsFile(String),
    #[error(transparent)]
    OAuth(#[from] OAuthError),
    #[error(transparent)]
    Imap(#[from] ImapError),
    #[error(transparent)]
    Smtp(#[from] SmtpError),
    /// The server gave a folder new UIDs while it was being synced. The next sync starts it over.
    #[error("the folder was reset by the server")]
    FolderReset,
    #[error("the address is invalid")]
    InvalidAddress,
    #[error("the user name is invalid")]
    InvalidLoginName,
    #[error("the server name is invalid")]
    InvalidServer,
    #[error("the password is empty")]
    EmptyPassword,
    /// The user has to enter it again: the saved one is missing, or was meant for another server.
    #[error("the password has to be entered again")]
    PasswordNeeded,
    #[error("there already is an account with this address")]
    DuplicateAccount,
    #[error("the account does not exist")]
    AccountNotFound,
    /// The message was deleted, here or on the server.
    #[error("the message does not exist")]
    MessageNotFound,
    /// It is not in the folder for drafts, or just being moved.
    #[error("the message is no draft that can be edited")]
    DraftUnavailable,
    #[error("a window shows the draft")]
    DraftOpen,
    /// It cannot be changed, moved or deleted until it is certain whether it was sent.
    #[error("the draft is in the outbox")]
    DraftSending,
    #[error("the message has no recipients")]
    NoRecipients,
    #[error("the message has recipients that are no addresses")]
    InvalidRecipients,
    /// Its servers would refuse it.
    #[error("the message is too large")]
    MessageTooLarge,
    /// Sending the message would leave them out.
    #[error("files are still being added to the message")]
    FilesPending,
    /// Deleting the account would lose them.
    #[error("the outbox has messages of the account")]
    OutboxInUse,
    /// It was sent, or taken back, in the meantime.
    #[error("the message is not in the outbox like that anymore")]
    OutboxChanged,
    /// A message can only be sent in the future.
    #[error("the time to send the message is over")]
    TimePassed,
    /// Moving it would lose changes that the server does not have.
    #[error("the draft has changes that were not uploaded yet")]
    DraftUnsent,
    /// The folder is gone, belongs to another account, or cannot have messages. Or the account has
    /// none for this purpose.
    #[error("there is no folder for this")]
    FolderUnavailable,
    /// The user can choose a folder for it.
    #[error("there is no archive")]
    NoArchive,
    /// The same.
    #[error("there is no junk folder")]
    NoJunk,
    /// Gmail does not show its trash, and only deletes what is in there.
    #[error("there is no trash")]
    NoTrash,
    /// A folder was deleted, here or on the server.
    #[error("the folder does not exist")]
    FolderNotFound,
    /// Such as the inbox, or a folder that contains the trash.
    #[error("the folder cannot be changed")]
    FolderProtected,
    #[error("there already is a folder with this name")]
    FolderExists,
    #[error("the folder name is invalid")]
    InvalidFolderName,
    /// There is no trash, and the user has not agreed to lose the messages.
    #[error("deleting the folder would delete its messages for good")]
    NotConfirmed,
    /// New messages keep arriving in a folder that is to be deleted.
    #[error("the folder does not become empty")]
    FolderNotEmpty,
    /// The message has to be downloaded first.
    #[error("the message was not downloaded")]
    NotDownloaded,
    /// Opening this kind of file could run it.
    #[error("the file can only be saved")]
    FileNotViewable,
    /// Only common kinds of bitmaps can be put into a message.
    #[error("the file is not a picture that can be used")]
    NotAPicture,
    #[error("the signature is too long")]
    SignatureTooLong,
    #[error("the template is too long")]
    TemplateTooLong,
    #[error("the template has no name")]
    TemplateUnnamed,
    #[error("the template was deleted")]
    TemplateGone,
    #[error("the picture is too large")]
    PictureTooLarge,
    /// No server would take it.
    #[error("the file is too large")]
    FileTooLarge,
    /// It is gone, another program does not share it, or it has changed meanwhile.
    #[error("the file could not be read")]
    FileUnreadable,
    /// Only the files in it can be added.
    #[error("the file is a folder")]
    FileIsFolder,
    /// Pictures would show the sender what the proxy hides.
    #[error("the proxy of the system is not known or not supported")]
    ProxyUnknown,
    #[error("the proxy of the system does not answer")]
    ProxyUnreachable,
    #[error(transparent)]
    Unsubscribe(#[from] UnsubscribeError),
    /// The message has no address for it that may be used with one click.
    #[error("the message offers no way to leave a list with one click")]
    UnsubscribeUnavailable,
    /// The directory for all data cannot be created or written.
    #[error("the directory for the data cannot be used: {}", describe_io(.0))]
    DataDir(std::io::Error),
    /// Another process uses the same data, but does not answer.
    #[error("another process uses the data")]
    OtherInstance,
    /// While all data is copied to another place.
    #[error("the data could not be copied: {}", describe_io(.0))]
    Transfer(std::io::Error),
    #[error("there already is something else in the place for the copy")]
    TransferTargetInUse,
    #[error("the window could not be opened or closed")]
    Window,
    /// Only one of the two can wait for the browser.
    #[error("somebody is logging in to a mail account in the browser")]
    MailSignInRunning,
    #[error("somebody is signing in to Colimail in the browser")]
    UserSignInRunning,
    /// The user stopped waiting, or started again.
    #[error("the operation was cancelled")]
    Cancelled,
    #[error("the browser could not be opened: {}", describe_io(.0))]
    Browser(std::io::Error),
    /// The entry that starts the application with the computer.
    #[error("the system did not take the setting: {}", describe_io(.0))]
    Autostart(std::io::Error),
    /// Neither a web page nor a mail address, or a part of the application itself.
    #[error("the link cannot be opened")]
    UnsafeLink,
    /// Writing or opening a file outside of the data directory.
    #[error("the file could not be written or opened: {}", describe_io(.0))]
    File(std::io::Error),
    /// Where the user wants files to be saved.
    #[error("the directory for the files does not exist anymore")]
    DirectoryMissing,
    #[error("the directory for the files cannot be written")]
    DirectoryProtected,
    /// The user logged in, but not to the account that needed it.
    #[error("the login belongs to a different account")]
    WrongAccount,
    #[error("the user has to log in again")]
    LoginRequired,
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
    #[error("the engine is shutting down")]
    ShuttingDown,
    /// A bug. The message of the panic is not included, because it can quote what a server sent.
    #[error("an internal error occurred")]
    Panicked,
}

fn is_damage(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(
        error.sqlite_error_code(),
        Some(DatabaseCorrupt | NotADatabase)
    )
}

fn is_disk_full(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    matches!(error.kind(), StorageFull | QuotaExceeded)
}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::NotFound => Self::FolderNotFound,
            Problem::Protected => Self::FolderProtected,
            Problem::Exists => Self::FolderExists,
            Problem::InvalidName => Self::InvalidFolderName,
            Problem::NotConfirmed => Self::NotConfirmed,
        }
    }
}

impl Error {
    /// What a task that works in the background should do about it.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Imap(error) => error.kind(),
            Self::Smtp(error) => error.kind(),
            Self::OAuth(error) => error.kind(),
            Self::LoginRequired => ErrorKind::LoginRequired,
            // Keyrings can be locked for a while.
            Self::FolderReset | Self::Panicked | Self::Secret(SecretError::Unavailable(_)) => {
                ErrorKind::Retry
            }
            _ => ErrorKind::Permanent,
        }
    }

    /// A stable identifier for the interface.
    pub fn code(&self) -> &'static str {
        match self {
            Self::OAuthRequired(_) => "oauth_required",
            Self::ProxyUnknown => "proxy_unknown",
            Self::ProxyUnreachable => "proxy_unreachable",
            Self::Unsubscribe(error) => match error {
                UnsubscribeError::Unsafe => "unsubscribe_unsafe",
                UnsubscribeError::Unreachable => "unsubscribe_unreachable",
                UnsubscribeError::Unanswered => "unsubscribe_unanswered",
                UnsubscribeError::Refused(_) => "unsubscribe_refused",
                UnsubscribeError::ProxyUnknown => "proxy_unknown",
                UnsubscribeError::ProxyUnreachable => "proxy_unreachable",
            },
            Self::UnsubscribeUnavailable => "unsubscribe_unavailable",
            Self::OAuthUnsupported(_) => "oauth_unsupported",
            Self::OAuthNotConfigured(_) | Self::OAuthCredentialsFile(_) => "oauth_not_configured",
            Self::OAuth(error) => match error {
                OAuthError::Network(_) | OAuthError::Unavailable(_) => "oauth_unreachable",
                OAuthError::Rejected(_) | OAuthError::InvalidResponse => "oauth_failed",
                OAuthError::Denied(_) => "oauth_denied",
                OAuthError::TimedOut => "oauth_timed_out",
                OAuthError::MailScopeMissing => "oauth_mail_scope_missing",
                OAuthError::InvalidConfig(_) => "oauth_not_configured",
                OAuthError::Listen { .. } => "oauth_port_in_use",
            },
            Self::Imap(error) => match error {
                ImapError::Network(_) | ImapError::TimedOut | ImapError::ConnectionLost => {
                    "server_unreachable"
                }
                ImapError::Closed(_) | ImapError::LoginUnavailable(_) => "server_unavailable",
                ImapError::Certificate => "certificate_not_trusted",
                ImapError::LoginRefused(_) => "login_refused",
                // RFC 7889.
                ImapError::Refused(refusal) if refusal.code() == Some("TOOBIG") => {
                    "too_large_for_folder"
                }
                ImapError::Refused(_) | ImapError::InvalidResponse => "server_error",
                ImapError::Unsupported(_) => "server_unsupported",
                ImapError::InvalidInput => "invalid_input",
                ImapError::TlsSetup(_) => "tls_failed",
            },
            // The interface offers to add the account anyway for all codes that start like this.
            Self::Smtp(error) => match error {
                SmtpError::Network(_) | SmtpError::TimedOut => "outgoing_unreachable",
                SmtpError::Certificate => "outgoing_certificate_not_trusted",
                SmtpError::LoginRefused(_) => "outgoing_login_refused",
                SmtpError::Unavailable(_) => "outgoing_unavailable",
                SmtpError::TooLarge => "message_too_large",
                SmtpError::Refused(reply) if reply.is_about_size() => "message_too_large",
                SmtpError::Refused(reply) if reply.is_about_content() => "content_refused",
                SmtpError::Refused(_) | SmtpError::InvalidResponse => "outgoing_error",
                SmtpError::Unsupported(_) => "outgoing_unsupported",
                SmtpError::TlsSetup => "outgoing_tls_failed",
            },
            Self::FolderReset => "folder_reset",
            Self::InvalidAddress => "invalid_address",
            Self::InvalidLoginName => "invalid_login_name",
            Self::InvalidServer => "invalid_server",
            Self::EmptyPassword => "empty_password",
            Self::PasswordNeeded => "password_needed",
            Self::DuplicateAccount => "duplicate_account",
            Self::AccountNotFound => "account_not_found",
            Self::MessageNotFound => "message_not_found",
            Self::DraftUnavailable => "draft_unavailable",
            Self::DraftOpen => "draft_open",
            Self::DraftUnsent => "draft_unsent",
            Self::DraftSending => "draft_sending",
            Self::NoRecipients => "no_recipients",
            Self::InvalidRecipients => "invalid_recipients",
            Self::MessageTooLarge => "message_too_large",
            Self::FilesPending => "files_pending",
            Self::OutboxInUse => "outbox_in_use",
            Self::OutboxChanged => "outbox_changed",
            Self::TimePassed => "time_passed",
            Self::FolderUnavailable => "folder_unavailable",
            Self::NoArchive => "no_archive",
            Self::NoJunk => "no_junk",
            Self::NoTrash => "no_trash",
            Self::FolderNotFound => "folder_not_found",
            Self::FolderProtected => "folder_protected",
            Self::FolderExists => "folder_exists",
            Self::InvalidFolderName => "invalid_folder_name",
            Self::NotConfirmed => "not_confirmed",
            Self::FolderNotEmpty => "folder_not_empty",
            Self::NotDownloaded => "not_downloaded",
            Self::FileNotViewable => "file_not_viewable",
            Self::NotAPicture => "not_a_picture",
            Self::SignatureTooLong => "signature_too_long",
            Self::TemplateTooLong => "template_too_long",
            Self::TemplateUnnamed => "template_unnamed",
            Self::TemplateGone => "template_gone",
            Self::PictureTooLarge => "picture_too_large",
            Self::FileTooLarge => "file_too_large",
            Self::FileUnreadable => "file_unreadable",
            Self::FileIsFolder => "file_is_folder",
            Self::DataDir(_) | Self::TransferTargetInUse => "data_dir_unusable",
            Self::OtherInstance => "other_instance",
            Self::Window => "window_failed",
            Self::MailSignInRunning => "mail_sign_in_running",
            Self::UserSignInRunning => "user_sign_in_running",
            Self::Cancelled => "cancelled",
            Self::Browser(_) => "browser_failed",
            Self::Autostart(_) => "autostart_failed",
            Self::UnsafeLink => "unsafe_link",
            Self::File(error) if is_disk_full(error) => "disk_full",
            Self::File(_) | Self::Transfer(_) => "file_failed",
            Self::DirectoryMissing => "directory_missing",
            Self::DirectoryProtected => "directory_protected",
            Self::WrongAccount => "wrong_account",
            Self::LoginRequired => "login_required",
            Self::Secret(SecretError::Unavailable(_)) => "keyring_unavailable",
            Self::Secret(_) => "keyring_failed",
            Self::Store(error) => match error {
                StoreError::Locked => "locked",
                StoreError::NotLocked => "not_locked",
                StoreError::WrongPassword => "wrong_password",
                StoreError::TooManyAttempts => "too_many_attempts",
                StoreError::PasswordTooShort => "password_too_short",
                StoreError::PasswordExists => "password_exists",
                StoreError::NoPassword => "no_password",
                StoreError::MasterKeyDamaged => "master_key_damaged",
                StoreError::KeyMissing | StoreError::KeyMalformed => "key_missing",
                StoreError::Undecryptable => "database_damaged",
                StoreError::Database(error) if is_damage(error) => "database_damaged",
                StoreError::SchemaTooNew { .. } => "database_too_new",
                StoreError::Secret(SecretError::Unavailable(_)) => "keyring_unavailable",
                StoreError::Secret(_) => "keyring_failed",
                _ => "store_failed",
            },
            Self::ShuttingDown => "shutting_down",
            Self::Panicked => "internal_error",
        }
    }

    /// How a server explained that it refused something. Show it to the user, but do not log it: it
    /// can contain addresses.
    pub fn server_text(&self) -> Option<&str> {
        let text = match self {
            Self::Imap(
                ImapError::LoginRefused(refusal)
                | ImapError::LoginUnavailable(refusal)
                | ImapError::Refused(refusal)
                | ImapError::Closed(refusal),
            ) => refusal.text(),
            Self::Smtp(
                SmtpError::LoginRefused(reply)
                | SmtpError::Unavailable(reply)
                | SmtpError::Refused(reply),
            ) => reply.text(),
            _ => return None,
        };
        Some(text.trim()).filter(|text| !text.is_empty())
    }
}
