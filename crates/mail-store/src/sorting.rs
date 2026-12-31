//! Which conversations of an inbox are shown as promotions.
//!
//! `placements.is_promotion` says so. It follows from what is known about the messages, their
//! senders and what the user has written, and only [`arrange`] writes it. Triggers collect the
//! conversations for which any of that has changed, and [`settle`] arranges them before the
//! transaction ends, so nothing that changes the data has to think of it.
//!
//! All messages of a conversation in an inbox are in the same place: if one of them belongs in the
//! inbox, they all stay there.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value as Json;

use crate::{Result, folders, habits, search, settings, text_enum::text_enum, threads};

text_enum!(
    /// What the content of a message says about it.
    Kind {
        /// About money, an order, a delivery, a booking or the safety of an account.
        Transaction = "transaction",
        /// Wants to sell something.
        Promotion = "promotion",
        /// Begins with something to sell, but that is not enough to be certain. It only is a
        /// promotion if its sender is known for them.
        Offer = "offer",
        /// Perhaps a transaction, has a file, or not everything could be read.
        Doubtful = "doubtful",
        /// From a mailing list that its members write to.
        Discussion = "discussion",
        /// Everything else.
        Other = "other",
    }
);

/// Why a message is among the promotions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The user has put it there.
    Chosen,
    /// The user has put another message of its sender there, and it wants to sell something as well.
    Sender,
    /// Its kind is [`Kind::Promotion`].
    Content,
    /// The user deletes what its sender writes to many people without looking ([`crate::habits`]),
    /// and it is a [`Kind::Offer`].
    Learned,
}

/// Which part of a folder is shown. Only inboxes have promotions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Everything,
    /// Without the promotions.
    Main,
    Promotions,
}

impl Section {
    /// The condition for the placements in it, to add to others.
    pub(crate) fn condition(self) -> &'static str {
        match self {
            Self::Everything => "",
            Self::Main => "AND is_promotion = 0",
            Self::Promotions => "AND is_promotion = 1",
        }
    }
}

