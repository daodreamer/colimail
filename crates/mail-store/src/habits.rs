//! Whose messages the user deletes without looking at them.
//!
//! `dealings` has a row for every message to many people that the user has really looked at, or that
//! has gone from the inbox to the trash without that. Triggers collect the messages for which this
//! may have changed, and [`settle`] decides about them before the transaction ends, when they are
//! where they stay. So it does not matter whether the user or another program has moved them, and
//! what is undone in between or later does not count.
//!
//! [`step`] works out from the rows of a sender whether it is in `learned_senders`
//! ([`crate::sorting`] uses that). The rows outlive their messages.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    Result,
    moves::Origin,
    settings,
    sorting::{IS_OWN, Kind},
};

/// On how many days in a row the user has to delete what a sender writes without looking.
const DAYS: u32 = 4;
/// The same once they have looked at something. Who does that now and then wants to see it.
const DAYS_AFTER_A_LOOK: u32 = 15;
/// The same if only the time is known when the messages were received. They may have been deleted
/// together.
const DAYS_OF_OLDER: u32 = 8;
/// On how many days the user has to look at something of a learned sender until it is forgotten.
const LOOKS: u32 = 2;
/// What is less than this after the first message of a day belongs to the same day. This way, no
/// time zone matters, and cleaning up around midnight counts once.
const DAY: i64 = 24 * 3600;
/// How many days are kept of messages that are gone. More would change nothing.
const KEPT_DAYS: usize = 40;

/// How long a message has to be shown for a look, in milliseconds. After another one was deleted,
/// the next is shown whether the user wants that or not.
const LOOK: u32 = 2000;
const LOOK_AT_THE_NEXT: u32 = 5000;

const TRIGGERS: &str = "
    CREATE TEMP TABLE undecided (message_id INTEGER PRIMARY KEY);
    CREATE TEMP TABLE left_inbox (
        id INTEGER PRIMARY KEY, message_id INTEGER NOT NULL UNIQUE, seen INTEGER NOT NULL);
    CREATE TEMP TABLE read_elsewhere (message_id INTEGER PRIMARY KEY);

    CREATE TEMP TRIGGER habits_inbox_left AFTER DELETE ON main.placements
    WHEN (SELECT role FROM main.folders WHERE id = old.folder_id) = 'inbox' BEGIN
        INSERT OR IGNORE INTO left_inbox (message_id, seen) VALUES (old.message_id, old.seen);
    END;
    -- It may only be in the trash now.
    CREATE TEMP TRIGGER habits_other_left AFTER DELETE ON main.placements
    WHEN EXISTS (SELECT 1 FROM main.dealings
        WHERE message_id = old.message_id AND left_at IS NOT NULL AND address IS NULL) BEGIN
        INSERT OR IGNORE INTO undecided VALUES (old.message_id);
    END;
    CREATE TEMP TRIGGER habits_placed AFTER INSERT ON main.placements
    WHEN EXISTS (SELECT 1 FROM main.dealings WHERE message_id = new.message_id) BEGIN
        INSERT OR IGNORE INTO undecided VALUES (new.message_id);
    END;
    -- A change of the user that the server does not have yet is in `server_seen`.
    CREATE TEMP TRIGGER habits_read AFTER UPDATE OF seen ON main.placements
    WHEN new.seen > old.seen AND new.server_seen IS NULL BEGIN
        INSERT OR IGNORE INTO read_elsewhere VALUES (new.message_id);
    END;
    CREATE TEMP TRIGGER habits_valued AFTER UPDATE OF flagged, answered ON main.placements
    WHEN new.flagged > old.flagged OR new.answered > old.answered BEGIN
        INSERT OR IGNORE INTO undecided VALUES (new.message_id);
    END;
    CREATE TEMP TRIGGER habits_message AFTER UPDATE OF kind, is_bulk, sender_address ON main.messages
    WHEN EXISTS (SELECT 1 FROM main.dealings WHERE message_id = new.id) BEGIN
        INSERT OR IGNORE INTO undecided VALUES (new.id);
    END;

    CREATE TEMP TRIGGER habits_dealing_added AFTER INSERT ON main.dealings
    WHEN new.address IS NOT NULL BEGIN
        INSERT OR IGNORE INTO main.senders_to_learn VALUES (new.address);
    END;
    CREATE TEMP TRIGGER habits_dealing_changed AFTER UPDATE ON main.dealings
    WHEN (old.address, old.is_look, old.at) IS NOT (new.address, new.is_look, new.at) BEGIN
        INSERT OR IGNORE INTO main.senders_to_learn
            SELECT old.address WHERE old.address IS NOT NULL
            UNION SELECT new.address WHERE new.address IS NOT NULL;
    END;
    CREATE TEMP TRIGGER habits_dealing_removed AFTER DELETE ON main.dealings
    WHEN old.address IS NOT NULL BEGIN
        INSERT OR IGNORE INTO main.senders_to_learn VALUES (old.address);
    END;

    -- What the user says about a sender counts instead.
    CREATE TEMP TRIGGER habits_sender_chosen AFTER INSERT ON main.sorted_senders BEGIN
        INSERT OR IGNORE INTO main.senders_to_learn VALUES (new.address);
    END;
    CREATE TEMP TRIGGER habits_sender_open AFTER DELETE ON main.sorted_senders BEGIN
        INSERT OR IGNORE INTO main.senders_to_learn VALUES (old.address);
    END;
