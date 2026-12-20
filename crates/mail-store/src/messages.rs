//! The `messages` and `placements` tables: what a message is, and where it is.

use rusqlite::{OptionalExtension, Transaction, params};

use crate::Result;

/// A message as it was found in a folder.
#[derive(Clone, Debug, Default)]
pub struct NewMessage {
    pub uid: u32,
    pub gm_msgid: Option<u64>,
    /// Message IDs are without angle brackets.
    pub message_id_header: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_json: Option<String>,
    pub subject: Option<String>,
    pub from_json: Option<String>,
    pub to_json: Option<String>,
    pub cc_json: Option<String>,
    /// INTERNALDATE, in Unix seconds.
    pub received_at: i64,
    pub size: u32,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
}

/// Saves a message that is in `folder_id`. If the folder already has this UID, only the flags are
/// updated. If the same message is already known from another folder, its content is shared.
pub fn save(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: i64,
    message: &NewMessage,
) -> Result<()> {
    let updated = tx
        .prepare_cached(
            "UPDATE placements SET seen = ?3, flagged = ?4, answered = ?5, draft = ?6
             WHERE folder_id = ?1 AND uid = ?2",
        )?
        .execute(params![
            folder_id,
            message.uid,
            message.seen,
            message.flagged,
            message.answered,
            message.draft,
        ])?;
    if updated > 0 {
        return Ok(());
    }
    let message_id = match find_same(tx, account_id, message)? {
        Some(id) => id,
        None => insert(tx, account_id, message)?,
    };
    tx.prepare_cached(
        "INSERT INTO placements
             (folder_id, message_id, uid, received_at, seen, flagged, answered, draft)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        folder_id,
        message_id,
        message.uid,
        message.received_at,
        message.seen,
        message.flagged,
        message.answered,
        message.draft,
    ])?;
    Ok(())
}

/// Gmail has an ID for this. Elsewhere only messages that agree in everything that identifies them
/// are the same, and those without a Message-ID never are.
fn find_same(tx: &Transaction<'_>, account_id: i64, message: &NewMessage) -> Result<Option<i64>> {
    let id = if let Some(gm_msgid) = message.gm_msgid {
        tx.prepare_cached("SELECT id FROM messages WHERE account_id = ?1 AND gm_msgid = ?2")?
            .query_row(params![account_id, gm_msgid.cast_signed()], |row| {
                row.get(0)
            })
            .optional()?
    } else if let Some(message_id_header) = &message.message_id_header {
        tx.prepare_cached(
            "SELECT id FROM messages
             WHERE account_id = ?1 AND message_id_header = ?2 AND size = ?3 AND received_at = ?4
                 AND gm_msgid IS NULL
             LIMIT 1",
        )?
        .query_row(
            params![
                account_id,
                message_id_header,
                message.size,
                message.received_at
            ],
            |row| row.get(0),
        )
        .optional()?
    } else {
        None
    };
    Ok(id)
}

fn insert(tx: &Transaction<'_>, account_id: i64, message: &NewMessage) -> Result<i64> {
    let id = tx
        .prepare_cached(
            "INSERT INTO messages (account_id, gm_msgid, message_id_header, in_reply_to,
                 references_json, subject, from_json, to_json, cc_json, received_at, size)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?
        .insert(params![
            account_id,
            message.gm_msgid.map(u64::cast_signed),
            message.message_id_header,
            message.in_reply_to,
            message.references_json,
            message.subject,
            message.from_json,
            message.to_json,
            message.cc_json,
            message.received_at,
            message.size,
        ])?;
    Ok(id)
}

pub fn set_has_attachments(
    tx: &Transaction<'_>,
    folder_id: i64,
    uid: u32,
    has_attachments: bool,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE messages SET has_attachments = ?3 WHERE id =
             (SELECT message_id FROM placements WHERE folder_id = ?1 AND uid = ?2)",
    )?
    .execute(params![folder_id, uid, has_attachments])?;
    Ok(())
}
