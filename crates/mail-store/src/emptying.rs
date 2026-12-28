//! Emptying the trash or the junk folder (DESIGN.md section 5). The messages are gone for good, so
//! whenever something is not certain, they stay.
//!
//! First [`contents`] finds what the user is asked about: placements, not messages. The same message
//! can also be in other folders, where it stays. After the user has agreed, [`plan`] saves the list in
//! one short transaction. Then every call of [`step`] deletes some of it like [`moves::delete`], so
//! other writes never have to wait long. It takes them off the plan in the same transaction, so this
//! can end anywhere, also with the process, and go on later.
//!
//! Between the question and its step, a message only stays in question while its placement is in the
//! folder and the user does not touch it. Another program that moves it, a folder that the server
//! has reset, and a folder that is used for something else now all take it off.
//!
//! Like the one of [`crate::read_all`], the plan is in the `settings` table.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    Result,
    drafts::{self, Mobility},
    folder_changes,
    folders::FolderRole,
    labels,
    moves::{self, Known, Origin, Placement},
    settings,
};

/// How many messages one [`step`] deletes.
pub const STEP: usize = 500;

/// The keys start with this, followed by a number with a fixed length.
const PREFIX: &str = "empty.";
/// Behind all of the keys: `/` follows `.`.
const END: &str = "empty/";

/// What the user is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub folder_id: i64,
    pub role: FolderRole,
    /// The newest first, so that what the user is looking at goes first.
    pub placements: Vec<i64>,
    /// How many others there are that have to stay for now: drafts that a window shows or that are
    /// not on the server yet, and messages at Gmail of which it is not clear where they are.
    pub kept: u32,
    /// Whether the server has older messages there that are not known here yet. They stay.
    pub has_older: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Only the trash and the junk folder can be emptied.
    NotABin,
    /// Gmail only deletes what is in the trash, and does not show that folder.
    NoTrash,
}

/// The role of a folder that can be emptied.
fn bin(tx: &Transaction<'_>, folder_id: i64) -> Result<Option<FolderRole>> {
    let folder = moves::find_folder(tx, folder_id)?.filter(|folder| folder.selectable);
    let role = folder.and_then(|folder| folder.role);
    if folder_changes::is_deleted(tx, folder_id)? {
        return Ok(None);
    }
    Ok(role.filter(|role| matches!(role, FolderRole::Trash | FolderRole::Junk)))
}