";

pub(crate) fn install(connection: &Connection) -> Result<()> {
    connection.execute_batch(TRIGGERS)?;
    Ok(())
}

/// The user has moved these to another place than the trash.
pub(crate) fn are_kept(tx: &Transaction<'_>, origins: &[Origin]) -> Result<()> {
    let mut forget = tx.prepare_cached("DELETE FROM temp.left_inbox WHERE message_id = ?1")?;
    for origin in origins {
        forget.execute([origin.message_id])?;
    }
    Ok(())
}

/// Runs `work`, which takes messages out of folders although nobody has moved or deleted them.
pub(crate) fn without_leaving<T>(
    tx: &Transaction<'_>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let last: i64 = tx.query_row(
        "SELECT ifnull(max(id), 0) FROM temp.left_inbox",
        [],
        |row| row.get(0),
    )?;
    let result = work()?;
    tx.execute("DELETE FROM temp.left_inbox WHERE id > ?1", [last])?;
    Ok(result)
}

/// The newest message, for [`arrived`].
pub(crate) fn newest(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx
        .prepare_cached("SELECT ifnull(max(id), 0) FROM messages")?
        .query_row([], |row| row.get(0))?)
}

/// Another program was faster with these messages, which the server has added to a folder since the
/// last sync. Those up to `newest` were known before.
pub(crate) fn arrived(tx: &Transaction<'_>, newest: i64, ids: &[(i64, bool)]) -> Result<()> {
    let mut deleted = tx.prepare_cached(
        "INSERT OR IGNORE INTO temp.left_inbox (message_id, seen)
         SELECT p.message_id, p.seen FROM placements p JOIN folders f ON f.id = p.folder_id
         WHERE p.message_id = ?1 AND f.role = 'trash'",
    )?;
    let mut read =
        tx.prepare_cached("INSERT OR IGNORE INTO temp.read_elsewhere (message_id) VALUES (?1)")?;
    for &(id, seen) in ids {
        if id > newest && deleted.execute([id])? == 0 && seen {
            read.execute([id])?;
        }
    }
    Ok(())
}

/// The part of a row in `dealings` that is remembered, not worked out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Dealing {
    was_read: bool,
    was_glanced: bool,
    left_at: Option<i64>,
    left_seen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Verdict {
    is_look: bool,
    at: i64,
    is_older: bool,
}

/// Decides about the messages that the transaction has changed so far. Every write transaction ends
/// with this, before [`crate::sorting::settle`]. `now` is in Unix seconds.
pub fn settle(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let ids: Vec<i64> = tx
        .prepare_cached(
            "SELECT message_id FROM temp.undecided UNION SELECT message_id FROM temp.left_inbox
             UNION SELECT message_id FROM temp.read_elsewhere",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if ids.is_empty() {
        return Ok(());
    }
    for id in ids {
        decide(tx, id, now)?;
    }
    for table in ["undecided", "left_inbox", "read_elsewhere"] {
        tx.prepare_cached(&format!("DELETE FROM temp.{table}"))?
            .execute([])?;
    }
    Ok(())
}

