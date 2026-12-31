//! The `messages` and `placements` tables: what a message is, and where it is.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{OptionalExtension, Transaction, params, params_from_iter};

use crate::{
    Result, addresses, arrivals, drafts, habits, labels,
    moves::{self, Found},
    operations, outbox, search,
    sorting::{self, Section},
    threads,
};

/// A message as it was found in a folder.
#[derive(Clone, Debug, Default)]
pub struct NewMessage {
    pub uid: u32,
    pub gm_msgid: Option<u64>,
    /// Message IDs are without angle brackets.
    pub message_id_header: Option<String>,
    /// What it was before the server of the sender has changed it.
    pub original_message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_json: Option<String>,
    pub subject: Option<String>,
    pub from_json: Option<String>,
    pub to_json: Option<String>,
    pub cc_json: Option<String>,
    /// INTERNALDATE, in Unix seconds.
    pub received_at: i64,
    pub size: u32,
    pub flags: Flags,
    /// Only drafts that were written here have one, see [`drafts`].
    pub draft_revision: Option<String>,
    /// Whether its headers say that it was sent to many people. `None` if they are unknown.
    pub is_bulk: Option<bool>,
}

/// The state of a message in one folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
}

/// A message as the list of a folder shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub placement_id: i64,
    pub message_id: i64,
    pub account_id: i64,
    pub thread_id: i64,
    /// How many messages the conversation has. 1 in lists of messages.
    pub thread_size: u32,
    pub received_at: i64,
    pub subject: Option<String>,
    pub from_json: Option<String>,
    pub to_json: Option<String>,
    pub cc_json: Option<String>,
    /// Only known after the message was downloaded.
    pub preview: Option<String>,
    /// `None` while it is unknown.
    pub has_attachments: Option<bool>,
    pub flags: Flags,
    pub place: Place,
}

/// Where a message is listed, as far as that says whether the user has written it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In a list of the inbox. What the user sent to themselves has arrived there as well.
    Inbox,
    /// Among the sent messages or drafts. In [`rows`], which are of no folder, also if it is in
    /// others as well.
    Written,
    /// In [`rows`], only if it is nowhere else.
    Junk,
    Other,
}

/// What the rows of a list are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rows {
    Messages,
    /// Each is shown as its newest message in the folder, but is only read if all of its messages
    /// in the folder are, and flagged if one of them is.
    Conversations,
}

/// Returns the messages in a section of these folders together, the newest first, from the
/// `offset`th on. New or removed messages shift the positions, so the interface reads the visible
/// ones again when one of the folders changes.
pub fn list(
    tx: &Transaction<'_>,
    folders: &[i64],
    section: Section,
    kind: Rows,
    offset: usize,
    limit: usize,
) -> Result<Vec<Listed>> {
    let Some((page, parameters)) = find_page(tx, folders, section, kind, offset, limit)? else {
        return Ok(Vec::new());
    };
    let mut statement = tx.prepare_cached(&format!(
        "SELECT p.id, m.id, p.received_at, subject, from_json, preview, has_attachments,
             seen, flagged, answered, draft, m.account_id, m.thread_id, to_json, cc_json,
             f.role IN ('sent', 'drafts'), f.role = 'inbox', f.role = 'junk'
         FROM ({page}) page
         CROSS JOIN placements p ON p.id = page.id
         CROSS JOIN messages m ON m.id = p.message_id
         CROSS JOIN folders f ON f.id = p.folder_id
         ORDER BY p.received_at DESC, p.id DESC"
    ))?;
    let rows = statement.query_map(params_from_iter(parameters), listed)?;
    let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if kind == Rows::Conversations {
        for row in &mut rows {
            let summary = threads::summary(tx, row.placement_id)?;
            row.thread_size = summary.size;
            row.flags.seen = summary.seen;
            row.flags.flagged = summary.flagged;
        }
    }
    Ok(rows)
}