/// Finds everything that is in a folder now.
pub fn contents(
    tx: &Transaction<'_>,
    folder_id: i64,
) -> Result<std::result::Result<Contents, Refusal>> {
    let Some(role) = bin(tx, folder_id)? else {
        return Ok(Err(Refusal::NotABin));
    };
    let has_older = tx.query_row(
        "SELECT backfill_uid_low IS NOT 1 FROM folders WHERE id = ?1",
        [folder_id],
        |row| row.get(0),
    )?;
    let mut contents = Contents {
        folder_id,
        role,
        placements: Vec::new(),
        kept: 0,
        has_older,
    };
    // Reading each message as `step` does would take seconds in a large folder, so only those are
    // looked at that may have to stay.
    let mut statement = tx.prepare_cached(
        "SELECT p.id, p.message_id,
             EXISTS (SELECT 1 FROM drafts WHERE message_id = p.message_id)
                 OR EXISTS (SELECT 1 FROM messages WHERE id = p.message_id AND gm_msgid IS NOT NULL)
         FROM placements p WHERE p.folder_id = ?1 ORDER BY p.received_at DESC, p.id DESC",
    )?;
    let rows = statement.query_map([folder_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    for row in rows {
        let (id, message_id, is_special): (i64, i64, bool) = row?;
        if is_special {
            let known = moves::known(tx, message_id)?;
            if known.is_some_and(|known| known.is_gmail)
                && role == FolderRole::Junk
                && moves::trash_of(tx, folder_id)?.is_none()
            {
                return Ok(Err(Refusal::NoTrash));
            }
            if removable(tx, id, message_id, folder_id)?.is_none() {
                contents.kept += 1;
                continue;
            }
        }
        contents.placements.push(id);
    }
    Ok(Ok(contents))
}

/// Returns the placement if it is still in the folder, and nothing speaks against deleting it.
fn removable(
    tx: &Transaction<'_>,
    placement_id: i64,
    message_id: i64,
    folder_id: i64,
) -> Result<Option<(Known, Placement)>> {
    if drafts::mobility(tx, message_id)? != Mobility::Free || labels::has_goal(tx, message_id)? {
        return Ok(None);
    }
    let Some(known) = moves::known(tx, message_id)? else {
        return Ok(None);
    };
    let is_it = |p: &&Placement| p.id == placement_id && p.folder_id == folder_id;
    let Some(placement) = known.placements.iter().find(is_it).copied() else {
        return Ok(None);
    };
    if known.is_gmail && placement.role != Some(FolderRole::Trash) {
        // Moving it to the trash would take all labels away. A message in the junk folder has none, so
        // somebody has just moved it, or this is something that is not known here.
        let is_elsewhere = known.placements.iter().any(|p| {
            p.id != placement_id && !matches!(p.role, Some(FolderRole::All | FolderRole::Flagged))
        });
        if is_elsewhere || moves::trash_of(tx, folder_id)?.is_none() {
            return Ok(None);
        }
    }
    Ok(Some((known, placement)))
}

/// Saves that this is to be deleted. [`step`] does it. Returns `false` if the folder is used for
/// something else than when the user was asked.
pub fn plan(tx: &Transaction<'_>, contents: &Contents) -> Result<bool> {
    if bin(tx, contents.folder_id)? != Some(contents.role) {
        return Ok(false);
    }
    let last: Option<String> = tx.query_row(
        "SELECT max(key) FROM settings WHERE key > ?1 AND key < ?2",
        [PREFIX, END],
        |row| row.get(0),
    )?;
    let last = last.and_then(|key| key.strip_prefix(PREFIX)?.parse().ok());
    let first = last.map_or(0, |last: u64| last + 1);
    for (number, placements) in (first..).zip(contents.placements.chunks(STEP)) {
        let part = Part {
            folder_id: contents.folder_id,
            role: contents.role,
            placements: placements.to_vec(),
        };
        settings::set(tx, &format!("{PREFIX}{number:020}"), &part.write())?;
    }
    Ok(true)
}

/// Deletes the next messages of the plan, as far as they still are where the user saw them. Returns
/// the accounts that have something to send, or `None` if nothing is planned.
pub fn step(tx: &Transaction<'_>, now: i64) -> Result<Option<BTreeSet<i64>>> {
    let next: Option<(String, String)> = tx
        .prepare_cached(
            "SELECT key, value FROM settings WHERE key > ?1 AND key < ?2 ORDER BY key LIMIT 1",
        )?
        .query_row([PREFIX, END], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((key, value)) = next else {
        return Ok(None);
    };
    remove(tx, &key)?;
    let Some(part) = Part::read(&value) else {
        return Ok(Some(BTreeSet::new()));
    };
    if bin(tx, part.folder_id)? != Some(part.role) {
        return Ok(Some(BTreeSet::new()));
    }
    let mut find =
        tx.prepare_cached("SELECT message_id FROM placements WHERE id = ?1 AND folder_id = ?2")?;
    let mut chosen = Vec::with_capacity(part.placements.len());
    for id in part.placements {
        let message_id: Option<i64> = find
            .query_row([id, part.folder_id], |row| row.get(0))
            .optional()?;
        let Some(message_id) = message_id else {
            continue;
        };
        if let Some(found) = removable(tx, id, message_id, part.folder_id)? {
            chosen.push(found);
        }
    }
    Ok(Some(moves::purge(tx, chosen, now)?))
}

/// Takes messages off the plan that the user has just moved. They stay off if they come back.
pub(crate) fn leave_out(tx: &Transaction<'_>, origins: &[Origin]) -> Result<()> {
    let planned = tx
        .prepare_cached("SELECT key, value FROM settings WHERE key > ?1 AND key < ?2")?
        .query_map([PREFIX, END], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    if planned.is_empty() {
        return Ok(());
    }
    let moved: HashSet<_> = origins.iter().map(|origin| origin.placement_id).collect();
    for (key, value) in planned {
        let Some(mut part) = Part::read(&value) else {
            continue;
        };
        let before = part.placements.len();
        part.placements.retain(|id| !moved.contains(id));
        if part.placements.is_empty() {
            remove(tx, &key)?;
        } else if part.placements.len() < before {
            settings::set(tx, &key, &part.write())?;
        }
    }
    Ok(())
}

fn remove(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM settings WHERE key = ?1")?
        .execute(params![key])?;
    Ok(())
}

/// One row of the plan.
struct Part {
    folder_id: i64,
    role: FolderRole,
    placements: Vec<i64>,
}

impl Part {
    fn write(&self) -> String {
        let ids: Vec<_> = self.placements.iter().map(i64::to_string).collect();
        format!(
            "{} {} {}",
            self.folder_id,
            self.role.as_str(),
            ids.join(",")
        )
    }

    /// `None` if it is not exactly what [`Self::write`] writes. Then nothing is deleted.
    fn read(value: &str) -> Option<Self> {
        let mut words = value.split(' ');
        let folder_id = words.next()?.parse().ok()?;
        let role = match words.next()? {
            "trash" => FolderRole::Trash,
            "junk" => FolderRole::Junk,
            _ => return None,
        };
        let ids = words.next()?.split(',').map(|id| id.parse().ok());
        let placements = ids.collect::<Option<_>>()?;
        words.next().is_none().then_some(Self {
            folder_id,
            role,
            placements,
        })
    }
}