/// Where a message is, and what is marked there.
#[derive(Clone, Copy, Debug, Default)]
struct Places {
    all: u32,
    inbox: u32,
    junk: u32,
    trash: u32,
    seen: bool,
    is_valued: bool,
}

fn decide(tx: &Transaction<'_>, id: i64, now: i64) -> Result<()> {
    let message = tx
        .prepare_cached(&format!(
            "SELECT account_id, iif({IS_OWN}, NULL, sender_address), kind, is_bulk,
                 gm_msgid IS NOT NULL FROM messages m WHERE id = ?1"
        ))?
        .query_row([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<Kind>>(2)?,
                row.get::<_, Option<bool>>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })
        .optional()?;
    let Some((account_id, sender, kind, is_bulk, is_gmail)) = message else {
        return Ok(());
    };
    let before = tx
        .prepare_cached(
            "SELECT was_read, was_glanced, left_at, left_seen, is_look, at, is_older
             FROM dealings WHERE message_id = ?1",
        )?
        .query_row([id], |row| {
            let dealing = Dealing {
                was_read: row.get(0)?,
                was_glanced: row.get(1)?,
                left_at: row.get(2)?,
                left_seen: row.get(3)?,
            };
            let verdict = match (row.get(4)?, row.get(5)?) {
                (Some(is_look), Some(at)) => Some(Verdict {
                    is_look,
                    at,
                    is_older: row.get(6)?,
                }),
                _ => None,
            };
            Ok((dealing, verdict))
        })
        .optional()?;
    let (mut dealing, old) = before.unwrap_or_default();
    let places = tx
        .prepare_cached(
            "SELECT count(*), count(*) FILTER (WHERE f.role = 'inbox'),
                 count(*) FILTER (WHERE f.role = 'junk'), count(*) FILTER (WHERE f.role = 'trash'),
                 ifnull(max(p.seen), 0), ifnull(max(p.flagged OR p.answered), 0)
             FROM placements p JOIN folders f ON f.id = p.folder_id WHERE p.message_id = ?1",
        )?
        .query_row([id], |row| {
            Ok(Places {
                all: row.get(0)?,
                inbox: row.get(1)?,
                junk: row.get(2)?,
                trash: row.get(3)?,
                seen: row.get(4)?,
                is_valued: row.get(5)?,
            })
        })?;

    let left: Option<bool> = tx
        .prepare_cached("SELECT seen FROM temp.left_inbox WHERE message_id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    if let Some(seen) = left
        && dealing.left_at.is_none()
    {
        dealing.left_at = Some(now);
        dealing.left_seen = seen;
    }
    let is_elsewhere = places.all > places.inbox + places.junk + places.trash;
    // At Gmail, a message that is on its way to the trash can still be seen among all mail. Whether
    // it stays there is known after everything was synced.
    if places.inbox > 0 || places.junk > 0 || (is_elsewhere && !is_gmail) {
        dealing.left_at = None;
        dealing.left_seen = false;
    }
    dealing.was_read |= places.is_valued
        || tx
            .prepare_cached("SELECT 1 FROM temp.read_elsewhere WHERE message_id = ?1")?
            .exists([id])?;

    let is_deleted = places.all > 0 && places.trash == places.all;
    let verdict = if dealing.was_read {
        Some(true)
    } else if places.all == 0 {
        // It is gone, or will be found again somewhere.
        old.map(|old| old.is_look)
    } else if is_deleted && dealing.left_at.is_some() {
        Some((dealing.left_seen || places.seen) && !dealing.was_glanced)
    } else {
        None
    };
    save(
        tx,
        (id, account_id),
        dealing,
        verdict.map(|is_look| {
            let same = old.filter(|old| old.is_look == is_look);
            same.unwrap_or(Verdict {
                is_look,
                at: dealing.left_at.filter(|_| !dealing.was_read).unwrap_or(now),
                is_older: false,
            })
        }),
        &About {
            sender,
            kind,
            is_bulk,
        },
    )
}

/// What decides whether a message says anything about its sender.
struct About {
    sender: Option<String>,
    kind: Option<Kind>,
    is_bulk: Option<bool>,
}

impl About {
    /// The sender, if a verdict about the message counts for it. Looking at a bill does not show an
    /// interest in advertising, and nobody has to look at what may be a bill to need it.
    fn counts(&self, verdict: Verdict) -> Option<&str> {
        let is_telling = match self.kind {
            None | Some(Kind::Transaction) => false,
            Some(Kind::Offer | Kind::Other) => true,
            Some(Kind::Promotion | Kind::Doubtful | Kind::Discussion) => verdict.is_look,
        };
        self.sender
            .as_deref()
            .filter(|_| is_telling && self.is_bulk == Some(true))
    }
}

fn save(
    tx: &Transaction<'_>,
    (id, account_id): (i64, i64),
    dealing: Dealing,
    verdict: Option<Verdict>,
    about: &About,
) -> Result<()> {
    if about.is_bulk == Some(false) || (dealing == Dealing::default() && verdict.is_none()) {
        tx.prepare_cached("DELETE FROM dealings WHERE message_id = ?1")?
            .execute([id])?;
        return Ok(());
    }
    let address = verdict.and_then(|verdict| about.counts(verdict));
    let verdict = verdict.filter(|_| address.is_some());
    let values = params![
        id,
        account_id,
        dealing.was_read,
        dealing.was_glanced,
        dealing.left_at,
        dealing.left_seen,
        address,
        verdict.map(|verdict| verdict.is_look),
        verdict.map(|verdict| verdict.at),
        verdict.is_some_and(|verdict| verdict.is_older),
    ];
    // Not as an upsert, because that replaces the conflict handling in triggers.
    let updated = tx
        .prepare_cached(
            "UPDATE dealings SET account_id = ?2, was_read = ?3, was_glanced = ?4, left_at = ?5,
                 left_seen = ?6, address = ?7, is_look = ?8, at = ?9, is_older = ?10
             WHERE message_id = ?1",
        )?
        .execute(values)?;
    if updated == 0 {
        tx.prepare_cached(
            "INSERT INTO dealings (message_id, account_id, was_read, was_glanced, left_at,
                 left_seen, address, is_look, at, is_older)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?
        .execute(values)?;
    }
    Ok(())
}

/// How long the user has seen a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Showing {
    pub milliseconds: u32,
    /// It was only shown because the one before it has gone.
    pub is_next: bool,
    /// Whether it was unread before.
    pub was_unread: bool,
}

