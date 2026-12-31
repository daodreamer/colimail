//! Downloaded messages: their files and attachments, and which to forget first. The files
//! themselves are in [`crate::Blobs`].

use std::collections::HashSet;

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::{
    Result,
    search::{self, Words},
    sorting::{self, Kind},
    text_enum::text_enum,
    threads,
};

text_enum!(BodyState {
    Missing = "missing",
    Downloaded = "downloaded",
});

/// Where a message is on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub folder_id: i64,
    pub remote_name: String,
    pub uid_validity: u32,
    pub uid: u32,
}

/// What has to be known about a message to download it.
#[derive(Clone, Debug)]
pub struct Source {
    pub account_id: i64,
    /// As the server reported it.
    pub size: u32,
    pub received_at: i64,
    pub state: BodyState,
    pub locations: Vec<Location>,
}

/// What a downloaded message says about itself.
#[derive(Clone, Debug, Default)]
pub struct NewBody {
    pub blob_key: String,
    pub blob_size: i64,
    pub preview: Option<String>,
    pub has_attachments: bool,
    pub attachments: Vec<NewAttachment>,
    /// What can be searched for. It stays in the index when the file is removed.
    pub words: Words,
    pub headers: Headers,
    /// What kind of message it is, and the version of the rules that say so.
    pub kind: Option<(Kind, u32)>,
    /// As in [`crate::messages::NewMessage`]. Only used if that was not known.
    pub is_bulk: Option<bool>,
}

/// Only used where the server did not send them during the sync.
#[derive(Clone, Debug, Default)]
pub struct Headers {
    pub message_id_header: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_json: Option<String>,
    pub subject: Option<String>,
    pub from_json: Option<String>,
    pub to_json: Option<String>,
    pub cc_json: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NewAttachment {
    /// The position in the message, as in IMAP: `1.2` is the second part of the first one.
    pub part_path: String,
    pub filename: Option<String>,
    pub mime_type: String,
    pub size: i64,
    pub content_id: Option<String>,
    pub is_inline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: i64,
    pub message_id: i64,
    pub part_path: String,
    pub filename: Option<String>,
    pub mime_type: String,
    pub size: i64,
    pub content_id: Option<String>,
    pub is_inline: bool,
}

impl Attachment {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            message_id: row.get("message_id")?,
            part_path: row.get("part_path")?,
            filename: row.get("filename")?,
            mime_type: row.get("mime_type")?,
            size: row.get::<_, Option<i64>>("size")?.unwrap_or_default(),
            content_id: row.get("content_id")?,
            is_inline: row.get("is_inline")?,
        })
    }
}

/// Returns `None` if the message does not exist.
pub fn source(tx: &Transaction<'_>, message_id: i64) -> Result<Option<Source>> {
    let query = "SELECT account_id, size, received_at, body_state FROM messages WHERE id = ?1";
    let source = tx.query_row(query, [message_id], |row| {
        Ok(Source {
            account_id: row.get(0)?,
            size: row.get(1)?,
            received_at: row.get(2)?,
            state: row.get(3)?,
            locations: Vec::new(),
        })
    });
    let Some(source) = source.optional()? else {
        return Ok(None);
    };
    let mut statement = tx.prepare_cached(
        "SELECT folder_id, remote_name, uidvalidity, uid
         FROM (
             SELECT folder_id, uid, id FROM placements WHERE message_id = ?1 AND uid > 0
             -- The server still has it where the user has moved it from.
             UNION ALL SELECT folder_id, uid, placement_id FROM departures
             WHERE message_id = ?1 AND uid IS NOT NULL
         ) places JOIN folders ON folders.id = folder_id
         WHERE uidvalidity IS NOT NULL ORDER BY places.id",
    )?;
    let locations = statement.query_map([message_id], |row| {
        Ok(Location {
            folder_id: row.get(0)?,
            remote_name: row.get(1)?,
            uid_validity: row.get(2)?,
            uid: row.get(3)?,
        })
    })?;
    Ok(Some(Source {
        locations: locations.collect::<rusqlite::Result<_>>()?,
        ..source
    }))
}

/// A message that could be downloaded before anybody opens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub message_id: i64,
    /// As the server reported it.
    pub size: u32,
}

