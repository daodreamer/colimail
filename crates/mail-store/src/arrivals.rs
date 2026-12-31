//! Which messages are really new, so that the user should be told about them.
//!
//! They are recorded in the transaction that saves them, and marked as announced before anybody
//! tells the user. So if the process ends in between, a notification is lost, but none comes twice.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, Transaction};

use crate::{Result, bodies::Candidate, messages::NewMessage};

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

/// Records messages that were just saved because the server has added them to a folder, by their
/// IDs. Only unread ones in the inbox count that are newer than the others: old ones were moved
/// there.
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
    let mut add =
        tx.prepare_cached("INSERT OR IGNORE INTO arrivals (message_id, saved_at) VALUES (?1, ?2)")?;
    for (id, message) in messages {
        if message.received_at >= oldest && !message.flags.seen && !message.flags.draft {
            add.execute([*id, now])?;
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

/// What to do about a new message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The user should be told.
    Ready,
    /// It may be a promotion, or be kept from being one. Its text will say.
    Unsorted,
    /// The user should not be told.
    Promotion,
}

/// A new message that nobody has been told about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub message_id: i64,
    /// In Unix seconds.
    pub saved_at: i64,
    pub standing: Standing,
}

/// Whether only the text can tell if the message `m` is a promotion. If the user has put its sender
/// among them, a transaction would still belong in the inbox.
const IS_UNSORTED: &str = "m.kind IS NULL AND m.chosen_promotion IS NULL
    AND (m.is_bulk IS 1 OR EXISTS (
        SELECT 1 FROM placements WHERE message_id = m.id AND is_promotion = 1))";

/// The new messages that [`take`] has not settled yet. Without `has_promotions`, the user does not
/// want them apart, and all are ready.
pub fn pending(tx: &Transaction<'_>, has_promotions: bool) -> Result<Vec<Pending>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT a.message_id, a.saved_at, {IS_UNSORTED},
             EXISTS (SELECT 1 FROM placements WHERE message_id = m.id AND is_promotion = 1)
         FROM arrivals a CROSS JOIN messages m ON m.id = a.message_id WHERE a.is_announced = 0"
    ))?;
    let pending = statement.query_map([], |row| {
        let (is_unsorted, is_promotion) = (row.get(2)?, row.get(3)?);
        Ok(Pending {
            message_id: row.get(0)?,
            saved_at: row.get(1)?,
            standing: match (is_unsorted, is_promotion) {
                _ if !has_promotions => Standing::Ready,
                (true, _) => Standing::Unsorted,
                (false, true) => Standing::Promotion,
                (false, false) => Standing::Ready,
            },
        })
    })?;
    Ok(pending.collect::<rusqlite::Result<_>>()?)
}

/// The newest message of an account that is [`Standing::Unsorted`] because it was not downloaded.
pub fn next_unsorted(
    tx: &Transaction<'_>,
    account_id: i64,
    limit: i64,
    is_excluded: impl Fn(i64) -> bool,
) -> Result<Option<Candidate>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT m.id, m.size FROM arrivals a CROSS JOIN messages m ON m.id = a.message_id
         WHERE a.is_announced = 0 AND m.account_id = ?1 AND m.body_state = 'missing'
             AND m.size <= ?2 AND {IS_UNSORTED}
         ORDER BY m.received_at DESC, m.id DESC"
    ))?;
    let mut rows = statement.query([account_id, limit])?;
    while let Some(row) = rows.next()? {
        let message_id = row.get(0)?;
        if !is_excluded(message_id) {
            let size = row.get(1)?;
            return Ok(Some(Candidate { message_id, size }));
        }
    }
    Ok(None)
}

/// Settles the promotions among the new messages: the user is never told about them.
pub fn dismiss_promotions(tx: &Transaction<'_>) -> Result<()> {
    for new in pending(tx, true)? {
        if new.standing == Standing::Promotion {
            settle(tx, new.message_id)?;
        }
    }
    Ok(())
}

fn settle(tx: &Transaction<'_>, message_id: i64) -> Result<()> {
    tx.prepare_cached("UPDATE arrivals SET is_announced = 1 WHERE message_id = ?1")?
        .execute([message_id])?;
    Ok(())
}

/// Returns the new messages to tell the user about, the oldest first, and settles them, so that
/// each is only returned once. What is unsorted stays for later, unless it is among `given_up`.
/// Those that were read, moved or deleted meanwhile or sent by this account are left out. The
/// caller still has to check who sent them, because the first copy may be the one in the inbox.
pub fn take(
    tx: &Transaction<'_>,
    has_promotions: bool,
    given_up: &HashSet<i64>,
) -> Result<Vec<Arrival>> {
    let mut ready = HashSet::new();
    for new in pending(tx, has_promotions)? {
        match new.standing {
            Standing::Unsorted if !given_up.contains(&new.message_id) => continue,
            Standing::Unsorted | Standing::Ready => {
                ready.insert(new.message_id);
            }
            Standing::Promotion => {}
        }
        settle(tx, new.message_id)?;
    }
    let mut statement = tx.prepare_cached(
        "SELECT m.id, m.account_id, m.subject, m.from_json, m.received_at FROM messages m
         WHERE m.id = ?1
             AND EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
                 WHERE p.message_id = m.id AND f.role = 'inbox' AND p.seen = 0)
             AND NOT EXISTS (SELECT 1 FROM outbox_sightings WHERE message_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
                 WHERE p.message_id = m.id AND f.role = 'sent')
             AND NOT EXISTS (SELECT 1 FROM messages s
                 JOIN placements p ON p.message_id = s.id JOIN folders f ON f.id = p.folder_id
                 WHERE s.account_id = m.account_id
                     AND s.message_id_header = m.message_id_header AND f.role = 'sent')",
    )?;
    let mut arrivals = Vec::new();
    for id in ready {
        let arrival = statement.query_row([id], |row| {
            let arrival = Arrival {
                message_id: row.get(0)?,
                account_id: row.get(1)?,
                subject: row.get(2)?,
                from_json: row.get(3)?,
            };
            Ok((row.get::<_, i64>(4)?, arrival))
        });
        arrivals.extend(arrival.optional()?);
    }
    arrivals.sort_by_key(|(received_at, arrival)| (*received_at, arrival.message_id));
    Ok(arrivals.into_iter().map(|(_, arrival)| arrival).collect())
}