/// The threads to arrange before the transaction ends, and the addresses whose messages belong to
/// more of them. A message without a thread is in no folder yet.
const TRIGGERS: &str = "
    CREATE TEMP TABLE unsorted (thread_id INTEGER PRIMARY KEY);
    CREATE TEMP TABLE unsorted_senders (address TEXT PRIMARY KEY) WITHOUT ROWID;

    -- Every message that is saved comes through here. One without a reason to be a promotion changes
    -- nothing in a conversation without any. This has to know every reason in `why`.
    CREATE TEMP TRIGGER sorting_placement_added AFTER INSERT ON main.placements
    WHEN EXISTS (SELECT 1 FROM main.placements WHERE thread_id = new.thread_id AND is_promotion = 1)
        OR EXISTS (SELECT 1 FROM main.messages m WHERE id = new.message_id
            AND (kind = 'promotion' OR chosen_promotion = 1
                OR EXISTS (SELECT 1 FROM main.sorted_senders WHERE address = m.sender_address)
                OR EXISTS (SELECT 1 FROM main.learned_senders WHERE address = m.sender_address)))
    BEGIN
        INSERT OR IGNORE INTO unsorted VALUES (new.thread_id);
    END;
    CREATE TEMP TRIGGER sorting_placement_changed AFTER UPDATE OF thread_id, draft ON main.placements
    WHEN old.thread_id <> new.thread_id OR old.draft <> new.draft BEGIN
        INSERT OR IGNORE INTO unsorted VALUES (new.thread_id);
    END;
    CREATE TEMP TRIGGER sorting_placement_removed AFTER DELETE ON main.placements BEGIN
        INSERT OR IGNORE INTO unsorted VALUES (old.thread_id);
    END;

    CREATE TEMP TRIGGER sorting_message
    AFTER UPDATE OF kind, chosen_promotion, sender_address, is_bulk ON main.messages
    WHEN new.thread_id IS NOT NULL AND (old.kind IS NOT new.kind
        OR old.chosen_promotion IS NOT new.chosen_promotion
        OR old.sender_address IS NOT new.sender_address OR old.is_bulk IS NOT new.is_bulk)
    BEGIN
        INSERT OR IGNORE INTO unsorted VALUES (new.thread_id);
    END;

    CREATE TEMP TRIGGER sorting_sender_added AFTER INSERT ON main.sorted_senders BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (new.address);
    END;
    CREATE TEMP TRIGGER sorting_sender_changed AFTER UPDATE ON main.sorted_senders
    WHEN old.is_promotion <> new.is_promotion BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (new.address);
    END;
    CREATE TEMP TRIGGER sorting_sender_removed AFTER DELETE ON main.sorted_senders BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (old.address);
    END;

    CREATE TEMP TRIGGER sorting_sender_learned AFTER INSERT ON main.learned_senders BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (new.address);
    END;
    CREATE TEMP TRIGGER sorting_sender_forgotten AFTER DELETE ON main.learned_senders BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (old.address);
    END;

    -- The first time that the user writes to somebody. New rows start at 0. This happens for many
    -- addresses during a sync, but only matters for what would be a promotion.
    CREATE TEMP TRIGGER sorting_address_written AFTER UPDATE OF written ON main.addresses
    WHEN (old.written > 0) <> (new.written > 0) BEGIN
        INSERT OR IGNORE INTO unsorted SELECT thread_id FROM main.messages
            WHERE sender_address = lower(new.address) AND kind = 'promotion'
                AND account_id = new.account_id AND thread_id IS NOT NULL;
        INSERT OR IGNORE INTO unsorted_senders
            SELECT address FROM main.learned_senders WHERE address = lower(new.address);
    END;

    -- What the user sends from one account can arrive in another.
    CREATE TEMP TRIGGER sorting_account_added AFTER INSERT ON main.accounts BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (lower(new.email));
    END;
    CREATE TEMP TRIGGER sorting_account_changed AFTER UPDATE OF email ON main.accounts
    WHEN old.email <> new.email BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (lower(old.email)), (lower(new.email));
    END;
    CREATE TEMP TRIGGER sorting_account_removed AFTER DELETE ON main.accounts BEGIN
        INSERT OR IGNORE INTO unsorted_senders VALUES (lower(old.email));
    END;

    CREATE TEMP TRIGGER sorting_folder AFTER UPDATE OF role ON main.folders
    WHEN old.role IS NOT new.role
        AND (old.role IN ('inbox', 'sent') OR new.role IN ('inbox', 'sent')) BEGIN
        INSERT OR IGNORE INTO unsorted
            SELECT DISTINCT thread_id FROM main.placements WHERE folder_id = new.id;
    END;
";

pub(crate) fn install(connection: &Connection) -> Result<()> {
    connection.execute_batch(TRIGGERS)?;
    Ok(())
}

/// Arranges all conversations that the transaction has changed so far. Every write transaction ends
/// with this. Whoever needs the result earlier can call it as well.
pub fn settle(tx: &Transaction<'_>) -> Result<()> {
    let addresses: Vec<String> = tx
        .prepare_cached("SELECT address FROM temp.unsorted_senders")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let threads: Vec<i64> = tx
        .prepare_cached("SELECT thread_id FROM temp.unsorted")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut threads = BTreeSet::from_iter(threads);
    for address in &addresses {
        threads.extend(search::threads_from(tx, address)?);
    }
    if !addresses.is_empty() {
        tx.execute("DELETE FROM temp.unsorted_senders", [])?;
    }
    if threads.is_empty() {
        return Ok(());
    }
    for thread in threads {
        arrange(tx, thread)?;
    }
    tx.execute("DELETE FROM temp.unsorted", [])?;
    Ok(())
}

/// What a folder has of a conversation.
struct Part {
    folder_id: i64,
    /// Whether nothing of it belongs in the inbox itself.
    is_promotion: bool,
    /// Whether anything of it is marked as not a promotion, and as one.
    is_marked: [bool; 2],
}