/// The IDs of the messages or threads at these positions of [`list`], for choosing many at once.
pub fn ids(
    tx: &Transaction<'_>,
    folders: &[i64],
    section: Section,
    kind: Rows,
    offset: usize,
    limit: usize,
) -> Result<Vec<i64>> {
    let Some((page, parameters)) = find_page(tx, folders, section, kind, offset, limit)? else {
        return Ok(Vec::new());
    };
    let mut statement = tx.prepare_cached(&format!(
        "SELECT p.{} FROM ({page}) page
         CROSS JOIN placements p ON p.id = page.id
         ORDER BY p.received_at DESC, p.id DESC",
        match kind {
            Rows::Messages => "message_id",
            Rows::Conversations => "thread_id",
        }
    ))?;
    let ids = statement.query_map(params_from_iter(parameters), |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// What a folder has with one value of `is_promotion`, which the indexes keep in order.
type Part = (i64, bool);

/// The parts of folders to show. Those that certainly have nothing are left out, because each one
/// more takes longer.
fn parts(tx: &Transaction<'_>, folders: &[i64], section: Section) -> Result<Vec<Part>> {
    let mut has_promotions =
        tx.prepare_cached("SELECT 1 FROM folders WHERE id = ?1 AND promotion_count > 0")?;
    let mut parts = Vec::with_capacity(folders.len());
    for &folder in folders {
        if section != Section::Promotions {
            parts.push((folder, false));
        }
        if section != Section::Main && has_promotions.exists([folder])? {
            parts.push((folder, true));
        }
    }
    Ok(parts)
}

/// The query for the placements at some positions with its parameters, or `None` if there is
/// nothing. Positions are counted from the end that is closer, because skipping takes the time.
fn find_page(
    tx: &Transaction<'_>,
    folders: &[i64],
    section: Section,
    kind: Rows,
    offset: usize,
    limit: usize,
) -> Result<Option<(String, Vec<i64>)>> {
    let mut total = 0;
    for folder in folders {
        total += count(tx, *folder, section, kind)? as usize;
    }
    if offset >= total {
        return Ok(None);
    }
    let parts = parts(tx, folders, section)?;
    let limit = limit.min(total - offset);
    let after = total - offset - limit;
    let (order, skipped) = if after < offset {
        (Order::OldestFirst, after)
    } else {
        (Order::NewestFirst, offset)
    };
    let mut parameters = Vec::with_capacity(2 * parts.len() + 2);
    for &(folder, is_promotion) in &parts {
        parameters.extend([folder, is_promotion.into()]);
    }
    parameters.extend([sql_count(limit), sql_count(skipped)]);
    Ok(Some((page(parts.len(), kind, order), parameters)))
}

/// From which end the positions are counted.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Order {
    NewestFirst,
    OldestFirst,
}

/// Selects the placements at some positions of `parts` parts together. The positions are counted in
/// the index alone, which has each part in order already: SQLite only merges them. Selecting
/// anything that is not in the index would read the rows of all skipped messages.
pub(crate) fn page(parts: usize, kind: Rows, order: Order) -> String {
    let condition = match kind {
        Rows::Messages => "",
        Rows::Conversations => "AND is_latest = 1",
    };
    let part = |number| {
        format!(
            "SELECT id, received_at FROM placements
             WHERE folder_id = ?{} AND is_promotion = ?{} {condition}",
            2 * number + 1,
            2 * number + 2
        )
    };
    let parts_in_order: Vec<_> = (0..parts).map(part).collect();
    let order = match order {
        Order::NewestFirst => "received_at DESC, id DESC",
        Order::OldestFirst => "received_at, id",
    };
    format!(
        "{} ORDER BY {order} LIMIT ?{} OFFSET ?{}",
        parts_in_order.join(" UNION ALL "),
        2 * parts + 1,
        2 * parts + 2
    )
}

fn sql_count(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

/// Returns these messages as a list shows them, in the same order, without those that are in no
/// folder. A message that is in several folders is read if it is read in one of them.
pub fn rows(tx: &Transaction<'_>, ids: &[i64]) -> Result<Vec<Listed>> {
    let mut statement = tx.prepare_cached(
        "SELECT min(p.id), m.id, m.received_at, subject, from_json, preview, has_attachments,
             max(seen), max(flagged), max(answered), max(draft), m.account_id, m.thread_id,
             to_json, cc_json, max(f.role IN ('sent', 'drafts')), 0,
             min(ifnull(f.role, '') = 'junk')
         FROM messages m JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
         WHERE m.id = ?1 GROUP BY m.id",
    )?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.extend(statement.query_row([id], listed).optional()?);
    }
    Ok(rows)
}

/// The folders that a message is in, also where the server does not have it yet, but not those that
/// it was moved out of.
pub fn folders(tx: &Transaction<'_>, message_id: i64) -> Result<Vec<i64>> {
    let mut statement = tx.prepare_cached(
        "SELECT DISTINCT folder_id FROM placements WHERE message_id = ?1 ORDER BY folder_id",
    )?;
    let ids = statement.query_map([message_id], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

fn listed(row: &rusqlite::Row<'_>) -> rusqlite::Result<Listed> {
    Ok(Listed {
        placement_id: row.get(0)?,
        message_id: row.get(1)?,
        received_at: row.get(2)?,
        subject: row.get(3)?,
        from_json: row.get(4)?,
        preview: row.get(5)?,
        has_attachments: row.get(6)?,
        flags: Flags {
            seen: row.get(7)?,
            flagged: row.get(8)?,
            answered: row.get(9)?,
            draft: row.get(10)?,
        },
        account_id: row.get(11)?,
        thread_id: row.get(12)?,
        thread_size: 1,
        to_json: row.get(13)?,
        cc_json: row.get(14)?,
        // A folder without a role is none of these.
        place: if row.get::<_, Option<bool>>(16)? == Some(true) {
            Place::Inbox
        } else if row.get::<_, Option<bool>>(15)? == Some(true) {
            Place::Written
        } else if row.get::<_, Option<bool>>(17)? == Some(true) {
            Place::Junk
        } else {
            Place::Other
        },
    })
}

/// Saves a message that is in `folder_id`. If the folder already has this UID, only the flags are
/// updated. If the same message is already known from another folder, its content is shared. If the
/// user has moved it out of this folder, it does not come back.
pub fn save(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: i64,
    message: &NewMessage,
) -> Result<()> {
    place(tx, account_id, folder_id, message).map(|_| ())
}

/// Does what [`save`] does. Returns the ID of the message if nobody expected it in this folder.
fn place(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: i64,
    message: &NewMessage,
) -> Result<Option<i64>> {
    let exists = tx
        .prepare_cached("SELECT 1 FROM placements WHERE folder_id = ?1 AND uid = ?2")?
        .exists(params![folder_id, message.uid])?;
    if exists {
        set_flags(tx, folder_id, message.uid, message.flags)?;
        return Ok(None);
    }
    if moves::has_left(tx, folder_id, message.uid)?
        || drafts::recognize(tx, account_id, folder_id, message)?
    {
        return Ok(None);
    }
    let message_id = match find_same(tx, account_id, message)? {
        Some(id) => {
            if complete(tx, id, message)? {
                addresses::note(tx, account_id, folder_id, message)?;
            }
            match moves::find_again(tx, id, folder_id, message.uid)? {
                Found::New => id,
                Found::Arrived => {
                    set_flags(tx, folder_id, message.uid, message.flags)?;
                    return Ok(None);
                }
                Found::Left => return Ok(None),
            }
        }
        None => {
            addresses::note(tx, account_id, folder_id, message)?;
            insert(tx, account_id, message)?
        }
    };
    outbox::recognize(tx, account_id, message_id, message)?;
    let thread_id = tx
        .prepare_cached("SELECT thread_id FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| row.get(0))?;
    let placement_id = tx
        .prepare_cached(
            "INSERT INTO placements
                 (folder_id, message_id, uid, received_at, seen, flagged, answered, draft,
                  thread_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?
        .insert(params![
            folder_id,
            message_id,
            message.uid,
            message.received_at,
            message.flags.seen,
            message.flags.flagged,
            message.flags.answered,
            message.flags.draft,
            thread_id,
        ])?;
    threads::placed(tx, placement_id, thread_id, folder_id, message.received_at)?;
    if message.gm_msgid.is_some() {
        share_flags(tx, folder_id, message.uid, message.flags)?;
    }
    operations::apply_to_new(tx, message_id)?;
    Ok(Some(message_id))
}

/// How a batch of messages has got into a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Batch {
    /// The server has added them since the last sync.
    Arrived,
    /// They are the newest ones in the first sync of the folder.
    First,
    /// They were there before.
    Older,
}

/// Saves messages that are in `folder_id`, as [`save`]. New mail is recorded in [`arrivals`].
pub fn save_all(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: i64,
    messages: &[NewMessage],
    batch: Batch,
    now: i64,
) -> Result<()> {
    let newest = habits::newest(tx)?;
    let mut added = Vec::with_capacity(messages.len());
    for message in messages {
        if let Some(id) = place(tx, account_id, folder_id, message)? {
            added.push((id, message));
        }
    }
    match batch {
        Batch::Arrived => {
            let ids: Vec<_> = added
                .iter()
                .map(|(id, new)| (*id, new.flags.seen))
                .collect();
            habits::arrived(tx, newest, &ids)?;
            arrivals::note(tx, folder_id, &added, now)
        }
        Batch::First => {
            let times = messages.iter().map(|message| message.received_at);
            arrivals::remember(tx, folder_id, times, now)
        }
        Batch::Older => Ok(()),
    }
}

/// Where a message is in [`list`], or `None` if it is not there. In a list of conversations, that
/// is the row of its conversation.
pub fn position(
    tx: &Transaction<'_>,
    folders: &[i64],
    section: Section,
    kind: Rows,
    message_id: i64,
) -> Result<Option<u32>> {
    let (same, counted) = match kind {
        Rows::Messages => ("p.message_id = m.id", ""),
        Rows::Conversations => (
            "p.thread_id = m.thread_id AND p.is_latest = 1",
            "AND is_latest = 1",
        ),
    };
    let mut find = tx.prepare_cached(&format!(
        "SELECT p.received_at, p.id FROM messages m CROSS JOIN placements p
         WHERE m.id = ?1 AND p.folder_id = ?2 AND p.is_promotion = ?3 AND {same}
         ORDER BY p.received_at DESC, p.id DESC LIMIT 1"
    ))?;
    let mut row: Option<(i64, i64)> = None;
    let parts = parts(tx, folders, section)?;
    for (folder, is_promotion) in &parts {
        let found = find
            .query_row(params![message_id, folder, is_promotion], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        row = row.max(found);
    }
    let Some((received_at, id)) = row else {
        return Ok(None);
    };
    let mut count = tx.prepare_cached(&format!(
        "SELECT count(*) FROM placements
         WHERE folder_id = ?1 AND is_promotion = ?2 AND (received_at, id) > (?3, ?4) {counted}"
    ))?;
    let mut position = 0;
    for (folder, is_promotion) in &parts {
        position += count.query_row(params![folder, is_promotion, received_at, id], |row| {
            row.get::<_, u32>(0)
        })?;
    }
    Ok(Some(position))
}

/// Those of these messages or threads that are certainly not in [`list`]. `folders` is `None` for
/// all of them, as in [`rows`].
///
/// A folder that starts over ([`crate::folders::open`]) loses its messages until they were fetched
/// again. Until then nobody knows which of them are gone, so they are left out. A thread without
/// any message may have become part of another one.
pub fn missing(
    tx: &Transaction<'_>,
    folders: Option<&[i64]>,
    section: Section,
    kind: Rows,
    ids: &[i64],
) -> Result<Vec<i64>> {
    let column = match kind {
        Rows::Messages => "message_id",
        Rows::Conversations => "thread_id",
    };
    let places = folders.map(|folders| {
        let folders: Vec<_> = folders.iter().map(ToString::to_string).collect();
        folders.join(", ")
    });
    let within = |column: &str| match &places {
        Some(places) => format!("AND {column} IN ({places})"),
        None => String::new(),
    };
    let mut find = tx.prepare(&format!(
        "SELECT 1 FROM placements WHERE {column} = ?1 {} {}",
        within("folder_id"),
        section.condition()
    ))?;
    let mut missing = Vec::new();
    for &id in ids {
        if !find.exists([id])? {
            missing.push(id);
        }
    }

    let is_incomplete = format!(
        "SELECT 1 FROM folders WHERE uidvalidity IS NOT NULL AND backfill_uid_low IS NOT 1 {}",
        within("id")
    );
    if missing.is_empty() || !tx.prepare(&is_incomplete)?.exists([])? {
        return Ok(missing);
    }
    let is_certain = match kind {
        Rows::Messages => format!(
            "SELECT NOT EXISTS (SELECT 1 FROM messages m WHERE m.id = ?1
                 AND EXISTS ({is_incomplete} AND account_id = m.account_id))"
        ),
        Rows::Conversations => format!(
            "SELECT EXISTS (SELECT 1 FROM accounts a
                 WHERE EXISTS (SELECT 1 FROM messages WHERE account_id = a.id AND thread_id = ?1)
                     AND NOT EXISTS ({is_incomplete} AND account_id = a.id))"
        ),
    };
    let mut is_certain = tx.prepare(&is_certain)?;
    let mut certain = Vec::new();
    for id in missing {
        if is_certain.query_row([id], |row| row.get(0))? {
            certain.push(id);
        }
    }
    Ok(certain)
}

/// Adds headers that the server did not send when the message was found in another folder, and
/// returns whether that was so. If the whole message was downloaded before, it really has none.
fn complete(tx: &Transaction<'_>, id: i64, message: &NewMessage) -> Result<bool> {
    let completed = tx
        .prepare_cached(
            "UPDATE messages SET message_id_header = ?2, in_reply_to = ?3, references_json = ?4,
             subject = ?5, from_json = ?6, to_json = ?7, cc_json = ?8, sender_address = ?9,
             is_bulk = ?10
         WHERE id = ?1 AND message_id_header IS NULL AND subject IS NULL AND from_json IS NULL
             AND body_indexed = 0",
        )?
        .execute(params![
            id,
            message.message_id_header,
            message.in_reply_to,
            message.references_json,
            message.subject,
            message.from_json,
            message.to_json,
            message.cc_json,
            sorting::sender_of(message.from_json.as_deref()),
            message.is_bulk,
        ])?;
    if completed > 0 {
        threads::assign(tx, id)?;
        search::index(tx, id, None)?;
    }
    Ok(completed > 0)
}

/// Gmail shows the same message in several folders, and it is read and starred in all of them at
/// once. The server reports that for each folder separately, which can take until the next check.
/// `flags` must be what the server has just sent, so that it is newer than what is known.
fn share_flags(tx: &Transaction<'_>, folder_id: i64, uid: u32, flags: Flags) -> Result<()> {
    tx.prepare_cached(&format!(
        "UPDATE placements SET {SET_SERVER_FLAGS}
         WHERE message_id = (
                 SELECT message_id FROM placements JOIN messages ON messages.id = message_id
                 WHERE folder_id = ?1 AND uid = ?2 AND gm_msgid IS NOT NULL)
             AND (ifnull(server_seen, seen), ifnull(server_flagged, flagged)) IS NOT (?3, ?4)"
    ))?
    .execute(params![folder_id, uid, flags.seen, flags.flagged])?;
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
                 references_json, subject, from_json, to_json, cc_json, received_at, size,
                 sender_address, is_bulk)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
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
            sorting::sender_of(message.from_json.as_deref()),
            message.is_bulk,
        ])?;
    threads::assign(tx, id)?;
    search::index(tx, id, None)?;
    Ok(id)
}

/// Sets what the server has. A change of the user that it does not have yet stays visible
/// ([`operations`]).
const SET_SERVER_FLAGS: &str = "
    seen = iif(server_seen IS NULL, ?3, seen),
    server_seen = iif(server_seen IS NULL, NULL, ?3),
    flagged = iif(server_flagged IS NULL, ?4, flagged),
    server_flagged = iif(server_flagged IS NULL, NULL, ?4)";

/// Updates the flags of a message to what the server has, if the folder has the message.
pub fn set_flags(tx: &Transaction<'_>, folder_id: i64, uid: u32, flags: Flags) -> Result<()> {
    // Most comparisons find nothing new, and then nothing should be written.
    tx.prepare_cached(&format!(
        "UPDATE placements SET {SET_SERVER_FLAGS}, answered = ?5, draft = ?6
         WHERE folder_id = ?1 AND uid = ?2
             AND (ifnull(server_seen, seen), ifnull(server_flagged, flagged), answered, draft)
                 IS NOT (?3, ?4, ?5, ?6)"
    ))?
    .execute(params![
        folder_id,
        uid,
        flags.seen,
        flags.flagged,
        flags.answered,
        flags.draft,
    ])?;
    share_flags(tx, folder_id, uid, flags)
}

/// Returns which of these Gmail messages are already known with their headers.
pub fn known_gmail(
    tx: &Transaction<'_>,
    account_id: i64,
    gm_msgids: &[u64],
) -> Result<HashSet<u64>> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM messages WHERE account_id = ?1 AND gm_msgid = ?2
             AND (message_id_header IS NOT NULL OR subject IS NOT NULL OR from_json IS NOT NULL)",
    )?;
    let mut known = HashSet::new();
    for &id in gm_msgids {
        if statement.exists(params![account_id, id.cast_signed()])? {
            known.insert(id);
        }
    }
    Ok(known)
}

