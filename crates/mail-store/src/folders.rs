//! The `folders` table, with the sync cursors. Every UID from `backfill_uid_low` to
//! `synced_uid_high` has been processed. Move these bounds in the transaction that saves the
//! messages they cover.

use rusqlite::{Row, Transaction, params};

use crate::{Result, folder_roles, habits, labels, sorting::Section, text_enum::text_enum};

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
    /// The role as far as it can be found out. The user can choose another one, see
    /// [`folder_roles`].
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
    /// What separates the levels of the name, if the server has levels.
    pub delimiter: Option<String>,
    pub selectable: bool,
    pub uid_validity: Option<u32>,
    pub synced_uid_high: u32,
    /// `None` until the first sync. 1 means that the whole history has been processed.
    pub backfill_uid_low: Option<u32>,
    /// All flag changes up to this state of the server are known. `None` if it does not count them.
    pub highest_modseq: Option<u64>,
    /// When the folder was last compared with the server completely, in Unix seconds.
    pub last_reconciled_at: Option<i64>,
}

impl Folder {
    pub(crate) fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            remote_name: row.get("remote_name")?,
            display_name: row.get("display_name")?,
            role: row.get("role")?,
            delimiter: row.get("delimiter")?,
            selectable: row.get("selectable")?,
            uid_validity: row.get("uidvalidity")?,
            synced_uid_high: row.get("synced_uid_high")?,
            backfill_uid_low: row.get("backfill_uid_low")?,
            highest_modseq: row
                .get::<_, Option<i64>>("highest_modseq")?
                .map(i64::cast_unsigned),
            last_reconciled_at: row.get("last_reconciled_at")?,
        })
    }
}

