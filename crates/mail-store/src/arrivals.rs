//! Which messages are really new, so that the user should be told about them.
//!
//! They are recorded in the transaction that saves them, and marked as announced before anybody
//! tells the user. So if the process ends in between, a notification is lost, but none comes twice.

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{Result, messages::NewMessage};

/// Servers do not deliver messages exactly in the order of their times, in seconds. The clocks of
/// the server and of this computer may also differ by this much.
const TOLERANCE: i64 = 3600;
/// How old the first message in an empty inbox can be.
const FIRST: i64 = 24 * 3600;

/// A new message in an inbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub message_id: i64,
    pub account_id: i64,
    pub subject: Option<String>,
    pub from_json: Option<String>,
}

/// Records messages that were just saved because the server has added them to a folder, by their IDs.
/// Only those count that are in the inbox, unread, and newer than what was there before: old ones
/// were moved there.
pub(crate) fn note(
    tx: &Transaction<'_>,
    folder_id: i64,
    messages: &[(i64, &NewMessage)],
    now: i64,
) -> Result<()> {
    if messages.is_empty() {
        return Ok(());
    }
    let inbox: Option<Option<i64>> = tx
        .prepare_cached("SELECT arrived_until FROM folders WHERE id = ?1 AND role = 'inbox'")?
        .query_row([folder_id], |row| row.get(0))
        .optional()?;
    let Some(until) = inbox else {
        return Ok(());
    };
    let oldest = until.unwrap_or(now - FIRST) - TOLERANCE;
    let mut add = tx.prepare_cached("INSERT OR IGNORE INTO arrivals (message_id) VALUES (?1)")?;
    for (id, message) in messages {
        if message.received_at >= oldest && !message.flags.seen && !message.flags.draft {
            add.execute([id])?;
        }
    }
    let times = messages.iter().map(|(_, message)| message.received_at);
    remember(tx, folder_id, times, now)
}

/// Records when messages have arrived in a folder without announcing them, as in the first sync.
pub(crate) fn remember(
    tx: &Transaction<'_>,
    folder_id: i64,
    times: impl Iterator<Item = i64>,
    now: i64,
) -> Result<()> {
    // A message with a wrong date in the future would make all others look old.
    let Some(latest) = times.filter(|time| *time <= now + TOLERANCE).max() else {
        return Ok(());
    };
    tx.prepare_cached(
        "UPDATE folders SET arrived_until = ?2
         WHERE id = ?1 AND ifnull(arrived_until, ?2 - 1) < ?2",
    )?
    .execute([folder_id, latest])?;
    Ok(())
}

/// Whether [`take`] may return something.
pub fn is_pending(tx: &Transaction<'_>) -> Result<bool> {
    let mut statement = tx.prepare_cached("SELECT 1 FROM arrivals WHERE is_announced = 0")?;
    Ok(statement.exists([])?)
}

/// Returns the new messages since the last call, the oldest first. Those are left out that somebody
/// has read, moved or deleted meanwhile, and those that this account has sent itself. The caller
/// still has to check who sent them, because the first copy may be the one in the inbox.
pub fn take(tx: &Transaction<'_>) -> Result<Vec<Arrival>> {
    let arrivals = tx
        .prepare_cached(
            "SELECT m.id, m.account_id, m.subject, m.from_json
             FROM arrivals a CROSS JOIN messages m ON m.id = a.message_id
             WHERE a.is_announced = 0
                 AND EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
                     WHERE p.message_id = m.id AND f.role = 'inbox' AND p.seen = 0)
                 AND NOT EXISTS (SELECT 1 FROM outbox_sightings WHERE message_id = m.id)
                 AND NOT EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
                     WHERE p.message_id = m.id AND f.role = 'sent')
                 AND NOT EXISTS (SELECT 1 FROM messages s
                     JOIN placements p ON p.message_id = s.id JOIN folders f ON f.id = p.folder_id
                     WHERE s.account_id = m.account_id
                         AND s.message_id_header = m.message_id_header AND f.role = 'sent')
             ORDER BY m.received_at, m.id",
        )?
        .query_map([], |row| {
            Ok(Arrival {
                message_id: row.get(0)?,
                account_id: row.get(1)?,
                subject: row.get(2)?,
                from_json: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    tx.prepare_cached("UPDATE arrivals SET is_announced = 1 WHERE is_announced = 0")?
        .execute(params![])?;
    Ok(arrivals)
}
