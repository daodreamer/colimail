//! Senders whose pictures are shown although something about a message is suspicious. Addresses are
//! in lower case.

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{Result, folders::FolderRole};

/// All of them in alphabetical order.
pub fn list(tx: &Transaction<'_>) -> Result<Vec<String>> {
    let mut statement =
        tx.prepare_cached("SELECT address FROM trusted_senders ORDER BY address")?;
    let list = statement.query_map([], |row| row.get(0))?;
    Ok(list.collect::<rusqlite::Result<_>>()?)
}

pub fn contains(tx: &Transaction<'_>, address: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM trusted_senders WHERE address = ?1")?
        .exists([address])?)
}

pub fn add(tx: &Transaction<'_>, address: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO trusted_senders (address) VALUES (?1)",
        [address],
    )?;
    Ok(())
}

pub fn remove(tx: &Transaction<'_>, address: &str) -> Result<()> {
    tx.execute("DELETE FROM trusted_senders WHERE address = ?1", [address])?;
    Ok(())
}

/// Where a message is, as far as that says something about its sender.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub is_junk: bool,
    /// Drafts quote messages of others, whoever has written them.
    pub is_draft: bool,
}

/// Looks at all folders that a message is in.
pub fn place(tx: &Transaction<'_>, message_id: i64) -> Result<Place> {
    let place = tx
        .prepare_cached(
            "SELECT max(coalesce(role = ?2, 0)), max(draft)
             FROM placements JOIN folders ON folders.id = folder_id
             WHERE message_id = ?1 GROUP BY message_id",
        )?
        .query_row(params![message_id, FolderRole::Junk], |row| {
            Ok(Place {
                is_junk: row.get(0)?,
                is_draft: row.get(1)?,
            })
        });
    Ok(place.optional()?.unwrap_or_default())
}
