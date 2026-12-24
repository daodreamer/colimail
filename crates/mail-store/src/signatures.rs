//! What the user writes below their messages, one text for each account.

use rusqlite::{Transaction, params};

use crate::Result;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub account_id: i64,
    pub html: String,
    pub in_new: bool,
    /// In answers and forwarded messages.
    pub in_answers: bool,
}

/// Those that exist, by account.
pub fn list(tx: &Transaction<'_>) -> Result<Vec<Signature>> {
    let mut statement = tx.prepare_cached(
        "SELECT account_id, html, in_new, in_answers FROM signatures ORDER BY account_id",
    )?;
    let list = statement.query_map([], |row| {
        Ok(Signature {
            account_id: row.get(0)?,
            html: row.get(1)?,
            in_new: row.get(2)?,
            in_answers: row.get(3)?,
        })
    })?;
    Ok(list.collect::<rusqlite::Result<_>>()?)
}

/// Does nothing if the account does not exist anymore.
pub fn set(tx: &Transaction<'_>, signature: &Signature) -> Result<()> {
    tx.execute(
        "INSERT INTO signatures (account_id, html, in_new, in_answers)
         SELECT id, ?2, ?3, ?4 FROM accounts WHERE id = ?1
         ON CONFLICT (account_id) DO UPDATE SET html = excluded.html, in_new = excluded.in_new,
             in_answers = excluded.in_answers",
        params![
            signature.account_id,
            signature.html,
            signature.in_new,
            signature.in_answers
        ],
    )?;
    Ok(())
}
