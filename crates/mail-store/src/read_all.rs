//! Marking everything in a mailbox as read, however much that is (DESIGN.md section 5).
//!
//! First [`unread`] finds the messages, which the user is asked about. What arrives later is not among
//! them. After the user has agreed, [`plan`] saves their IDs in one short transaction. Then every call
//! of [`step`] marks some of them like [`operations::set_flag`], so other writes never have to wait
//! long. A step also takes its messages off the plan, in the same transaction. So this can end
//! anywhere, also with the process, and go on later without losing or repeating anything.
//!
//! The plan is in the `settings` table, some IDs in each row, because it is only there for a moment.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    Result,
    operations::{self, Flag},
    settings,
};

/// How many messages one [`step`] marks.
pub const STEP: usize = 1000;

/// The keys start with this, followed by a number. The numbers have the same length, so that the
/// keys have their order.
const PREFIX: &str = "read_all.";
/// Behind all of the keys: `/` follows `.`.
const END: &str = "read_all/";

/// The unread messages of some folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unread {
    /// The newest first, so that what the user is looking at changes first.
    pub messages: Vec<i64>,
    /// How many the folders show as unread. That is more if one of them has a message twice.
    pub count: u32,
}

pub fn unread(tx: &Transaction<'_>, folders: &[i64]) -> Result<Unread> {
    let mut statement = tx.prepare_cached(
        "SELECT received_at, message_id FROM placements WHERE folder_id = ?1 AND seen = 0",
    )?;
    let mut found: Vec<(i64, i64)> = Vec::new();
    for folder in folders {
        let rows = statement.query_map([folder], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for row in rows {
            found.push(row?);
        }
    }
    let count = u32::try_from(found.len()).unwrap_or(u32::MAX);
    found.sort_unstable_by(|a, b| b.cmp(a));
    let mut known = HashSet::with_capacity(found.len());
    let messages = found.into_iter().map(|(_, id)| id);
    Ok(Unread {
        messages: messages.filter(|&id| known.insert(id)).collect(),
        count,
    })
}

/// Saves that these messages are to be marked as read. [`step`] does it.
pub fn plan(tx: &Transaction<'_>, messages: &[i64]) -> Result<()> {
    let last: Option<String> = tx.query_row(
        "SELECT max(key) FROM settings WHERE key > ?1 AND key < ?2",
        [PREFIX, END],
        |row| row.get(0),
    )?;
    let last = last.and_then(|key| key.strip_prefix(PREFIX)?.parse().ok());
    let first = last.map_or(0, |last: u64| last + 1);
    for (number, messages) in (first..).zip(messages.chunks(STEP)) {
        settings::set(tx, &format!("{PREFIX}{number:020}"), &write(messages))?;
    }
    Ok(())
}

/// Marks the next messages of the plan. Returns the accounts that have something to send, or `None` if
/// nothing is planned.
pub fn step(tx: &Transaction<'_>, now: i64) -> Result<Option<BTreeSet<i64>>> {
    let next: Option<(String, String)> = tx
        .prepare_cached(
            "SELECT key, value FROM settings WHERE key > ?1 AND key < ?2 ORDER BY key LIMIT 1",
        )?
        .query_row([PREFIX, END], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((key, messages)) = next else {
        return Ok(None);
    };
    remove(tx, &key)?;
    let accounts = operations::set_flag(tx, &read(&messages), Flag::Seen, true, now)?;
    Ok(Some(accounts))
}

/// Takes messages off the plan, because the user has just decided something else about them.
pub(crate) fn leave_out(tx: &Transaction<'_>, messages: &[i64]) -> Result<()> {
    let planned = tx
        .prepare_cached("SELECT key, value FROM settings WHERE key > ?1 AND key < ?2")?
        .query_map([PREFIX, END], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    if planned.is_empty() {
        return Ok(());
    }
    let messages: HashSet<_> = messages.iter().copied().collect();
    for (key, value) in planned {
        let before = read(&value);
        let mut left = before.clone();
        left.retain(|id| !messages.contains(id));
        if left.is_empty() {
            remove(tx, &key)?;
        } else if left.len() < before.len() {
            settings::set(tx, &key, &write(&left))?;
        }
    }
    Ok(())
}

fn remove(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM settings WHERE key = ?1")?
        .execute(params![key])?;
    Ok(())
}

fn write(messages: &[i64]) -> String {
    let ids: Vec<_> = messages.iter().map(i64::to_string).collect();
    ids.join(",")
}

fn read(value: &str) -> Vec<i64> {
    value.split(',').filter_map(|id| id.parse().ok()).collect()
}