/// Puts a conversation where it belongs, in every folder that it is in.
fn arrange(tx: &Transaction<'_>, thread_id: i64) -> Result<()> {
    // Other folders have no promotions, unless they were an inbox until now.
    let mut statement = tx.prepare_cached(&format!(
        "SELECT {FACTS}, p.folder_id, p.is_promotion, f.role IS 'inbox'
         FROM placements p CROSS JOIN folders f ON f.id = p.folder_id
         CROSS JOIN messages m ON m.id = p.message_id
         WHERE p.thread_id = ?1 AND (f.role = 'inbox' OR f.promotion_count > 0)
         ORDER BY p.folder_id, p.received_at DESC, p.id DESC"
    ))?;
    let mut has_written = None;
    let mut parts: Vec<Part> = Vec::new();
    let mut rows = statement.query([thread_id])?;
    while let Some(row) = rows.next()? {
        let folder_id = row.get(FACT_COUNT)?;
        let is_promotion: bool = row.get(FACT_COUNT + 1)?;
        let is_inbox = row.get(FACT_COUNT + 2)?;
        if parts.last().is_none_or(|part| part.folder_id != folder_id) {
            parts.push(Part {
                folder_id,
                is_promotion: is_inbox,
                is_marked: [false; 2],
            });
        }
        let part = parts.last_mut().expect("it was just added");
        part.is_marked[usize::from(is_promotion)] = true;
        if part.is_promotion && why(tx, &Facts::from_row(row)?, &mut has_written)?.is_none() {
            part.is_promotion = false;
        }
    }
    drop(rows);
    for part in parts {
        if part.is_marked[usize::from(!part.is_promotion)] {
            tx.prepare_cached(
                "UPDATE placements SET is_promotion = ?3
                 WHERE thread_id = ?1 AND folder_id = ?2 AND is_promotion <> ?3",
            )?
            .execute(params![thread_id, part.folder_id, part.is_promotion])?;
        }
    }
    Ok(())
}

/// What is known about the message `m`.
const FACTS: &str = "m.account_id, m.thread_id, m.sender_address, m.kind, m.chosen_promotion,
    (SELECT is_promotion FROM sorted_senders WHERE address = m.sender_address), m.is_bulk,
    EXISTS (SELECT 1 FROM learned_senders WHERE address = m.sender_address)";

struct Facts {
    account_id: i64,
    thread_id: i64,
    sender: Option<String>,
    kind: Option<Kind>,
    chosen: Option<bool>,
    chosen_for_sender: Option<bool>,
    is_bulk: Option<bool>,
    is_learned: bool,
}

/// How many columns [`FACTS`] has.
const FACT_COUNT: usize = 8;

impl Facts {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            account_id: row.get(0)?,
            thread_id: row.get(1)?,
            sender: row.get(2)?,
            kind: row.get(3)?,
            chosen: row.get(4)?,
            chosen_for_sender: row.get(5)?,
            is_bulk: row.get(6)?,
            is_learned: row.get(7)?,
        })
    }
}

/// Why a message belongs among the promotions, or `None` if it belongs in the inbox. What comes
/// first decides. `has_written` keeps the result of [`has_written_in`] for the other messages of the
/// conversation, which can have any number of them.
fn why(
    tx: &Transaction<'_>,
    message: &Facts,
    has_written: &mut Option<bool>,
) -> Result<Option<Reason>> {
    if let Some(is_promotion) = message.chosen {
        return Ok(is_promotion.then_some(Reason::Chosen));
    }
    // Many use one address for everything, so a sender only decides about what looks like advertising
    // itself. A bill that the rules do not recognize looks like nothing.
    if !matches!(message.kind, Some(Kind::Promotion | Kind::Offer)) {
        return Ok(None);
    }
    if let Some(is_promotion) = message.chosen_for_sender {
        return Ok(is_promotion.then_some(Reason::Sender));
    }
    let reason = match message.kind {
        Some(Kind::Promotion) => Reason::Content,
        // What was sent to one person may be from somebody who expects an answer.
        Some(Kind::Offer) if message.is_learned && message.is_bulk == Some(true) => Reason::Learned,
        _ => return Ok(None),
    };
    // This takes longer to find out, and matters for few messages.
    if has_written_to(tx, message)? {
        return Ok(None);
    }
    let has_written = match *has_written {
        Some(known) => known,
        None => *has_written.insert(has_written_in(tx, message.thread_id)?),
    };
    Ok((!has_written).then_some(reason))
}

/// Whether the user has written to the sender of a message.
fn has_written_to(tx: &Transaction<'_>, message: &Facts) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM addresses WHERE address = ?1 AND account_id = ?2 AND written > 0",
        )?
        .exists(params![message.sender, message.account_id])?)
}

