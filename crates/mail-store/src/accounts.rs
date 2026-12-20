//! The `accounts` table. It holds no passwords or tokens: those are in the secret store.

use rusqlite::{
    OptionalExtension, Row, ToSql, Transaction,
    types::{Assign, FromSql, FromSqlError, FromSqlResult, ValueRef},
};

use crate::Result;

/// Defines an enumeration that is stored as text.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($(#[$variant_meta])* $variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl ToSql for $name {
            fn to_sql(&self, target: Assign<'_>) -> rusqlite::Result<()> {
                self.as_str().to_sql(target)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(FromSqlError::InvalidType),
                }
            }
        }
    };
}

text_enum!(Provider {
    Gmail = "gmail",
    Outlook = "outlook",
    Gmx = "gmx",
    Other = "other",
});

text_enum!(AuthKind {
    OAuth = "oauth",
    Password = "password",
});

text_enum!(
    /// There is deliberately no unencrypted mode.
    TlsMode {
        /// TLS from the first byte, as on ports 993 and 465.
        Implicit = "implicit",
        /// Upgrades a plain connection before logging in, as on ports 143 and 587.
        StartTls = "starttls",
    }
);

text_enum!(AccountState {
    Active = "active",
    /// The credentials are missing or were refused. Nothing connects until the user logs in again.
    LoginRequired = "login_required",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
}

#[derive(Clone, Debug)]
pub struct NewAccount {
    pub email: String,
    pub display_name: Option<String>,
    /// The user name for IMAP and SMTP, if it is not the address.
    pub login_name: Option<String>,
    pub provider: Provider,
    pub auth_kind: AuthKind,
    pub imap: Server,
    pub smtp: Server,
    pub state: AccountState,
    /// Unix seconds.
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub display_name: Option<String>,
    pub login_name: Option<String>,
    pub provider: Provider,
    pub auth_kind: AuthKind,
    pub imap: Server,
    pub smtp: Server,
    pub state: AccountState,
}

impl Account {
    /// The user name for IMAP and SMTP.
    pub fn login_name(&self) -> &str {
        self.login_name.as_deref().unwrap_or(&self.email)
    }

    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            email: row.get("email")?,
            display_name: row.get("display_name")?,
            login_name: row.get("login_name")?,
            provider: row.get("provider")?,
            auth_kind: row.get("auth_kind")?,
            imap: Server {
                host: row.get("imap_host")?,
                port: row.get("imap_port")?,
                tls: row.get("imap_tls")?,
            },
            smtp: Server {
                host: row.get("smtp_host")?,
                port: row.get("smtp_port")?,
                tls: row.get("smtp_tls")?,
            },
            state: row.get("state")?,
        })
    }
}

/// Returns the ID, or `None` if there already is an account with this address.
pub fn insert(tx: &Transaction<'_>, account: &NewAccount) -> Result<Option<i64>> {
    let id = tx
        .query_row(
            "INSERT INTO accounts (email, display_name, login_name, provider, auth_kind,
                 imap_host, imap_port, imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT DO NOTHING RETURNING id",
            rusqlite::params![
                account.email,
                account.display_name,
                account.login_name,
                account.provider,
                account.auth_kind,
                account.imap.host,
                account.imap.port,
                account.imap.tls,
                account.smtp.host,
                account.smtp.port,
                account.smtp.tls,
                account.state,
                account.created_at,
            ],
            |row| row.get(0),
        )
        .optional()?;
    Ok(id)
}

pub fn list(tx: &Transaction<'_>) -> Result<Vec<Account>> {
    let mut statement = tx.prepare("SELECT * FROM accounts ORDER BY id")?;
    let accounts = statement.query_map([], Account::from_row)?;
    Ok(accounts.collect::<rusqlite::Result<_>>()?)
}

pub fn get(tx: &Transaction<'_>, id: i64) -> Result<Option<Account>> {
    let mut statement = tx.prepare_cached("SELECT * FROM accounts WHERE id = ?1")?;
    Ok(statement.query_row([id], Account::from_row).optional()?)
}

pub fn set_state(tx: &Transaction<'_>, id: i64, state: AccountState) -> Result<()> {
    tx.execute(
        "UPDATE accounts SET state = ?2 WHERE id = ?1",
        rusqlite::params![id, state],
    )?;
    Ok(())
}

/// Deletes the account and everything that belongs to it, except its secrets.
pub fn delete(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
    Ok(())
}
