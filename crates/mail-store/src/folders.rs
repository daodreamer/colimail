//! The `folders` table, with the sync cursors.
//!
//! Every UID from `backfill_uid_low` to `synced_uid_high` has been processed. Move these bounds in
//! the transaction that saves the messages they cover.

use rusqlite::{Row, Transaction, params};

use crate::{Result, text_enum::text_enum};

text_enum!(FolderRole {
    Inbox = "inbox",
    All = "all",
    Archive = "archive",
    Drafts = "drafts",
    Flagged = "flagged",
    Junk = "junk",
    Sent = "sent",
    Trash = "trash",
});

#[derive(Clone, Debug)]
pub struct NewFolder {
    /// The name that the server uses, which can differ from the one to display.
    pub remote_name: String,
    pub display_name: String,
    pub role: Option<FolderRole>,
    pub delimiter: Option<String>,
    pub selectable: bool,
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub id: i64,
    pub remote_name: String,
    pub display_name: String,
    pub role: Option<FolderRole>,
    pub selectable: bool,
    pub uid_validity: Option<u32>,
    pub synced_uid_high: u32,
    /// `None` until the first sync. 1 means that the whole history has been processed.
    pub backfill_uid_low: Option<u32>,
}

impl Folder {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            remote_name: row.get("remote_name")?,
            display_name: row.get("display_name")?,
            role: row.get("role")?,
            selectable: row.get("selectable")?,
            uid_validity: row.get("uidvalidity")?,
            synced_uid_high: row.get("synced_uid_high")?,
            backfill_uid_low: row.get("backfill_uid_low")?,
        })
    }
}

/// Adds a folder, or updates how it looks without touching its cursors.
pub fn save(tx: &Transaction<'_>, account_id: i64, folder: &NewFolder) -> Result<()> {
    tx.execute(
        "INSERT INTO folders (account_id, remote_name, display_name, role, delimiter, selectable)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (account_id, remote_name) DO UPDATE SET
             display_name = excluded.display_name, role = excluded.role,
             delimiter = excluded.delimiter, selectable = excluded.selectable",
        params![
            account_id,
            folder.remote_name,
            folder.display_name,
            folder.role,
            folder.delimiter,
            folder.selectable,
        ],
    )?;
    Ok(())
}

pub fn list(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Folder>> {
    let mut statement = tx.prepare("SELECT * FROM folders WHERE account_id = ?1 ORDER BY id")?;
    let folders = statement.query_map([account_id], Folder::from_row)?;
    Ok(folders.collect::<rusqlite::Result<_>>()?)
}

/// Returns a folder after it was opened on the server.
///
/// If the server has given it another UIDVALIDITY, all known UIDs are meaningless. The folder then
/// loses its messages and its cursors and starts from the beginning.
pub fn open(tx: &Transaction<'_>, id: i64, uid_validity: u32) -> Result<Folder> {
    let is_current = "id = ?1 AND uidvalidity IS ?2";
    let known: bool = tx.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM folders WHERE {is_current})"),
        params![id, uid_validity],
        |row| row.get(0),
    )?;
    if !known {
        tx.execute("DELETE FROM placements WHERE folder_id = ?1", [id])?;
        tx.execute(
            "UPDATE folders SET uidvalidity = ?2, highest_modseq = NULL, synced_uid_high = 0,
                 backfill_uid_low = NULL, last_reconciled_at = NULL
             WHERE id = ?1",
            params![id, uid_validity],
        )?;
    }
    let query = "SELECT * FROM folders WHERE id = ?1";
    Ok(tx.query_row(query, [id], Folder::from_row)?)
}

/// Records the first processed range. `modseq` is the state of the server before that.
pub fn start_sync(
    tx: &Transaction<'_>,
    id: i64,
    low: u32,
    high: u32,
    modseq: Option<u64>,
) -> Result<()> {
    tx.execute(
        "UPDATE folders SET backfill_uid_low = ?2, synced_uid_high = ?3, highest_modseq = ?4
         WHERE id = ?1",
        // IMAP limits these numbers to 63 bits.
        params![id, low, high, modseq.map(u64::cast_signed)],
    )?;
    Ok(())
}

/// Records that the history has been processed down to `low`.
pub fn extend_down(tx: &Transaction<'_>, id: i64, low: u32) -> Result<()> {
    let update = "UPDATE folders SET backfill_uid_low = ?2 WHERE id = ?1";
    tx.execute(update, params![id, low])?;
    Ok(())
}

/// Records that new messages have been processed up to `high`.
pub fn extend_up(tx: &Transaction<'_>, id: i64, high: u32) -> Result<()> {
    let update = "UPDATE folders SET synced_uid_high = ?2 WHERE id = ?1";
    tx.execute(update, params![id, high])?;
    Ok(())
}