/// Whether a conversation has something that the user has sent. A draft may still be discarded.
fn has_written_in(tx: &Transaction<'_>, thread_id: i64) -> Result<bool> {
    Ok(tx
        .prepare_cached(&format!(
            "SELECT 1 FROM placements p CROSS JOIN folders f ON f.id = p.folder_id
             CROSS JOIN messages m ON m.id = p.message_id
             WHERE p.thread_id = ?1 AND p.draft = 0 AND (f.role = 'sent' OR {IS_OWN})"
        ))?
        .exists([thread_id])?)
}

/// Why a message is among the promotions. `None` if it is not.
pub fn reason(tx: &Transaction<'_>, message_id: i64) -> Result<Option<Reason>> {
    let facts = tx
        .prepare_cached(&format!(
            "SELECT {FACTS} FROM messages m WHERE id = ?1
                 AND EXISTS (SELECT 1 FROM placements WHERE message_id = m.id AND is_promotion = 1)"
        ))?
        .query_row([message_id], Facts::from_row)
        .optional()?;
    facts.map_or(Ok(None), |facts| why(tx, &facts, &mut None))
}

/// Records what the content of a message says, according to this version of the rules.
pub fn set_kind(tx: &Transaction<'_>, message_id: i64, kind: Kind, rules: u32) -> Result<()> {
    tx.prepare_cached("UPDATE messages SET kind = ?2, kind_rules = ?3 WHERE id = ?1")?
        .execute(params![message_id, kind, rules])?;
    Ok(())
}

/// Records whether a message was sent to many people, if its headers were not asked for that before.
pub fn set_bulk(tx: &Transaction<'_>, message_id: i64, is_bulk: bool) -> Result<()> {
    tx.prepare_cached("UPDATE messages SET is_bulk = ?2 WHERE id = ?1 AND is_bulk IS NULL")?
        .execute(params![message_id, is_bulk])?;
    Ok(())
}

/// Records where the user wants these messages: among the promotions or in the inbox. `None` takes
/// that back. One message in the inbox keeps its conversation there, so this needs all of them that
/// are in the inbox ([`crate::threads::in_folders`]).
pub fn choose(tx: &Transaction<'_>, messages: &[i64], is_promotion: Option<bool>) -> Result<()> {
    let mut update = tx.prepare_cached(
        "UPDATE messages SET chosen_promotion = ?2 WHERE id = ?1 AND chosen_promotion IS NOT ?2",
    )?;
    for id in messages {
        update.execute(params![id, is_promotion])?;
    }
    Ok(())
}

/// Whether a message is shown among the promotions.
pub fn is_promotion(tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM placements WHERE message_id = ?1 AND is_promotion = 1";
    Ok(tx.prepare_cached(query)?.exists([message_id])?)
}

/// The version of the rules that [`outdated`] has nothing left for.
const SORTED: &str = "sorting.rules";

/// Whether every downloaded message was sorted according to this version of the rules, as far as
/// that is possible.
pub fn is_complete(tx: &Transaction<'_>, rules: u32) -> Result<bool> {
    Ok(settings::get(tx, SORTED)?.is_some_and(|known| known == rules.to_string()))
}

pub fn set_complete(tx: &Transaction<'_>, rules: u32) -> Result<()> {
    settings::set(tx, SORTED, &rules.to_string())
}

/// The downloaded messages that were sorted according to other rules or not at all: first those in
/// an inbox, the newest first, and then the others. This looks at every message.
pub fn outdated(tx: &Transaction<'_>, rules: u32) -> Result<Vec<i64>> {
    let mut statement = tx.prepare(
        "SELECT id FROM messages
         WHERE blob_key IS NOT NULL AND kind_rules IS NOT ?1
         ORDER BY EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = messages.id AND f.role = 'inbox') DESC, received_at DESC, id DESC",
    )?;
    let ids = statement.query_map([rules], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// What the user corrects: always whole conversations, and who has written the messages that they
/// have chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Subject {
    pub messages: Vec<i64>,
    pub senders: Vec<String>,
}

/// Finds what putting these messages among the promotions or in the inbox concerns. Messages that
/// are in no inbox are left out.
pub fn of_messages(tx: &Transaction<'_>, ids: &[i64], is_promotion: bool) -> Result<Subject> {
    let mut find = tx.prepare_cached(
        "SELECT p.thread_id FROM placements p JOIN folders f ON f.id = p.folder_id
         WHERE p.message_id = ?1 AND f.role = 'inbox' LIMIT 1",
    )?;
    let (mut threads, mut chosen) = (Vec::new(), Vec::new());
    for id in ids {
        if let Some(thread) = find.query_row([id], |row| row.get(0)).optional()? {
            threads.push(thread);
            chosen.push(*id);
        }
    }
    subject(tx, threads, &chosen, is_promotion)
}