/// Returns the newest message of an account that is not downloaded, if there is space for it.
///
/// Downloaded messages count as last used when they were opened, or else when they were received.
/// There is space if the message and everything used after it fit into `limit`. As long as that is
/// clearly below the limit of [`shrink`], what one of them forgets is never downloaded again by the
/// other.
pub fn next_missing(
    tx: &Transaction<'_>,
    account_id: i64,
    limit: i64,
    now: i64,
    is_excluded: impl Fn(i64) -> bool,
) -> Result<Option<Candidate>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, size, received_at FROM messages
         WHERE account_id = ?1 AND body_state = 'missing' AND size <= ?2
             AND EXISTS (SELECT 1 FROM placements WHERE message_id = messages.id)
         ORDER BY received_at DESC, id DESC",
    )?;
    let mut rows = statement.query(params![account_id, limit])?;
    while let Some(row) = rows.next()? {
        let message_id = row.get(0)?;
        if is_excluded(message_id) {
            continue;
        }
        let (size, received_at): (u32, i64) = (row.get(1)?, row.get(2)?);
        let used: i64 = tx
            .prepare_cached(
                "SELECT coalesce(sum(blob_size), 0) FROM messages
                 WHERE blob_key IS NOT NULL AND blob_used_at >= ?1",
            )?
            .query_row([received_at.min(now)], |row| row.get(0))?;
        let has_space = used.saturating_add(i64::from(size)) <= limit;
        return Ok(has_space.then_some(Candidate { message_id, size }));
    }
    Ok(None)
}

/// Records that a message was downloaded. `used_at` decides when it is forgotten again. Returns
/// `false` if it does not exist; the file is then left to the sweep.
pub fn save(tx: &Transaction<'_>, message_id: i64, body: &NewBody, used_at: i64) -> Result<bool> {
    let headers = &body.headers;
    let updated = tx.execute(
        "UPDATE messages SET body_state = ?2, blob_key = ?3, blob_size = ?4, blob_used_at = ?5,
             preview = ?6, has_attachments = ?7, body_indexed = 1,
             message_id_header = coalesce(message_id_header, ?8),
             in_reply_to = coalesce(in_reply_to, ?9),
             references_json = coalesce(references_json, ?10),
             subject = coalesce(subject, ?11),
             from_json = coalesce(from_json, ?12),
             to_json = coalesce(to_json, ?13),
             cc_json = coalesce(cc_json, ?14),
             sender_address = iif(from_json IS NULL, ?15, sender_address),
             is_bulk = coalesce(is_bulk, ?16)
         WHERE id = ?1",
        params![
            message_id,
            BodyState::Downloaded,
            body.blob_key,
            body.blob_size,
            used_at,
            body.preview,
            body.has_attachments,
            headers.message_id_header,
            headers.in_reply_to,
            headers.references_json,
            headers.subject,
            headers.from_json,
            headers.to_json,
            headers.cc_json,
            sorting::sender_of(headers.from_json.as_deref()),
            body.is_bulk,
        ],
    )?;
    if updated == 0 {
        return Ok(false);
    }
    // A message can be downloaded again. Its attachments keep their IDs then, because the interface
    // may be showing them.
    let mut insert = tx.prepare_cached(
        "INSERT INTO attachments
             (message_id, part_path, filename, mime_type, size, content_id, is_inline)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (message_id, part_path) DO UPDATE SET
             filename = excluded.filename, mime_type = excluded.mime_type, size = excluded.size,
             content_id = excluded.content_id, is_inline = excluded.is_inline",
    )?;
    for attachment in &body.attachments {
        insert.execute(params![
            message_id,
            attachment.part_path,
            attachment.filename,
            attachment.mime_type,
            attachment.size,
            attachment.content_id,
            attachment.is_inline,
        ])?;
    }
    let current = body.attachments.iter().map(|new| new.part_path.as_str());
    let current: HashSet<_> = current.collect();
    for known in attachments(tx, message_id)? {
        if !current.contains(known.part_path.as_str()) {
            tx.execute("DELETE FROM attachments WHERE id = ?1", [known.id])?;
        }
    }
    // The headers may have been unknown before.
    threads::assign(tx, message_id)?;
    search::index(tx, message_id, Some(&body.words))?;
    if let Some((kind, rules)) = body.kind {
        sorting::set_kind(tx, message_id, kind, rules)?;
    }
    Ok(true)
}