/// Records that a message was shown.
pub fn shown(tx: &Transaction<'_>, message_id: i64, showing: Showing) -> Result<()> {
    let limit = if showing.is_next {
        LOOK_AT_THE_NEXT
    } else {
        LOOK
    };
    let column = if showing.milliseconds >= limit {
        "was_read"
    } else if showing.was_unread {
        "was_glanced"
    } else {
        // It was read before, and this changes nothing about that.
        return Ok(());
    };
    // What was sent to one person says nothing.
    tx.prepare_cached(
        "INSERT OR IGNORE INTO dealings (message_id, account_id)
         SELECT id, account_id FROM messages WHERE id = ?1 AND is_bulk IS NOT 0",
    )?
    .execute([message_id])?;
    tx.prepare_cached(&format!(
        "UPDATE dealings SET {column} = 1 WHERE message_id = ?1"
    ))?
    .execute([message_id])?;
    tx.prepare_cached("INSERT OR IGNORE INTO temp.undecided VALUES (?1)")?
        .execute([message_id])?;
    Ok(())
}

/// All folders of an account are synced, and the messages that are in none are about to be removed:
/// somebody has deleted them for good. `is_orphan` is the condition for a message `m`.
pub(crate) fn are_gone(tx: &Transaction<'_>, account_id: i64, is_orphan: &str) -> Result<()> {
    let gone: Vec<(i64, About, Dealing)> = tx
        .prepare_cached(&format!(
            "SELECT m.id, iif({IS_OWN}, NULL, m.sender_address), m.kind, m.is_bulk,
                 d.was_read, d.was_glanced, d.left_at, d.left_seen
             FROM dealings d CROSS JOIN messages m ON m.id = d.message_id
             WHERE d.account_id = ?1 AND d.left_at IS NOT NULL AND d.address IS NULL
                 AND {is_orphan}
                 -- Some servers change a message when it is moved, so that it looks like another.
                 AND m.message_id_header IS NOT NULL AND NOT EXISTS (
                     SELECT 1 FROM messages same JOIN placements p ON p.message_id = same.id
                     JOIN folders f ON f.id = p.folder_id
                     WHERE same.account_id = m.account_id AND same.id <> m.id
                         AND same.message_id_header = m.message_id_header
                         AND f.role IS NOT 'trash')"
        ))?
        .query_map([account_id], |row| {
            Ok((
                row.get(0)?,
                About {
                    sender: row.get(1)?,
                    kind: row.get(2)?,
                    is_bulk: row.get(3)?,
                },
                Dealing {
                    was_read: row.get(4)?,
                    was_glanced: row.get(5)?,
                    left_at: row.get(6)?,
                    left_seen: row.get(7)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (id, about, dealing) in gone {
        let verdict = dealing.left_at.map(|at| Verdict {
            is_look: dealing.was_read || (dealing.left_seen && !dealing.was_glanced),
            at,
            is_older: false,
        });
        save(tx, (id, account_id), dealing, verdict, &about)?;
    }
    Ok(())
}

/// All folders of an account are synced: what has left the inbox and is anywhere but in the trash
/// was moved there.
pub(crate) fn are_settled(tx: &Transaction<'_>, account_id: i64) -> Result<()> {
    let kept: Vec<i64> = tx
        .prepare_cached(
            "SELECT message_id FROM dealings d
             WHERE account_id = ?1 AND left_at IS NOT NULL AND address IS NULL
                 AND EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
                     WHERE p.message_id = d.message_id AND f.role IS NOT 'trash')",
        )?
        .query_map([account_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in kept {
        tx.prepare_cached(
            "UPDATE dealings SET left_at = NULL, left_seen = 0 WHERE message_id = ?1",
        )?
        .execute([id])?;
        tx.prepare_cached("INSERT OR IGNORE INTO temp.undecided VALUES (?1)")?
            .execute([id])?;
    }
    // Nothing more will be known about those that are gone.
    tx.prepare_cached(
        "DELETE FROM dealings WHERE account_id = ?1 AND address IS NULL
             AND NOT EXISTS (SELECT 1 FROM messages WHERE id = message_id)",
    )?
    .execute([account_id])?;
    Ok(())
}

/// What the user has done with one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// In Unix seconds.
    pub at: i64,
    pub is_look: bool,
    /// Deleted before anything was recorded, so `at` is when it was received.
    pub is_older: bool,
}

/// Whether the user does not want to look at what a sender writes. `events` are in the order of
/// their times.
pub fn is_unwanted(events: &[Event]) -> bool {
    let mut is_learned = false;
    let (mut days, mut all_days, mut looks) = (0, 0, 0);
    let mut needed = DAYS;
    for day in days_of(events) {
        if day.iter().any(|event| event.is_look) {
            (days, all_days, needed) = (0, 0, DAYS_AFTER_A_LOOK);
            looks += 1;
            // What was kept before anything was recorded is all that speaks for the sender then.
            is_learned &= looks < LOOKS && day.iter().all(|event| !event.is_older);
            continue;
        }
        all_days += 1;
        days += u32::from(day.iter().any(|event| !event.is_older));
        if days >= needed || all_days >= needed.max(DAYS_OF_OLDER) {
            (is_learned, looks) = (true, 0);
        }
    }
    is_learned
}

fn days_of(events: &[Event]) -> impl DoubleEndedIterator<Item = &[Event]> {
    let mut days = Vec::new();
    let mut rest = events;
    while let Some(first) = rest.first() {
        let end = rest.partition_point(|event| event.at < first.at.saturating_add(DAY));
        let (day, others) = rest.split_at(end);
        days.push(day);
        rest = others;
    }
    days.into_iter()
}

/// Works out again for one sender whether the user wants to see what it writes. Returns whether
/// there was one to do.
pub(crate) fn step(tx: &Transaction<'_>) -> Result<bool> {
    let next: Option<String> = tx
        .prepare_cached("SELECT address FROM senders_to_learn LIMIT 1")?
        .query_row([], |row| row.get(0))
        .optional()?;
    let Some(address) = next else {
        return Ok(false);
    };
    let events: Vec<Event> = tx
        .prepare_cached(
            "SELECT at, is_look, is_older FROM dealings WHERE address = ?1 ORDER BY at, message_id",
        )?
        .query_map([&address], |row| {
            Ok(Event {
                at: row.get(0)?,
                is_look: row.get(1)?,
                is_older: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let is_chosen = crate::sorting::sender_choice(tx, &address)?.is_some();
    let change = if !is_chosen && is_unwanted(&events) {
        "INSERT OR IGNORE INTO learned_senders VALUES (?1)"
    } else {
        "DELETE FROM learned_senders WHERE address = ?1"
    };
    tx.prepare_cached(change)?.execute([&address])?;
    if let Some(oldest) = days_of(&events).rev().nth(KEPT_DAYS - 1) {
        tx.prepare_cached(
            "DELETE FROM dealings WHERE address = ?1 AND at < ?2
                 AND NOT EXISTS (SELECT 1 FROM messages WHERE id = message_id)",
        )?
        .execute(params![address, oldest[0].at])?;
    }
    tx.prepare_cached("DELETE FROM senders_to_learn WHERE address = ?1")?
        .execute([&address])?;
    Ok(true)
}

/// Whether [`step`] has something to do.
pub(crate) fn is_waiting(tx: &Transaction<'_>) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM senders_to_learn")?
        .exists([])?)
}

/// The keys in the `settings` table start with this, followed by the account.
const BEGUN: &str = "habits.begun.";

/// The accounts whose trash was not looked at yet, and is known completely.
pub fn to_begin(tx: &Transaction<'_>) -> Result<Vec<i64>> {
    let mut statement = tx.prepare_cached(
        "SELECT id FROM accounts a WHERE NOT EXISTS (SELECT 1 FROM settings WHERE key = ?1 || a.id)
             AND EXISTS (SELECT 1 FROM folders
                 WHERE account_id = a.id AND role = 'trash' AND backfill_uid_low = 1)
         ORDER BY id",
    )?;
    let ids = statement.query_map([BEGUN], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// Learns from what is in the trash of an account since before anything was recorded: what is unread
/// there was deleted without a look. Most of the rest may only have been marked as read because it
/// was shown after another one was deleted, so it says nothing. What was read and kept is a look.
pub fn begin(tx: &Transaction<'_>, account_id: i64) -> Result<()> {
    let found: Vec<(i64, i64, bool, About)> = tx
        .prepare(&format!(
            "WITH places AS (
                 SELECT p.message_id, min(ifnull(f.role, '') = 'trash') AS is_deleted,
                     max(p.seen OR p.flagged OR p.answered) AS is_read
                 FROM placements p JOIN folders f ON f.id = p.folder_id
                 WHERE f.account_id = ?1 AND ifnull(f.role, '') <> 'junk' GROUP BY p.message_id),
             telling AS (
                 SELECT m.id, m.received_at, sender_address, kind, is_deleted, is_read
                 FROM places CROSS JOIN messages m ON m.id = places.message_id
                 WHERE is_bulk = 1 AND sender_address IS NOT NULL AND NOT {IS_OWN}
                     AND NOT EXISTS (SELECT 1 FROM dealings WHERE message_id = m.id))
             SELECT id, received_at, is_read, sender_address, kind FROM telling
             WHERE is_deleted <> is_read AND sender_address IN (
                 SELECT sender_address FROM telling
                 WHERE is_deleted AND NOT is_read AND kind IN ('offer', 'other'))"
        ))?
        .query_map([account_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                About {
                    sender: row.get(3)?,
                    kind: row.get(4)?,
                    is_bulk: Some(true),
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (id, at, is_look, about) in found {
        let verdict = Verdict {
            is_look,
            at,
            is_older: true,
        };
        if about.counts(verdict).is_some() {
            let dealing = Dealing {
                was_read: is_look,
                left_at: (!is_look).then_some(at),
                ..Dealing::default()
            };
            save(tx, (id, account_id), dealing, Some(verdict), &about)?;
        }
    }
    settings::set(tx, &format!("{BEGUN}{account_id}"), "1")
}
