use crate::secret::SecretError;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error("the system random number generator failed: {0}")]
    Random(#[from] getrandom::Error),
    /// The database exists but the key that encrypts it is gone. Its content cannot be recovered.
    #[error("the database exists but its encryption key is missing")]
    KeyMissing,
    #[error("the stored encryption key is malformed")]
    KeyMalformed,
    /// The data can only be opened with the master password.
    #[error("the data is locked with a master password")]
    Locked,
    /// Somebody has removed the master password meanwhile.
    #[error("the data is not locked")]
    NotLocked,
    #[error("the master password is wrong")]
    WrongPassword,
    #[error("too many wrong passwords")]
    TooManyAttempts,
    #[error("the new master password is too short")]
    PasswordTooShort,
    #[error("there already is a master password")]
    PasswordExists,
    #[error("there is no master password")]
    NoPassword,
    /// Without it, the data cannot be opened with any password.
    #[error("the file with the locked key is damaged")]
    MasterKeyDamaged,
    /// SQLCipher cannot tell a wrong key from a damaged file header.
    #[error("the database cannot be decrypted: wrong key or damaged file")]
    Undecryptable,
    /// The database was written by a newer version of the application.
    #[error("the database has schema version {found}, but this build supports up to {supported}")]
    SchemaTooNew { found: usize, supported: usize },
    /// The file of a message is gone or damaged. The message can be downloaded again.
    #[error("an encrypted file is missing or damaged")]
    BlobUnreadable,
    #[error("a database job panicked and was rolled back")]
    JobPanicked,
    #[error("the store is closed")]
    Closed,
}