/// Returns which of `uids` belong to messages of which it is not known whether they have
/// attachments.
pub fn without_attachment_mark(
    tx: &Transaction<'_>,
    folder_id: i64,
    uids: &[u32],
) -> Result<Vec<u32>> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM placements JOIN messages ON messages.id = message_id
         WHERE folder_id = ?1 AND uid = ?2 AND has_attachments IS NULL",
    )?;
    let mut unknown = Vec::new();
    for &uid in uids {
        if statement.exists(params![folder_id, uid])? {
            unknown.push(uid);
        }
    }
    Ok(unknown)
}

/// How many rows the [`list`] of a folder has. Triggers keep the numbers, so this costs nothing.
pub fn count(tx: &Transaction<'_>, folder_id: i64, section: Section, kind: Rows) -> Result<u32> {
    let (all, promotions) = match kind {
        Rows::Messages => ("message_count", "promotion_count"),
        Rows::Conversations => ("thread_count", "promotion_thread_count"),
    };
    let count = match section {
        Section::Everything => all.to_owned(),
        Section::Main => format!("{all} - {promotions}"),
        Section::Promotions => promotions.to_owned(),
    };
    Ok(tx
        .prepare_cached(&format!("SELECT {count} FROM folders WHERE id = ?1"))?
        .query_row([folder_id], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

/// How many messages the server should have in a folder, as far as it was synced.
pub fn count_known(tx: &Transaction<'_>, folder_id: i64) -> Result<u32> {
    Ok(tx
        .prepare_cached(&format!(
            "SELECT message_count
                 - (SELECT count(*) FROM placements WHERE folder_id = ?1 AND uid < 0)
                 + (SELECT count(*) FROM departures WHERE folder_id = ?1 AND uid IS NOT NULL)
                 + (SELECT count(*) FROM draft_copies c WHERE folder_id = ?1 AND {})
             FROM folders WHERE id = ?1",
            drafts::IS_HIDDEN
        ))?
        .query_row([folder_id], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

/// Returns the highest UIDs that the server should have in a folder and that are not above `top`,
/// in ascending order. Some may belong to messages that the user has moved or deleted.
pub fn uids_up_to(
    tx: &Transaction<'_>,
    folder_id: i64,
    top: u32,
    limit: usize,
) -> Result<Vec<u32>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT uid FROM placements WHERE folder_id = ?1 AND uid BETWEEN 1 AND ?2
         UNION ALL SELECT uid FROM departures WHERE folder_id = ?1 AND uid BETWEEN 1 AND ?2
         UNION ALL SELECT uid FROM draft_copies c
         WHERE folder_id = ?1 AND uid BETWEEN 1 AND ?2 AND {}
         ORDER BY uid DESC LIMIT ?3",
        drafts::IS_HIDDEN
    ))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let uids = statement.query_map(params![folder_id, top, limit], |row| row.get(0))?;
    let mut uids = uids.collect::<rusqlite::Result<Vec<_>>>()?;
    uids.reverse();
    Ok(uids)
}

/// What tells a message apart from others that could have the same UID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Traits {
    pub uid: u32,
    pub gm_msgid: Option<u64>,
    pub received_at: i64,
    pub size: u32,
}

/// Describes the messages with the highest UIDs that the server should have in a folder.
pub fn newest_known(tx: &Transaction<'_>, folder_id: i64, limit: usize) -> Result<Vec<Traits>> {
    let mut statement = tx.prepare_cached(
        "SELECT known.uid, m.gm_msgid, m.received_at, m.size FROM (
             SELECT uid, message_id FROM placements WHERE folder_id = ?1 AND uid > 0
             UNION ALL SELECT uid, message_id FROM departures WHERE folder_id = ?1 AND uid > 0
             ORDER BY uid DESC LIMIT ?2) known
         JOIN messages m ON m.id = known.message_id",
    )?;
    let traits = statement.query_map(params![folder_id, sql_count(limit)], |row| {
        Ok(Traits {
            uid: row.get(0)?,
            gm_msgid: row.get::<_, Option<i64>>(1)?.map(i64::cast_unsigned),
            received_at: row.get(2)?,
            size: row.get(3)?,
        })
    })?;
    Ok(traits.collect::<rusqlite::Result<_>>()?)
}

/// Removes messages from a folder that the server does not have there. Their content stays until
/// [`remove_orphans`].
pub fn remove(tx: &Transaction<'_>, folder_id: i64, uids: &[u32]) -> Result<()> {
    let mut statement =
        tx.prepare_cached("DELETE FROM placements WHERE folder_id = ?1 AND uid = ?2")?;
    for uid in uids {
        if labels::keep(tx, folder_id, *uid)? {
            continue;
        }
        if statement.execute(params![folder_id, uid])? == 0 {
            moves::is_gone(tx, folder_id, *uid)?;
        }
        drafts::is_gone(tx, folder_id, *uid)?;
    }
    Ok(())
}

/// Returns which messages of a folder are in another one as well, by their UIDs in the first.
pub fn also_in(
    tx: &Transaction<'_>,
    folder_id: i64,
    uids: &[u32],
    other_id: i64,
) -> Result<BTreeSet<u32>> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM placements p JOIN placements other ON other.message_id = p.message_id
         WHERE p.folder_id = ?1 AND p.uid = ?2 AND other.folder_id = ?3 AND other.uid > 0",
    )?;
    let mut found = BTreeSet::new();
    for &uid in uids {
        if statement.exists(params![folder_id, uid, other_id])? {
            found.insert(uid);
        }
    }
    Ok(found)
}

