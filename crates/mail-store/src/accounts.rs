//! The `accounts` table. It holds no passwords or tokens: those are in the secret store.

use rusqlite::{OptionalExtension, Row, Transaction};

use crate::{Result, text_enum::text_enum};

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
    /// The credentials are missing or not valid anymore. Nothing connects until the user logs in
    /// again.
    LoginRequired = "login_required",
    /// Like [`AccountState::LoginRequired`], but the mail server itself refused the login. With
    /// OAuth, the tokens are valid then, so logging in again may not be enough.
    LoginRefused = "login_refused",
});

impl AccountState {
    /// Whether nothing connects until the user logs in again.
    pub fn needs_login(self) -> bool {
        match self {
            Self::Active => false,
            Self::LoginRequired | Self::LoginRefused => true,
        }
    }
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// How many bytes a message can have, if the outgoing server has said so.
    pub max_message_size: Option<i64>,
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
            max_message_size: row.get("max_message_size")?,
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

/// Replaces everything that the user can change, and the state. The address stays.
pub fn update(tx: &Transaction<'_>, id: i64, account: &NewAccount) -> Result<()> {
    tx.execute(
        "UPDATE accounts SET display_name = ?2, login_name = ?3, provider = ?4, imap_host = ?5,
             imap_port = ?6, imap_tls = ?7,
             max_message_size = iif(smtp_host = ?8, max_message_size, NULL),
             smtp_host = ?8, smtp_port = ?9, smtp_tls = ?10, state = ?11
         WHERE id = ?1",
        rusqlite::params![
            id,
            account.display_name,
            account.login_name,
            account.provider,
            account.imap.host,
            account.imap.port,
            account.imap.tls,
            account.smtp.host,
            account.smtp.port,
            account.smtp.tls,
            account.state,
        ],
    )?;
    Ok(())
}

pub fn set_display_name(tx: &Transaction<'_>, id: i64, name: Option<&str>) -> Result<()> {
    tx.execute(
        "UPDATE accounts SET display_name = ?2 WHERE id = ?1",
        rusqlite::params![id, name],
    )?;
    Ok(())
}

pub fn set_state(tx: &Transaction<'_>, id: i64, state: AccountState) -> Result<()> {
    tx.execute(
        "UPDATE accounts SET state = ?2 WHERE id = ?1",
        rusqlite::params![id, state],
    )?;
    Ok(())
}

/// Records how many bytes a message can have, or `None` if the outgoing server does not say.
pub fn set_max_message_size(tx: &Transaction<'_>, id: i64, size: Option<i64>) -> Result<()> {
    let update = "UPDATE accounts SET max_message_size = ?2 WHERE id = ?1";
    tx.execute(update, rusqlite::params![id, size])?;
    Ok(())
}

/// Deletes the account and everything that belongs to it, except its secrets.
pub fn delete(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemorySecretStore, Store};

    #[tokio::test]
    async fn another_outgoing_server_has_another_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
        let server = |host: &str| Server {
            host: host.to_owned(),
            port: 465,
            tls: TlsMode::Implicit,
        };
        let mut account = NewAccount {
            email: "a@example.com".to_owned(),
            display_name: None,
            login_name: None,
            provider: Provider::Other,
            auth_kind: AuthKind::Password,
            imap: server("in"),
            smtp: server("out"),
            state: AccountState::Active,
            created_at: 0,
        };
        let test = move |tx: &Transaction<'_>| {
            let id = insert(tx, &account)?.unwrap();
            let limit = |tx| Ok::<_, crate::Error>(get(tx, id)?.unwrap().max_message_size);
            assert_eq!(limit(tx)?, None);
            set_max_message_size(tx, id, Some(5))?;
            account.imap = server("other");
            update(tx, id, &account)?;
            assert_eq!(limit(tx)?, Some(5));
            account.smtp = server("other");
            update(tx, id, &account)?;
            assert_eq!(limit(tx)?, None);
            Ok(())
        };
        store.write(test).await.unwrap();
    }
}
