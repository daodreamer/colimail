//! Mailing lists that the user has asked to leave.

use rusqlite::{OptionalExtension, Transaction, params};

use crate::Result;

/// Who sends a mailing list to an account.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct List {
    pub account_id: i64,
    /// Of the sender, in lower case.
    pub address: String,
    /// The name of the list for programs, or empty.
    pub list: String,
}

/// A request that was accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub requested_at: i64,
    /// Messages that have arrived until then are done.
    pub covers_until: i64,
}

pub fn find(tx: &Transaction<'_>, list: &List) -> Result<Option<Request>> {
    let request = tx
        .prepare_cached(
            "SELECT requested_at, covers_until FROM unsubscriptions
             WHERE account_id = ?1 AND address = ?2 AND list = ?3",
        )?
        .query_row(params![list.account_id, list.address, list.list], |row| {
            Ok(Request {
                requested_at: row.get(0)?,
                covers_until: row.get(1)?,
            })
        });
    Ok(request.optional()?)
}

/// Remembers the last request. `received_at` is the time of the message that it was about. Does
/// nothing if the account does not exist.
pub fn save(tx: &Transaction<'_>, list: &List, now: i64, received_at: i64) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO unsubscriptions
             (account_id, address, list, requested_at, covers_until)
         SELECT id, ?2, ?3, ?4, max(?4, ?5) FROM accounts WHERE id = ?1",
        params![list.account_id, list.address, list.list, now, received_at],
    )?;
    Ok(())
}
