use std::io;

use crate::secret::SecretError;

pub type Result<T> = std::result::Result<T, Error>;

/// Describes an error of the system for logs. Its own text can be in any language and name files.
pub fn describe_io(error: &io::Error) -> String {
    let kind = error.kind();
    match error.raw_os_error() {
        Some(code) => format!("{kind} (code {code})"),
        None => kind.to_string(),
    }
}

/// SQLite quotes statements, names and search terms in its messages.
fn describe_database(error: &rusqlite::Error) -> String {
    match error {
        rusqlite::Error::SqliteFailure(error, _) => format!("SQLite code {}", error.extended_code),
        rusqlite::Error::SqlInputError { error, .. } => {
            format!("invalid statement, SQLite code {}", error.extended_code)
        }
        rusqlite::Error::QueryReturnedNoRows => "a row is missing".to_owned(),
        rusqlite::Error::FromSqlConversionFailure(..)
        | rusqlite::Error::IntegralValueOutOfRange(..)
        | rusqlite::Error::InvalidColumnType(..)
        | rusqlite::Error::Utf8Error(..) => "a value is not as expected".to_owned(),
        _ => "a query is not used correctly".to_owned(),
    }
}

/// Messages can go into logs, so they quote nothing.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {}", describe_database(.0))]
    Database(#[from] rusqlite::Error),
    #[error("file error: {}", describe_io(.0))]
    Io(#[from] io::Error),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_quote_nothing() {
        let database = rusqlite::Connection::open_in_memory().unwrap();
        database
            .execute_batch(
                "CREATE TABLE t (marker TEXT UNIQUE NOT NULL);
                 CREATE VIRTUAL TABLE f USING fts5(x);
                 INSERT INTO t VALUES ('marker');",
            )
            .unwrap();
        let mut errors: Vec<Error> = Vec::new();
        for sql in [
            "SELECT marker FROM nowhere",
            "INSERT INTO t VALUES ('marker')",
            "INSERT INTO f(marker) VALUES (1)",
            "SELECT 'marker' + x'00' FROM f WHERE f MATCH '\"marker'",
        ] {
            let result = database.query_row(sql, [], |_| Ok(()));
            errors.push(result.unwrap_err().into());
        }
        let number = |row: &rusqlite::Row<'_>| row.get::<_, i64>(0);
        let wrong_type = database.query_row("SELECT marker FROM t", [], number);
        errors.push(wrong_type.unwrap_err().into());
        errors.push(io::Error::other("marker").into());
        errors.push(std::fs::read("no/marker").unwrap_err().into());
        for error in errors {
            let text = error.to_string();
            assert!(!text.contains("marker"), "{text}");
        }
        let error = Error::from(io::Error::from_raw_os_error(2));
        assert_eq!(error.to_string(), "file error: entity not found (code 2)");
    }
}