/// Returns the file of a message, or `None` if it has to be downloaded first.
pub fn blob_key(tx: &Transaction<'_>, message_id: i64) -> Result<Option<String>> {
    let key = tx
        .prepare_cached("SELECT blob_key FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| row.get(0))
        .optional()?;
    Ok(key.flatten())
}

pub fn attachments(tx: &Transaction<'_>, message_id: i64) -> Result<Vec<Attachment>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM attachments WHERE message_id = ?1 ORDER BY id")?;
    let attachments = statement.query_map([message_id], Attachment::from_row)?;
    Ok(attachments.collect::<rusqlite::Result<_>>()?)
}

pub fn attachment(tx: &Transaction<'_>, id: i64) -> Result<Option<Attachment>> {
    let query = "SELECT * FROM attachments WHERE id = ?1";
    let attachment = tx.query_row(query, [id], Attachment::from_row);
    Ok(attachment.optional()?)
}

/// Records that a message was opened.
pub fn touch(tx: &Transaction<'_>, message_id: i64, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE messages SET blob_used_at = ?2 WHERE id = ?1 AND blob_key IS NOT NULL",
        params![message_id, now],
    )?;
    Ok(())
}

/// Forgets that a message was downloaded, if it still is in this file.
pub fn forget(tx: &Transaction<'_>, message_id: i64, blob_key: &str) -> Result<()> {
    tx.execute(
        "UPDATE messages SET body_state = ?3, blob_key = NULL, blob_size = NULL, blob_used_at = NULL
         WHERE id = ?1 AND blob_key = ?2",
        params![message_id, blob_key, BodyState::Missing],
    )?;
    Ok(())
}

/// If all downloaded messages together are larger than `limit`, forgets those that were not opened
/// for the longest time until a tenth of it is free. The last opened one always stays. Returns how
/// many were forgotten.
pub fn shrink(tx: &Transaction<'_>, limit: i64) -> Result<usize> {
    let total = "SELECT coalesce(sum(blob_size), 0) FROM messages WHERE blob_key IS NOT NULL";
    let total: i64 = tx.query_row(total, [], |row| row.get(0))?;
    if total <= limit {
        return Ok(0);
    }
    let mut excess = total - (limit - limit / 10);
    let mut statement = tx.prepare(
        "SELECT id, blob_key, coalesce(blob_size, 0) FROM messages WHERE blob_key IS NOT NULL
         ORDER BY blob_used_at, id",
    )?;
    let mut rows = statement.query_map([], |row| {
        let (id, blob_key, size): (i64, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok((id, blob_key, size))
    })?;
    let mut oldest = Vec::new();
    let mut candidate = rows.next().transpose()?;
    while excess > 0
        && let Some((id, blob_key, size)) = candidate.take()
        && let Some(newer) = rows.next().transpose()?
    {
        oldest.push((id, blob_key));
        excess -= size;
        candidate = Some(newer);
    }
    for (id, blob_key) in &oldest {
        forget(tx, *id, blob_key)?;
    }
    Ok(oldest.len())
}

/// Returns up to `limit` files that can be deleted. Report them with [`blobs_removed`].
pub fn dead_blobs(tx: &Transaction<'_>, limit: usize) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached("SELECT blob_key FROM dead_blobs LIMIT ?1")?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let keys = statement.query_map([limit], |row| row.get(0))?;
    Ok(keys.collect::<rusqlite::Result<_>>()?)
}

pub fn blobs_removed(tx: &Transaction<'_>, blob_keys: &[String]) -> Result<()> {
    let mut statement = tx.prepare_cached("DELETE FROM dead_blobs WHERE blob_key = ?1")?;
    for key in blob_keys {
        statement.execute([key])?;
    }
    Ok(())
}

/// Returns every file that is needed.
pub fn used_blobs(tx: &Transaction<'_>) -> Result<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT blob_key FROM messages WHERE blob_key IS NOT NULL
         UNION ALL SELECT blob_key FROM outbox
         UNION ALL SELECT blob_key FROM draft_files",
    )?;
    let keys = statement.query_map([], |row| row.get(0))?;
    Ok(keys.collect::<rusqlite::Result<_>>()?)
}