/// Deletes up to `limit` messages that are not in any folder and returns how many there were. If it
/// is `limit`, there can be more.
///
/// Call this only when all folders are synced. A message that was moved is in no folder for a
/// while, and it would have to be downloaded again. Messages that the user has deleted stay until
/// the server has done that as well, because it may refuse.
pub fn remove_orphans(tx: &Transaction<'_>, account_id: i64, limit: usize) -> Result<usize> {
    const IS_ORPHAN: &str = "m.maybe_orphaned = 1
        AND NOT EXISTS (SELECT 1 FROM placements WHERE message_id = m.id)
        AND NOT EXISTS (SELECT 1 FROM departures WHERE message_id = m.id)
        AND NOT EXISTS (SELECT 1 FROM drafts WHERE message_id = m.id)";
    habits::are_gone(tx, account_id, IS_ORPHAN)?;
    let removed = tx.execute(
        &format!(
            "DELETE FROM messages WHERE id IN (
                 SELECT id FROM messages m WHERE account_id = ?1 AND {IS_ORPHAN} LIMIT ?2)"
        ),
        params![account_id, i64::try_from(limit).unwrap_or(i64::MAX)],
    )?;
    if removed < limit {
        habits::are_settled(tx, account_id)?;
        // The others are still somewhere.
        tx.execute(
            "UPDATE messages SET maybe_orphaned = 0 WHERE account_id = ?1 AND maybe_orphaned = 1",
            [account_id],
        )?;
    }
    Ok(removed)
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