/// How many messages in this section of each folder of an account are unread, by folder ID.
pub fn unread(tx: &Transaction<'_>, account_id: i64, section: Section) -> Result<Vec<(i64, u32)>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT id, (SELECT count(*) FROM placements
             WHERE folder_id = folders.id AND seen = 0 {})
         FROM folders WHERE account_id = ?1",
        section.condition()
    ))?;
    let counts = statement.query_map([account_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(counts.collect::<rusqlite::Result<_>>()?)
}

/// The inboxes of all accounts.
pub fn inboxes(tx: &Transaction<'_>) -> Result<Vec<i64>> {
    let mut statement = tx.prepare_cached("SELECT id FROM folders WHERE role = ?1 ORDER BY id")?;
    let ids = statement.query_map([FolderRole::Inbox], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// How many messages in this section of the inboxes of all accounts are unread.
pub fn unread_in_inboxes(tx: &Transaction<'_>, section: Section) -> Result<u32> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT count(*) FROM folders CROSS JOIN placements ON folder_id = folders.id AND seen = 0 {}
         WHERE role = ?1",
        section.condition()
    ))?;
    Ok(statement.query_row([FolderRole::Inbox], |row| row.get(0))?)
}

/// Adds a folder, or updates how it looks without touching its cursors.
pub fn save(tx: &Transaction<'_>, account_id: i64, folder: &NewFolder) -> Result<()> {
    store(tx, account_id, folder)?;
    folder_roles::apply(tx, account_id)
}

/// Like [`save`] for one of many. [`folder_roles::apply`] has to follow.
pub(crate) fn store(tx: &Transaction<'_>, account_id: i64, folder: &NewFolder) -> Result<()> {
    let values = params![
        account_id,
        folder.remote_name,
        folder.display_name,
        folder.role,
        folder.delimiter,
        folder.selectable,
    ];
    // Not as an upsert, because that replaces the conflict handling in triggers, and those that
    // record changes depend on it.
    let updated = tx
        .prepare_cached(
            "UPDATE folders SET display_name = ?3, found_role = ?4, delimiter = ?5, selectable = ?6
             WHERE account_id = ?1 AND remote_name = ?2",
        )?
        .execute(values)?;
    if updated == 0 {
        tx.prepare_cached(
            "INSERT INTO folders (account_id, remote_name, display_name, found_role, delimiter,
                 selectable)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(values)?;
    }
    Ok(())
}

/// The folders of an account that the server has, under the names that they have there. What the
/// user has changed about them is in [`crate::folder_changes::shown`].
pub fn list(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Folder>> {
    let mut statement = tx.prepare_cached(
        "SELECT * FROM folders f WHERE account_id = ?1
             AND NOT EXISTS (SELECT 1 FROM operations
                 WHERE folder_id = f.id AND kind = 'create_folder' AND state <> 'failed')
         ORDER BY id",
    )?;
    let folders = statement.query_map([account_id], Folder::from_row)?;
    Ok(folders.collect::<rusqlite::Result<_>>()?)
}

/// Removes a folder that the server does not have. Its messages stay until
/// [`crate::messages::remove_orphans`], because they may have moved to another folder.
pub fn remove(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
    Ok(())
}

/// Forgets everything that was synced, as if the folder had just been added. What the user has
/// moved into it or out of it is not forgotten ([`crate::moves`]).
pub fn reset(tx: &Transaction<'_>, id: i64) -> Result<()> {
    labels::forget_uids(tx, id)?;
    let delete = "DELETE FROM placements WHERE folder_id = ?1 AND uid > 0";
    habits::without_leaving(tx, || Ok(tx.execute(delete, [id])?))?;
    tx.execute(
        "UPDATE departures SET uid = NULL WHERE folder_id = ?1",
        [id],
    )?;
    // Those that others wrote could not be recognized again.
    for forget in [
        "DELETE FROM draft_copies WHERE folder_id = ?1 AND uid > 0 AND revision IS NULL",
        "UPDATE draft_copies SET uid = NULL, is_lost = 0, appended_at = NULL
             WHERE folder_id = ?1 AND uid > 0",
        "UPDATE draft_copies SET expected_uid = NULL WHERE folder_id = ?1",
    ] {
        tx.execute(forget, [id])?;
    }
    tx.execute(
        "UPDATE folders SET uidvalidity = NULL, highest_modseq = NULL, synced_uid_high = 0,
             backfill_uid_low = NULL, last_reconciled_at = NULL
         WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

/// Makes every folder of an account start over when it is opened the next time, because the same
/// UIDs can be other messages on another server. Until then, the messages stay.
pub fn distrust(tx: &Transaction<'_>, account_id: i64) -> Result<()> {
    let update = "UPDATE folders SET uidvalidity = NULL WHERE account_id = ?1";
    tx.execute(update, [account_id])?;
    Ok(())
}

/// Returns a folder after it was opened on the server. If the server has given it another
/// UIDVALIDITY, all known UIDs are meaningless. The folder then loses its messages and its cursors
/// and starts from the beginning.
pub fn open(tx: &Transaction<'_>, id: i64, uid_validity: u32) -> Result<Folder> {
    let is_current = "id = ?1 AND uidvalidity IS ?2";
    let known: bool = tx.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM folders WHERE {is_current})"),
        params![id, uid_validity],
        |row| row.get(0),
    )?;
    if !known {
        reset(tx, id)?;
        let update = "UPDATE folders SET uidvalidity = ?2 WHERE id = ?1";
        tx.execute(update, params![id, uid_validity])?;
    }
    let query = "SELECT * FROM folders WHERE id = ?1";
    Ok(tx.query_row(query, [id], Folder::from_row)?)
}

/// Records the first processed range. `modseq` is the state of the server before that, and `now`
/// the time.
pub fn start_sync(
    tx: &Transaction<'_>,
    id: i64,
    low: u32,
    high: u32,
    modseq: Option<u64>,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE folders SET backfill_uid_low = ?2, synced_uid_high = ?3, highest_modseq = ?4,
             last_reconciled_at = ?5
         WHERE id = ?1",
        // IMAP limits these numbers to 63 bits.
        params![id, low, high, modseq.map(u64::cast_signed), now],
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

/// Records that all flag changes up to `modseq` have been saved.
pub fn set_highest_modseq(tx: &Transaction<'_>, id: i64, modseq: u64) -> Result<()> {
    let update = "UPDATE folders SET highest_modseq = ?2 WHERE id = ?1";
    tx.execute(update, params![id, modseq.cast_signed()])?;
    Ok(())
}

/// Records that the folder was completely compared with the server.
pub fn set_reconciled(tx: &Transaction<'_>, id: i64, now: i64) -> Result<()> {
    let update = "UPDATE folders SET last_reconciled_at = ?2 WHERE id = ?1";
    tx.execute(update, params![id, now])?;
    Ok(())
}