/// The same for whole conversations. The user sees who has written the newest message of each.
pub fn of_conversations(
    tx: &Transaction<'_>,
    threads: &[i64],
    is_promotion: bool,
) -> Result<Subject> {
    let mut find = tx.prepare_cached(&format!(
        "SELECT m.id FROM placements p CROSS JOIN folders f ON f.id = p.folder_id
         CROSS JOIN messages m ON m.id = p.message_id
         WHERE p.thread_id = ?1 AND f.role = 'inbox' AND NOT {IS_OWN}
         ORDER BY p.received_at DESC, p.id DESC LIMIT 1"
    ))?;
    let mut chosen = Vec::new();
    for thread in threads {
        let newest = find.query_row([thread], |row| row.get::<_, i64>(0));
        chosen.extend(newest.optional()?);
    }
    subject(tx, threads.to_vec(), &chosen, is_promotion)
}

/// Whether the user has sent the message `m` from any account.
pub(crate) const IS_OWN: &str =
    "EXISTS (SELECT 1 FROM accounts WHERE email = m.sender_address COLLATE NOCASE)";

fn subject(
    tx: &Transaction<'_>,
    mut threads: Vec<i64>,
    chosen: &[i64],
    is_promotion: bool,
) -> Result<Subject> {
    threads.sort_unstable();
    threads.dedup();
    // Putting a transaction among the promotions says nothing about advertising of its sender.
    let mut find = tx.prepare_cached(&format!(
        "SELECT m.sender_address FROM messages m WHERE id = ?1 AND sender_address IS NOT NULL
             AND NOT {IS_OWN} AND NOT (?2 AND kind IS 'transaction')"
    ))?;
    let mut senders = BTreeSet::new();
    for id in chosen {
        let sender = find.query_row(params![id, is_promotion], |row| row.get::<_, String>(0));
        senders.extend(sender.optional()?);
    }
    Ok(Subject {
        messages: threads::in_folders(tx, &threads, &folders::inboxes(tx)?)?,
        senders: senders.into_iter().collect(),
    })
}

/// What a [`correct`] has changed, to take it back.
#[derive(Clone, Debug, Default)]
pub struct Correction {
    is_promotion: bool,
    /// With what the user had chosen before.
    messages: Vec<(i64, Option<bool>)>,
    senders: Vec<(String, Option<bool>)>,
}

impl Correction {
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.senders.is_empty()
    }

    pub fn messages(&self) -> usize {
        self.messages.len()
    }
}

/// Puts messages among the promotions or in the inbox, because the user says so, and plans the same
/// for what else these senders want to sell. Nothing else of them moves. That can be a lot, so
/// [`step`] does it later, one sender in each transaction.
pub fn correct(
    tx: &Transaction<'_>,
    messages: &[i64],
    senders: &[String],
    is_promotion: bool,
) -> Result<Correction> {
    let mut correction = Correction {
        is_promotion,
        ..Correction::default()
    };
    let mut find = tx.prepare_cached("SELECT chosen_promotion FROM messages WHERE id = ?1")?;
    for &id in messages {
        let before: Option<Option<bool>> = find.query_row([id], |row| row.get(0)).optional()?;
        if let Some(before) = before.filter(|before| *before != Some(is_promotion)) {
            correction.messages.push((id, before));
        }
    }
    choose(tx, messages, Some(is_promotion))?;
    for sender in senders {
        let before = planned_choice(tx, sender)?;
        if before != Some(is_promotion) {
            plan(tx, sender, Some(is_promotion))?;
            correction.senders.push((sender.clone(), before));
        }
    }
    Ok(correction)
}

/// Takes back a [`correct`], except what the user has decided differently since then. Returns the
/// messages that are as before. The senders follow with [`step`].
pub fn take_back(tx: &Transaction<'_>, correction: &Correction) -> Result<Vec<i64>> {
    let made = Some(correction.is_promotion);
    let mut update = tx.prepare_cached(
        "UPDATE messages SET chosen_promotion = ?2 WHERE id = ?1 AND chosen_promotion IS ?3",
    )?;
    let mut messages = Vec::new();
    for (id, before) in &correction.messages {
        if update.execute(params![id, before, made])? > 0 {
            messages.push(*id);
        }
    }
    for (sender, before) in &correction.senders {
        if planned_choice(tx, sender)? == made {
            plan(tx, sender, *before)?;
        }
    }
    Ok(messages)
}

/// The keys of the planned choices in the `settings` table start with this, followed by the address.
const PREFIX: &str = "sorting.sender.";
/// Behind all of the keys: `/` follows `.`.
const END: &str = "sorting.sender/";

fn plan(tx: &Transaction<'_>, address: &str, is_promotion: Option<bool>) -> Result<()> {
    let choice = serde_json::to_string(&is_promotion).expect("plain values serialize");
    settings::set(tx, &format!("{PREFIX}{address}"), &choice)
}

/// Where the user wants what this address sends, also if [`step`] has not come to it yet.
fn planned_choice(tx: &Transaction<'_>, address: &str) -> Result<Option<bool>> {
    match settings::get(tx, &format!("{PREFIX}{address}"))? {
        Some(choice) => Ok(serde_json::from_str(&choice).unwrap_or_default()),
        None => sender_choice(tx, address),
    }
}

/// Whether [`step`] has something to do.
pub fn is_planned(tx: &Transaction<'_>) -> Result<bool> {
    let query = "SELECT 1 FROM settings WHERE key > ?1 AND key < ?2";
    Ok(tx.prepare_cached(query)?.exists([PREFIX, END])? || habits::is_waiting(tx)?)
}

/// Carries out the plan of [`correct`] and [`take_back`] for one sender, or learns what the user
/// thinks of one ([`crate::habits`]). Returns whether there was one.
pub fn step(tx: &Transaction<'_>) -> Result<bool> {
    let next: Option<(String, String)> = tx
        .prepare_cached("SELECT key, value FROM settings WHERE key > ?1 AND key < ?2 LIMIT 1")?
        .query_row([PREFIX, END], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((key, choice)) = next else {
        return habits::step(tx);
    };
    let choice = serde_json::from_str(&choice).unwrap_or_default();
    choose_sender(tx, &key[PREFIX.len()..], choice)?;
    settings::remove(tx, &key)?;
    Ok(true)
}

/// The value of `messages.sender_address`, which has to be saved together with `from_json`.
pub(crate) fn sender_of(from_json: Option<&str>) -> Option<String> {
    let list: Json = serde_json::from_str(from_json?).ok()?;
    match &list.as_array()?[..] {
        // As `lower` in SQL does it.
        [only] => Some(only["email"].as_str()?.to_ascii_lowercase()),
        _ => None,
    }
}

/// The sender of a message as [`choose_sender`] needs it. `None` if there is not exactly one.
pub fn sender(tx: &Transaction<'_>, message_id: i64) -> Result<Option<String>> {
    let sender = tx
        .prepare_cached("SELECT sender_address FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| row.get(0))
        .optional()?;
    Ok(sender.flatten())
}

/// Where the user wants what this address sends.
pub fn sender_choice(tx: &Transaction<'_>, address: &str) -> Result<Option<bool>> {
    Ok(tx
        .prepare_cached("SELECT is_promotion FROM sorted_senders WHERE address = ?1")?
        .query_row([address], |row| row.get(0))
        .optional()?)
}

/// Records where the user wants what this address has to sell ([`Kind::Promotion`] and
/// [`Kind::Offer`]), except messages that were chosen themselves. Everything else is in the inbox
/// anyway. `None` takes that back.
pub fn choose_sender(
    tx: &Transaction<'_>,
    address: &str,
    is_promotion: Option<bool>,
) -> Result<()> {
    let Some(is_promotion) = is_promotion else {
        tx.execute("DELETE FROM sorted_senders WHERE address = ?1", [address])?;
        return Ok(());
    };
    // Not as an upsert, because that replaces the conflict handling in triggers.
    let update = "UPDATE sorted_senders SET is_promotion = ?2 WHERE address = ?1";
    if tx.execute(update, params![address, is_promotion])? == 0 {
        let insert = "INSERT INTO sorted_senders (address, is_promotion) VALUES (?1, ?2)";
        tx.execute(insert, params![address, is_promotion])?;
    }
    Ok(())
}
