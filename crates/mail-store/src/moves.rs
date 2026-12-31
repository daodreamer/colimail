//! Moving and deleting messages.
//!
//! A moved message is in its new folder at once. Its placement has a negative UID there until the
//! server has given it one. As long as the server still has the message in the old folder, a row in
//! `departures` says so, which keeps sync from showing it there again.
//!
//! Usually the server tells the new UIDs ([`complete`]). If it does not, or if its answer was lost,
//! sync finds the message in the new folder and recognizes it ([`find_again`]). If a move is given
//! up, nothing is restored from memory: the folders are compared with the server again.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::{
    Result,
    drafts::{self, Mobility},
    emptying, folder_changes,
    folders::{self, Folder, FolderRole},
    habits, labels,
    messages::Traits,
    operations::{self, Batch, Change},
    threads,
};

/// What happened to a request of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The accounts that have something to send.
    pub accounts: BTreeSet<i64>,
    /// How many messages could not be moved, because there is no suitable folder in their account.
    pub impossible: u32,
    /// How many messages stayed because they are drafts that a window shows, or of which the server
    /// does not have the latest version.
    pub open_drafts: u32,
    pub unsent_drafts: u32,
    /// Those that are in the outbox.
    pub sending_drafts: u32,
    /// Where the messages were that were moved, for [`undo`].
    pub origins: Vec<Origin>,
}

/// Where a message was before the user has moved it. This is only kept in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub message_id: i64,
    pub(crate) placement_id: i64,
    pub(crate) from: i64,
    pub(crate) to: i64,
    /// At Gmail: the new folder had the message already, so it has only lost the label `from`.
    pub(crate) is_merged: bool,
    /// At Gmail: the other folders that it has left at the same time.
    pub(crate) others: Vec<i64>,
}

/// What came of [`undo`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undone {
    /// The accounts that have something to send.
    pub accounts: BTreeSet<i64>,
    /// The messages that are back.
    pub messages: Vec<i64>,
    /// How many stay where they are: somebody has moved them on, or their old folder is gone.
    pub left: u32,
}

impl Outcome {
    pub fn merge(&mut self, other: Self) {
        self.accounts.extend(other.accounts);
        self.impossible += other.impossible;
        self.open_drafts += other.open_drafts;
        self.unsent_drafts += other.unsent_drafts;
        self.sending_drafts += other.sending_drafts;
        self.origins.extend(other.origins);
    }

    /// Whether a message can be moved. A draft becomes an ordinary message by that.
    fn takes(&mut self, tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
        match drafts::mobility(tx, message_id)? {
            Mobility::Free => {
                drafts::let_go(tx, message_id)?;
                return Ok(true);
            }
            Mobility::Open(_) => self.open_drafts += 1,
            Mobility::Unsent(_) => self.unsent_drafts += 1,
            Mobility::Sending => self.sending_drafts += 1,
        }
        Ok(false)
    }
}

/// Where a message is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub(crate) id: i64,
    pub(crate) message_id: i64,
    pub(crate) folder_id: i64,
    /// `None` until the server has given it one.
    pub(crate) uid: Option<u32>,
    pub(crate) role: Option<FolderRole>,
}

impl Placement {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let uid: i64 = row.get(3)?;
        Ok(Self {
            id: row.get(0)?,
            message_id: row.get(1)?,
            folder_id: row.get(2)?,
            uid: u32::try_from(uid).ok(),
            role: row.get(4)?,
        })
    }
}

/// The account of a message, whether that is at Gmail, and where the message is.
pub(crate) struct Known {
    pub(crate) account_id: i64,
    pub(crate) is_gmail: bool,
    pub(crate) placements: Vec<Placement>,
}

pub(crate) fn known(tx: &Transaction<'_>, message_id: i64) -> Result<Option<Known>> {
    let message = tx
        .prepare_cached("SELECT account_id, gm_msgid IS NOT NULL FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((account_id, is_gmail)) = message else {
        return Ok(None);
    };
    Ok(Some(Known {
        account_id,
        is_gmail,
        placements: placements(tx, message_id)?,
    }))
}

/// Folders that the user has deleted are left out. Their messages are on the way to the trash.
pub(crate) fn placements(tx: &Transaction<'_>, message_id: i64) -> Result<Vec<Placement>> {
    let placements = tx
        .prepare_cached(
            "SELECT p.id, p.message_id, p.folder_id, p.uid, f.role
             FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = ?1
                 AND NOT EXISTS (SELECT 1 FROM operations
                     WHERE folder_id = f.id AND kind = 'delete_folder' AND state <> 'failed')
             ORDER BY p.id",
        )?
        .query_map([message_id], Placement::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(placements)
}

impl Known {
    /// Which copies the user means who looks at the message in one of the folders `within`. If it
    /// is in none of these, for example in search results, all copies are meant.
    ///
    /// At Gmail, the folders are labels of one message. Only one of them is replaced. All mail and
    /// the starred messages are no labels: the first cannot be left, and leaving the other would
    /// remove the star.
    fn meant(&self, within: &[i64]) -> Vec<Placement> {
        let inside: Vec<_> = self
            .placements
            .iter()
            .filter(|placement| within.contains(&placement.folder_id))
            .copied()
            .collect();
        if !self.is_gmail {
            return if inside.is_empty() {
                self.placements.clone()
            } else {
                inside
            };
        }
        let rank = |placement: &Placement| match placement.role {
            Some(FolderRole::All) => 4,
            Some(FolderRole::Flagged) => 5,
            _ if within.contains(&placement.folder_id) => 0,
            Some(FolderRole::Inbox) => 1,
            Some(FolderRole::Sent | FolderRole::Drafts) => 3,
            _ => 2,
        };
        self.placements
            .iter()
            .min_by_key(|p| rank(p))
            .copied()
            .into_iter()
            .collect()
    }
}

/// The selectable folder of an account with this role.
pub(crate) fn with_role(
    tx: &Transaction<'_>,
    account_id: i64,
    role: FolderRole,
) -> Result<Option<i64>> {
    let folder = tx
        .prepare_cached(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = ?2 AND selectable = 1
             ORDER BY id LIMIT 1",
        )?
        .query_row(params![account_id, role], |row| row.get(0))
        .optional()?;
    Ok(folder)
}

/// Collects the operations of one request: one for each pair of folders. An operation disappears as
/// soon as nothing is left to do for its messages, also while the request goes on with others.
pub(crate) struct Queue<'a> {
    pub(crate) tx: &'a Transaction<'a>,
    now: i64,
    operations: BTreeMap<(i64, Change), i64>,
    /// One for each account, for restoring labels.
    labels: BTreeMap<i64, i64>,
    /// Whether other changes may be sent first.
    can_wait: bool,
}

impl<'a> Queue<'a> {
    fn new(tx: &'a Transaction<'a>, now: i64) -> Self {
        Self {
            tx,
            now,
            operations: BTreeMap::new(),
            labels: BTreeMap::new(),
            can_wait: false,
        }
    }

    /// The operation that restores labels in an account.
    pub(crate) fn labels(&mut self, account_id: i64) -> Result<i64> {
        if let Some(&id) = self.labels.get(&account_id)
            && operations::exists(self.tx, id)?
        {
            return Ok(id);
        }
        let id = operations::queue_labels(self.tx, account_id, self.now)?;
        self.labels.insert(account_id, id);
        Ok(id)
    }

    fn operation(&mut self, account_id: i64, change: Change) -> Result<i64> {
        if let Some(&id) = self.operations.get(&(account_id, change))
            && operations::exists(self.tx, id)?
        {
            return Ok(id);
        }
        let id = operations::queue(self.tx, account_id, change, self.can_wait, self.now)?;
        self.operations.insert((account_id, change), id);
        Ok(id)
    }

    /// Moves a placement to another folder, or deletes it for good. Returns what it takes to undo
    /// that, if it can be undone.
    fn send(
        &mut self,
        known: &Known,
        placement: Placement,
        to: Option<i64>,
    ) -> Result<Option<Origin>> {
        let tx = self.tx;
        if labels::has_goal(tx, placement.message_id)? {
            let Some(to) = to else {
                // As soon as it is there.
                let from = placement.folder_id;
                let operation_id = self.operation(known.account_id, Change::Delete { from })?;
                depart(tx, operation_id, placement)?;
                remove(tx, placement.id)?;
                return Ok(None);
            };
            return labels::change(self, known, placement, to).map(Some);
        }
        let mut origin = to.map(|to| Origin {
            message_id: placement.message_id,
            placement_id: placement.id,
            from: placement.folder_id,
            to,
            is_merged: false,
            others: Vec::new(),
        });
        operations::forget_failed_move(tx, placement.message_id)?;
        if to.is_none() && known.is_gmail {
            // Deleting it in its old folder would only take a label away. So it first goes to the
            // trash, and is deleted there.
            let from = placement.folder_id;
            let operation_id = self.operation(known.account_id, Change::Delete { from })?;
            depart(tx, operation_id, placement)?;
            remove(tx, placement.id)?;
            return Ok(None);
        }
        let start = unsent_start(tx, placement)?;
        if to == Some(start.folder_id) {
            // It is back where the server has it.
            place(tx, placement.id, start.folder_id, start.uid)?;
            return Ok(origin);
        }
        let change = match to {
            Some(to) => Change::Move {
                from: start.folder_id,
                to,
            },
            None => Change::Delete {
                from: start.folder_id,
            },
        };
        let operation_id = self.operation(known.account_id, change)?;
        depart(tx, operation_id, start)?;
        let Some(to) = to else {
            remove(tx, placement.id)?;
            return Ok(None);
        };
        if !known.is_gmail {
            place(tx, placement.id, to, None)?;
            return Ok(origin);
        }

        let leaves_all = leaves_all(tx, to)?;
        // Read again, because taking a move back can have restored some.
        let others = placements(tx, placement.message_id)?;
        let mut has_label = false;
        let mut left = Vec::new();
        for other in others.into_iter().filter(|p| p.id != placement.id) {
            if other.folder_id == to {
                has_label = true;
            } else if leaves_all {
                // It leaves all other folders as well.
                let start = unsent_start(tx, other)?;
                depart(tx, operation_id, start)?;
                remove(tx, other.id)?;
                left.push(other.folder_id);
            }
        }
        if has_label {
            remove(tx, placement.id)?;
        } else {
            place(tx, placement.id, to, None)?;
        }
        // Taking a move back can have restored others for a moment, which the user has not seen.
        left.retain(|folder| known.placements.iter().any(|p| p.folder_id == *folder));
        if let Some(origin) = &mut origin {
            origin.is_merged = has_label;
            origin.others = left;
        }
        Ok(origin)
    }
}

/// Whether a message at Gmail has no labels in this folder.
fn leaves_all(tx: &Transaction<'_>, folder: i64) -> Result<bool> {
    let folder = find_folder(tx, folder)?;
    Ok(folder.is_some_and(|f| matches!(f.role, Some(FolderRole::Trash | FolderRole::Junk))))
}

/// Whether messages of an account can be moved to a folder.
pub(crate) fn is_usable(tx: &Transaction<'_>, account_id: i64, folder: i64) -> Result<bool> {
    let exists = tx
        .prepare_cached(
            "SELECT 1 FROM folders WHERE id = ?1 AND account_id = ?2 AND selectable = 1",
        )?
        .exists([folder, account_id])?;
    Ok(exists && !folder_changes::is_deleted(tx, folder)?)
}

/// Takes back what the user has done with messages: they return to where they were. Unsent changes
/// are dropped. Everything else is another move, which waits until the result of the first one is
/// known ([`folder`]). Only messages count that still are where they were moved to.
pub fn undo(tx: &Transaction<'_>, origins: &[Origin], now: i64) -> Result<Undone> {
    let mut queue = Queue::new(tx, now);
    let mut undone = Undone::default();
    // The last one first, as they were done.
    for origin in origins.iter().rev() {
        match take_back(&mut queue, origin)? {
            Some(account_id) => {
                undone.accounts.insert(account_id);
                undone.messages.push(origin.message_id);
            }
            None => undone.left += 1,
        }
    }
    Ok(undone)
}

/// Returns the account of the message if it is back.
fn take_back(queue: &mut Queue<'_>, origin: &Origin) -> Result<Option<i64>> {
    let tx = queue.tx;
    let Some(known) = known(tx, origin.message_id)? else {
        return Ok(None);
    };
    let there = |p: &&Placement| p.folder_id == origin.to;
    let same = |p: &&Placement| there(p) && p.id == origin.placement_id;
    let placements = &known.placements;
    // Sync may have found it as another placement.
    let placement = placements.iter().find(same);
    let Some(&placement) = placement.or_else(|| placements.iter().find(there)) else {
        return Ok(None);
    };
    if !is_usable(tx, known.account_id, origin.from)?
        || !Outcome::default().takes(tx, origin.message_id)?
    {
        return Ok(None);
    }
    if known.is_gmail {
        labels::undo(queue, &known, placement, origin)?;
    } else {
        queue.send(&known, placement, Some(origin.from))?;
    }
    Ok(Some(known.account_id))
}

/// Returns where the server has a message, and takes back a move there that was not sent yet.
fn unsent_start(tx: &Transaction<'_>, placement: Placement) -> Result<Placement> {
    let last: Option<(i64, i64, i64, Option<u32>)> = tx
        .prepare_cached(
            "SELECT id, operation_id, folder_id, uid FROM departures WHERE placement_id = ?1
             ORDER BY operation_id DESC LIMIT 1",
        )?
        .query_row([placement.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let Some((id, operation_id, folder_id, uid)) = last else {
        return Ok(placement);
    };
    if !operations::is_unsent(tx, operation_id)? {
        return Ok(placement);
    }
    // The other labels of a message at Gmail that left together with this one.
    let others: Vec<(i64, i64, Option<u32>)> = tx
        .prepare_cached(
            "SELECT placement_id, folder_id, uid FROM departures
             WHERE operation_id = ?1 AND message_id = ?2 AND id <> ?3
                 AND NOT EXISTS (SELECT 1 FROM placements WHERE id = placement_id)",
        )?
        .query_map(params![operation_id, placement.message_id, id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (other_id, folder_id, uid) in others {
        copy(tx, placement.id, other_id, folder_id, uid)?;
        // An earlier move of it can still be on its way.
        tx.prepare_cached("DELETE FROM departures WHERE operation_id = ?1 AND placement_id = ?2")?
            .execute([operation_id, other_id])?;
    }
    tx.prepare_cached("DELETE FROM departures WHERE id = ?1")?
        .execute([id])?;
    Ok(Placement {
        folder_id,
        uid,
        ..placement
    })
}

/// Records that the server still has a message somewhere.
fn depart(tx: &Transaction<'_>, operation_id: i64, start: Placement) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO departures (operation_id, message_id, folder_id, uid, placement_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![
        operation_id,
        start.message_id,
        start.folder_id,
        start.uid,
        start.id
    ])?;
    Ok(())
}

pub(crate) fn remove(tx: &Transaction<'_>, placement_id: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM placements WHERE id = ?1")?
        .execute([placement_id])?;
    Ok(())
}

/// An ID for another placement. They are never used again, not even those of deleted rows.
pub(crate) fn new_id(tx: &Transaction<'_>) -> Result<i64> {
    let id = "UPDATE sqlite_sequence SET seq = seq + 1 WHERE name = 'placements' RETURNING seq";
    Ok(tx.prepare_cached(id)?.query_row([], |row| row.get(0))?)
}

/// Puts an existing placement into another folder. It is deleted and added again, because the
/// counts and the newest messages of the conversations depend on that.
fn place(tx: &Transaction<'_>, id: i64, folder_id: i64, uid: Option<u32>) -> Result<()> {
    copy(tx, id, id, folder_id, uid)
}

pub(crate) fn copy(
    tx: &Transaction<'_>,
    from: i64,
    id: i64,
    folder_id: i64,
    uid: Option<u32>,
) -> Result<()> {
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS moving AS SELECT * FROM main.placements LIMIT 0",
    )?;
    tx.prepare_cached("INSERT INTO temp.moving SELECT * FROM main.placements WHERE id = ?1")?
        .execute([from])?;
    if from == id {
        remove(tx, id)?;
    }
    let uid = uid.map_or(-id, i64::from);
    // What says where it is listed is found out again.
    tx.prepare_cached(
        "UPDATE temp.moving SET id = ?1, folder_id = ?2, uid = ?3, is_latest = 0, is_promotion = 0",
    )?
    .execute([id, folder_id, uid])?;
    let (thread_id, received_at) = tx
        .prepare_cached("SELECT thread_id, received_at FROM temp.moving")?
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    tx.prepare_cached("INSERT INTO main.placements SELECT * FROM temp.moving")?
        .execute([])?;
    tx.prepare_cached("DELETE FROM temp.moving")?.execute([])?;
    threads::placed(tx, id, thread_id, folder_id, received_at)
}

/// Moves messages to a folder of their account. `within` are the folders that the user is looking
/// at, see [`Known::meant`].
pub fn move_to(
    tx: &Transaction<'_>,
    messages: &[i64],
    within: &[i64],
    to: i64,
    now: i64,
) -> Result<Outcome> {
    let mut queue = Queue::new(tx, now);
    let mut outcome = Outcome::default();
    let account = tx.query_row(
        "SELECT account_id FROM folders WHERE id = ?1 AND selectable = 1",
        [to],
        |row| row.get(0),
    );
    let mut account: Option<i64> = account.optional()?;
    if folder_changes::is_deleted(tx, to)? {
        account = None;
    }
    for &message_id in messages {
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        if account != Some(known.account_id) || known.placements.is_empty() {
            outcome.impossible += 1;
            continue;
        }
        if !outcome.takes(tx, message_id)? {
            continue;
        }
        for placement in known.meant(within) {
            if placement.folder_id != to {
                let origin = queue.send(&known, placement, Some(to))?;
                outcome.origins.extend(origin);
            }
        }
        outcome.accounts.insert(known.account_id);
    }
    if find_folder(tx, to)?.is_some_and(|folder| folder.role != Some(FolderRole::Trash)) {
        habits::are_kept(tx, &outcome.origins)?;
    }
    emptying::leave_out(tx, &outcome.origins)?;
    Ok(outcome)
}

/// Moves messages to the archive of their account. At Gmail, that is taking them out of the inbox.
pub fn archive(
    tx: &Transaction<'_>,
    messages: &[i64],
    within: &[i64],
    now: i64,
) -> Result<Outcome> {
    let mut queue = Queue::new(tx, now);
    let mut outcome = Outcome::default();
    for &message_id in messages {
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        let role = if known.is_gmail {
            FolderRole::All
        } else {
            FolderRole::Archive
        };
        let Some(to) = with_role(tx, known.account_id, role)? else {
            outcome.impossible += 1;
            continue;
        };
        if !outcome.takes(tx, message_id)? {
            continue;
        }
        let meant = if known.is_gmail {
            let inbox = |p: &&Placement| p.role == Some(FolderRole::Inbox);
            known
                .placements
                .iter()
                .find(inbox)
                .copied()
                .into_iter()
                .collect()
        } else {
            known.meant(within)
        };
        for placement in meant {
            if placement.folder_id != to {
                let origin = queue.send(&known, placement, Some(to))?;
                outcome.origins.extend(origin);
            }
        }
        outcome.accounts.insert(known.account_id);
    }
    habits::are_kept(tx, &outcome.origins)?;
    emptying::leave_out(tx, &outcome.origins)?;
    Ok(outcome)
}

/// Moves messages to the junk folder of their account, or those that are there to its inbox. The
/// server learns from that what the user takes for junk.
pub fn junk(
    tx: &Transaction<'_>,
    messages: &[i64],
    within: &[i64],
    is_junk: bool,
    now: i64,
) -> Result<Outcome> {
    let mut queue = Queue::new(tx, now);
    let mut outcome = Outcome::default();
    let role = if is_junk {
        FolderRole::Junk
    } else {
        FolderRole::Inbox
    };
    for &message_id in messages {
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        let Some(to) = with_role(tx, known.account_id, role)? else {
            outcome.impossible += 1;
            continue;
        };
        let mut meant = known.meant(within);
        // What is not in the junk folder is not junk already.
        meant.retain(|p| (p.role == Some(FolderRole::Junk)) != is_junk);
        if meant.is_empty() || !outcome.takes(tx, message_id)? {
            continue;
        }
        for placement in meant {
            let origin = queue.send(&known, placement, Some(to))?;
            outcome.origins.extend(origin);
        }
        outcome.accounts.insert(known.account_id);
    }
    habits::are_kept(tx, &outcome.origins)?;
    emptying::leave_out(tx, &outcome.origins)?;
    Ok(outcome)
}

/// How a copy of a message is deleted.
enum Deletion {
    ToTrash(i64),
    ForGood,
    /// Deleting a message at Gmail anywhere but in the trash only removes the label.
    Impossible,
}

fn deletion(tx: &Transaction<'_>, known: &Known, placement: &Placement) -> Result<Deletion> {
    if placement.role == Some(FolderRole::Trash) {
        return Ok(Deletion::ForGood);
    }
    Ok(match with_role(tx, known.account_id, FolderRole::Trash)? {
        Some(trash) => Deletion::ToTrash(trash),
        None if known.is_gmail => Deletion::Impossible,
        None => Deletion::ForGood,
    })
}

/// How many of the messages [`delete`] would delete for good, because they are in the trash already
/// or their account has none, or because the server does not have the latest version of a draft.
pub fn count_final(tx: &Transaction<'_>, messages: &[i64], within: &[i64]) -> Result<u32> {
    let mut count = 0;
    for &message_id in messages {
        match drafts::mobility(tx, message_id)? {
            Mobility::Free => {}
            Mobility::Open(_) | Mobility::Sending => continue,
            Mobility::Unsent(_) => {
                count += 1;
                continue;
            }
        }
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        for placement in known.meant(within) {
            if matches!(deletion(tx, &known, &placement)?, Deletion::ForGood) {
                count += 1;
                break;
            }
        }
    }
    Ok(count)
}

/// Moves messages to the trash. Those that would be deleted for good are only touched if `for_good`
/// is set, which the user must have confirmed.
pub fn delete(
    tx: &Transaction<'_>,
    messages: &[i64],
    within: &[i64],
    for_good: bool,
    now: i64,
) -> Result<Outcome> {
    let mut queue = Queue::new(tx, now);
    let mut outcome = Outcome::default();
    for &message_id in messages {
        if let Mobility::Unsent(draft_id) = drafts::mobility(tx, message_id)? {
            if for_good {
                outcome.accounts.extend(drafts::discard(tx, draft_id)?);
            }
            continue;
        }
        if !outcome.takes(tx, message_id)? {
            continue;
        }
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        for placement in known.meant(within) {
            let origin = match deletion(tx, &known, &placement)? {
                Deletion::ToTrash(trash) => queue.send(&known, placement, Some(trash))?,
                Deletion::ForGood if for_good => queue.send(&known, placement, None)?,
                Deletion::ForGood => continue,
                Deletion::Impossible => {
                    outcome.impossible += 1;
                    continue;
                }
            };
            outcome.origins.extend(origin);
            outcome.accounts.insert(known.account_id);
        }
    }
    emptying::leave_out(tx, &outcome.origins)?;
    Ok(outcome)
}

/// The trash of the account that a folder belongs to.
pub(crate) fn trash_of(tx: &Transaction<'_>, folder_id: i64) -> Result<Option<i64>> {
    let account_id = tx
        .prepare_cached("SELECT account_id FROM folders WHERE id = ?1")?
        .query_row([folder_id], |row| row.get(0))
        .optional()?;
    match account_id {
        Some(account_id) => with_role(tx, account_id, FolderRole::Trash),
        None => Ok(None),
    }
}

/// Deletes messages for good from the trash or the junk folder, see [`crate::emptying`]. Other
/// changes do not have to wait until the server has done that. Returns the accounts that have
/// something to send.
///
/// Gmail only deletes what is in the trash. Messages from elsewhere go there first. They have a
/// `departures` row for each of the two steps from the beginning, and the second one waits until
/// their UIDs in the trash are known. So it never affects anything else that is there.
pub(crate) fn purge(
    tx: &Transaction<'_>,
    chosen: Vec<(Known, Placement)>,
    now: i64,
) -> Result<BTreeSet<i64>> {
    let mut queue = Queue::new(tx, now);
    queue.can_wait = true;
    let mut accounts = BTreeSet::new();
    for (known, mut placement) in chosen {
        // The latest version of a draft is on the server, or it would not be here.
        drafts::let_go(tx, placement.message_id)?;
        if known.is_gmail && placement.role != Some(FolderRole::Trash) {
            let Some(trash) = with_role(tx, known.account_id, FolderRole::Trash)? else {
                continue;
            };
            queue.send(&known, placement, Some(trash))?;
            placement = Placement {
                folder_id: trash,
                uid: None,
                role: Some(FolderRole::Trash),
                ..placement
            };
        }
        queue.send(&known, placement, None)?;
        accounts.insert(known.account_id);
    }
    Ok(accounts)
}

/// Repeats a move or deletion that failed, for the messages that still are where they were.
pub(crate) fn again(
    tx: &Transaction<'_>,
    messages: &[i64],
    from: i64,
    to: Option<i64>,
    now: i64,
) -> Result<BTreeSet<i64>> {
    if let Some(to) = to {
        let target = tx.query_row("SELECT 1 FROM folders WHERE id = ?1", [to], |_| Ok(()));
        if target.optional()?.is_none() || folder_changes::is_deleted(tx, to)? {
            return Ok(BTreeSet::new());
        }
    }
    let mut queue = Queue::new(tx, now);
    let mut origins = Vec::new();
    let mut accounts = BTreeSet::new();
    for &message_id in messages {
        if !Outcome::default().takes(tx, message_id)? {
            continue;
        }
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        for &placement in known.placements.iter().filter(|p| p.folder_id == from) {
            origins.extend(queue.send(&known, placement, to)?);
            accounts.insert(known.account_id);
        }
    }
    emptying::leave_out(tx, &origins)?;
    Ok(accounts)
}

/// Repeats giving messages at Gmail a label for which that has failed.
pub(crate) fn label_again(
    tx: &Transaction<'_>,
    messages: &[i64],
    to: i64,
    now: i64,
) -> Result<BTreeSet<i64>> {
    let mut queue = Queue::new(tx, now);
    let mut accounts = BTreeSet::new();
    for &message_id in messages {
        if let Some(known) = known(tx, message_id)?.filter(|known| known.is_gmail) {
            labels::add(&mut queue, &known, message_id, to)?;
            accounts.insert(known.account_id);
        }
    }
    Ok(accounts)
}

/// A departure `d` that has to wait, because the result of an earlier move of the same message is
/// unknown. The message may be in either folder, and the only copy could be deleted when the first
/// one is sent again.
const IS_SETTLED: &str = "NOT EXISTS (SELECT 1 FROM departures earlier
    WHERE earlier.placement_id = d.placement_id AND earlier.operation_id < d.operation_id)";

/// Returns a folder in which messages of the operation can be found on the server.
pub(crate) fn folder(tx: &Transaction<'_>, operation_id: i64) -> Result<Option<Folder>> {
    let folder = tx
        .prepare_cached(&format!(
            "SELECT f.* FROM departures d CROSS JOIN folders f ON f.id = d.folder_id
             WHERE d.operation_id = ?1 AND d.uid IS NOT NULL AND f.uidvalidity IS NOT NULL
                 AND {IS_SETTLED}
             ORDER BY d.id LIMIT 1"
        ))?
        .query_row([operation_id], Folder::from_row)
        .optional()?;
    Ok(folder)
}

/// Returns messages of the operation in a folder with their UIDs, and whether they are copied
/// already, which then holds for all of them.
pub(crate) fn to_send(
    tx: &Transaction<'_>,
    operation_id: i64,
    folder_id: i64,
    limit: i64,
) -> Result<(Vec<(i64, u32)>, bool)> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT message_id, uid FROM departures d
         WHERE operation_id = ?1 AND folder_id = ?2 AND uid IS NOT NULL AND is_copied = ?3
             AND {IS_SETTLED}
         ORDER BY uid LIMIT ?4"
    ))?;
    for is_copied in [true, false] {
        let messages = statement
            .query_map(params![operation_id, folder_id, is_copied, limit], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !messages.is_empty() {
            return Ok((messages, is_copied));
        }
    }
    Ok((Vec::new(), false))
}

/// Gives a placement in a folder the UID that it has there.
fn settle_uid(tx: &Transaction<'_>, column: &str, id: i64, folder: i64, uid: u32) -> Result<()> {
    let updated = tx
        .prepare_cached(&format!(
            "UPDATE OR IGNORE placements SET uid = ?3
             WHERE {column} = ?1 AND folder_id = ?2 AND uid < 0"
        ))?
        .execute(params![id, folder, uid])?;
    if updated == 0 {
        // Sync has found it already, as another placement.
        tx.prepare_cached(&format!(
            "DELETE FROM placements WHERE {column} = ?1 AND folder_id = ?2 AND uid < 0
                 AND EXISTS (SELECT 1 FROM placements WHERE folder_id = ?2 AND uid = ?3)"
        ))?
        .execute(params![id, folder, uid])?;
    }
    Ok(())
}

/// Returns those of the next messages to copy ([`to_send`]) that nobody could tell apart from
/// others: their copy in another folder would look like a new message.
pub fn nameless(
    tx: &Transaction<'_>,
    operation_id: i64,
    folder_id: i64,
    limit: usize,
) -> Result<Vec<(i64, u32)>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT message_id, uid FROM (
             SELECT message_id, uid FROM departures d
             WHERE operation_id = ?1 AND folder_id = ?2 AND uid IS NOT NULL AND is_copied = 0
                 AND {IS_SETTLED}
             ORDER BY uid LIMIT ?3)
         WHERE EXISTS (SELECT 1 FROM messages
             WHERE id = message_id AND gm_msgid IS NULL AND message_id_header IS NULL)"
    ))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let messages = statement.query_map([operation_id, folder_id, limit], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(messages.collect::<rusqlite::Result<_>>()?)
}

/// Records that the new folder has the messages, while the old one still has them as well.
/// `new_uids` has the UIDs in the old folder with those in the new one, as far as they are known.
pub fn copied(tx: &Transaction<'_>, batch: &Batch, new_uids: &[(u32, u32)]) -> Result<()> {
    let Change::Move { to, .. } = batch.change else {
        return Ok(());
    };
    let new_uids: BTreeMap<_, _> = new_uids.iter().copied().collect();
    for (message_id, uid) in &batch.messages {
        tx.prepare_cached("UPDATE departures SET is_copied = 1 WHERE folder_id = ?1 AND uid = ?2")?
            .execute([batch.folder_id, i64::from(*uid)])?;
        if let Some(&new_uid) = new_uids.get(uid) {
            arrive(tx, batch, (*message_id, *uid), to, new_uid)?;
        }
    }
    Ok(())
}

/// Records the UID that a message has in its new folder.
fn arrive(
    tx: &Transaction<'_>,
    batch: &Batch,
    (message_id, uid): (i64, u32),
    to: i64,
    new_uid: u32,
) -> Result<()> {
    let placement_id: Option<i64> = tx
        .prepare_cached("SELECT placement_id FROM departures WHERE folder_id = ?1 AND uid = ?2")?
        .query_row(params![batch.folder_id, uid], |row| row.get(0))
        .optional()?;
    let Some(placement_id) = placement_id else {
        return Ok(());
    };
    // The user may have moved it on in the meantime. Then this is where the next move starts.
    let moved_on = tx
        .prepare_cached(
            "UPDATE OR IGNORE departures SET uid = ?3
             WHERE placement_id = ?1 AND folder_id = ?2 AND uid IS NULL",
        )?
        .execute(params![placement_id, to, new_uid])?;
    if moved_on > 0 || labels::arrived(tx, message_id, to, new_uid)? {
        return Ok(());
    }
    settle_uid(tx, "id", placement_id, to, new_uid)
}

/// Records that the server has moved or deleted the messages. `new_uids` is as in [`copied`].
/// Returns the folders that sync has to check soon, because something about them is not known.
pub fn complete(
    tx: &Transaction<'_>,
    batch: &Batch,
    new_uids: &[(u32, u32)],
) -> Result<Vec<Folder>> {
    let to = match batch.change {
        _ if labels::is_own(tx, batch.operation_id)? => {
            return labels::complete(tx, batch, new_uids);
        }
        Change::Move { to, .. } => Some(to),
        _ => None,
    };
    copied(tx, batch, new_uids)?;
    let new_folder = to.map(|to| find_folder(tx, to)).transpose()?.flatten();
    let leaves_all = to.map(|to| leaves_all(tx, to)).transpose()? == Some(true);
    for (message_id, uid) in &batch.messages {
        tx.prepare_cached("DELETE FROM departures WHERE folder_id = ?1 AND uid = ?2")?
            .execute([batch.folder_id, i64::from(*uid)])?;
        if leaves_all {
            tx.prepare_cached(
                "DELETE FROM departures WHERE operation_id = ?1 AND message_id = ?2
                     AND EXISTS (SELECT 1 FROM messages WHERE id = ?2 AND gm_msgid IS NOT NULL)",
            )?
            .execute([batch.operation_id, *message_id])?;
            labels::lost(tx, *message_id, to)?;
        }
    }
    operations::start_over(tx, batch.operation_id)?;

    let mut unknown = Vec::new();
    if let Some(folder) = new_folder
        && batch
            .messages
            .iter()
            .any(|(_, uid)| new_uids.iter().all(|(old, _)| old != uid))
    {
        unknown.push(folder);
    }
    if let Some(folder) = find_folder(tx, batch.folder_id)?
        && matches!(folder.role, Some(FolderRole::All | FolderRole::Flagged))
    {
        // Gmail does not take messages out of these.
        unknown.push(compare_soon(tx, folder)?);
    }
    Ok(unknown)
}

pub(crate) fn find_folder(tx: &Transaction<'_>, id: i64) -> Result<Option<Folder>> {
    let folder = tx
        .prepare_cached("SELECT * FROM folders WHERE id = ?1")?
        .query_row([id], Folder::from_row);
    Ok(folder.optional()?)
}

/// The folder that a move goes to, if messages can be moved there.
pub fn destination(tx: &Transaction<'_>, id: i64) -> Result<Option<Folder>> {
    Ok(find_folder(tx, id)?.filter(|folder| folder.selectable))
}

/// Makes the next sync compare all folders of an account, and returns them.
pub(crate) fn compare_all(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Folder>> {
    let mut compared = Vec::new();
    for folder in folders::list(tx, account_id)? {
        if folder.selectable && folder.uid_validity.is_some() {
            compared.push(compare_soon(tx, folder)?);
        }
    }
    Ok(compared)
}

/// Makes the next sync of the folder compare it completely.
pub(crate) fn compare_soon(tx: &Transaction<'_>, folder: Folder) -> Result<Folder> {
    let update = "UPDATE folders SET last_reconciled_at = NULL WHERE id = ?1";
    tx.execute(update, [folder.id])?;
    Ok(Folder {
        last_reconciled_at: None,
        ..folder
    })
}

/// Forgets that a message was to be moved or deleted, and everything that should have happened to
/// it afterwards. Returns `false` if there was nothing to forget.
pub(crate) fn give_up(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<bool> {
    let departure: Option<(i64, i64)> = tx
        .prepare_cached(
            "SELECT placement_id, operation_id FROM departures WHERE folder_id = ?1 AND uid = ?2",
        )?
        .query_row(params![folder_id, uid], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let Some((placement_id, _)) = departure else {
        return Ok(false);
    };
    tx.prepare_cached(
        "DELETE FROM departures WHERE id IN (
             SELECT other.id FROM departures d JOIN departures other
                 ON other.message_id = d.message_id
                     AND (other.placement_id = d.placement_id OR other.operation_id = d.operation_id)
             WHERE d.folder_id = ?1 AND d.uid = ?2)",
    )?
    .execute(params![folder_id, uid])?;
    // If its labels are being restored, that goes on from where it is.
    tx.prepare_cached(
        "DELETE FROM placements WHERE id = ?1 AND uid < 0
             AND NOT EXISTS (SELECT 1 FROM label_goals g WHERE g.message_id = placements.message_id)",
    )?
    .execute([placement_id])?;
    Ok(true)
}

/// Returns the folders that messages of the batch may be in, which have to be compared again.
pub(crate) fn distrust(tx: &Transaction<'_>, batch: &Batch) -> Result<Vec<Folder>> {
    let Some(from) = find_folder(tx, batch.folder_id)? else {
        return Ok(Vec::new());
    };
    let account_id: i64 = tx.query_row(
        "SELECT account_id FROM folders WHERE id = ?1",
        [from.id],
        |row| row.get(0),
    )?;
    let is_gmail = batch.messages.first().is_some_and(|(id, _)| {
        known(tx, *id).is_ok_and(|known| known.is_some_and(|known| known.is_gmail))
    });
    let to = match batch.change {
        Change::Move { to, .. } | Change::Copy { to } => Some(to),
        _ => None,
    };
    let mut distrusted = Vec::new();
    for folder in folders::list(tx, account_id)? {
        let is_concerned = is_gmail || folder.id == from.id || Some(folder.id) == to;
        if is_concerned && folder.selectable && folder.uid_validity.is_some() {
            distrusted.push(compare_soon(tx, folder)?);
        }
    }
    Ok(distrusted)
}

/// Whether the user has moved or deleted this message, so that it is hidden here.
pub(crate) fn has_left(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<bool> {
    let mut statement =
        tx.prepare_cached("SELECT 1 FROM departures WHERE folder_id = ?1 AND uid = ?2")?;
    Ok(statement.exists(params![folder_id, uid])?)
}

/// Who a message is that sync has just found under a UID that was unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    New,
    /// It was moved here before, and its placement has the UID.
    Arrived,
    /// It was moved on from here before.
    Left,
}

/// An operation `o` that nothing was sent of. So a message in its new folder is another one that
/// looks the same, which somebody else has put there. Taking it for the moved one could delete
/// both.
const IS_UNSENT_MOVE: &str = "o.kind = 'move' AND o.state = 'queued'";

pub(crate) fn find_again(
    tx: &Transaction<'_>,
    message_id: i64,
    folder_id: i64,
    uid: u32,
) -> Result<Found> {
    let departure: Option<(i64, i64, i64)> = tx
        .prepare_cached(&format!(
            "SELECT id, placement_id, operation_id FROM departures d
                 WHERE message_id = ?1 AND folder_id = ?2 AND uid IS NULL
                     AND NOT EXISTS (SELECT 1 FROM departures earlier
                         JOIN operations o ON o.id = earlier.operation_id
                         WHERE earlier.placement_id = d.placement_id
                             AND earlier.operation_id < d.operation_id AND {IS_UNSENT_MOVE})
                 ORDER BY id LIMIT 1"
        ))?
        .query_row([message_id, folder_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    if let Some((id, placement_id, operation_id)) = departure {
        tx.prepare_cached("UPDATE departures SET uid = ?2 WHERE id = ?1")?
            .execute(params![id, uid])?;
        // If it was still to come here, it has.
        tx.prepare_cached(
            "UPDATE departures SET is_copied = 1 WHERE placement_id = ?1 AND operation_id < ?2",
        )?
        .execute([placement_id, operation_id])?;
        return Ok(Found::Left);
    }
    if let Some(found) = labels::found(tx, message_id, folder_id, uid)? {
        return Ok(found);
    }
    let placement: Option<i64> = tx
        .prepare_cached(&format!(
            "SELECT id FROM placements p WHERE message_id = ?1 AND folder_id = ?2 AND uid < 0
                     AND NOT EXISTS (SELECT 1 FROM departures d
                         JOIN operations o ON o.id = d.operation_id
                         WHERE d.placement_id = p.id AND {IS_UNSENT_MOVE})
                 ORDER BY id LIMIT 1"
        ))?
        .query_row([message_id, folder_id], |row| row.get(0))
        .optional()?;
    let Some(placement_id) = placement else {
        return Ok(Found::New);
    };
    tx.prepare_cached("UPDATE placements SET uid = ?2 WHERE id = ?1")?
        .execute(params![placement_id, uid])?;
    tx.prepare_cached("UPDATE departures SET is_copied = 1 WHERE placement_id = ?1")?
        .execute([placement_id])?;
    Ok(Found::Arrived)
}

/// What tells the messages apart that are to be deleted from a folder, by their UIDs there.
pub fn traits(tx: &Transaction<'_>, folder_id: i64, uids: &[u32]) -> Result<Vec<Traits>> {
    let mut statement = tx.prepare_cached(
        "SELECT m.gm_msgid, m.received_at, m.size FROM departures d
         JOIN messages m ON m.id = d.message_id WHERE d.folder_id = ?1 AND d.uid = ?2",
    )?;
    let mut found = Vec::with_capacity(uids.len());
    for &uid in uids {
        let traits = statement.query_row(params![folder_id, uid], |row| {
            Ok(Traits {
                uid,
                gm_msgid: row.get::<_, Option<i64>>(0)?.map(i64::cast_unsigned),
                received_at: row.get(1)?,
                size: row.get(2)?,
            })
        });
        found.extend(traits.optional()?);
    }
    Ok(found)
}

/// Records that the server does not have a message that was to be moved or deleted: that has
/// happened, or somebody else was faster.
pub(crate) fn is_gone(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<()> {
    tx.prepare_cached("DELETE FROM departures WHERE folder_id = ?1 AND uid = ?2")?
        .execute(params![folder_id, uid])?;
    Ok(())
}

/// A row `d` with a message whose labels are not just being restored. That decides itself what is
/// missing.
const HAS_NO_GOAL: &str =
    "NOT EXISTS (SELECT 1 FROM label_goals g WHERE g.message_id = d.message_id)";

/// Whether [`tidy`] may have something to do in a folder.
pub fn is_untidy(tx: &Transaction<'_>, folder_id: i64) -> Result<bool> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM placements p WHERE folder_id = ?1 AND uid < 0
             AND NOT EXISTS (SELECT 1 FROM drafts WHERE message_id = p.message_id)
         UNION ALL SELECT 1 FROM departures WHERE folder_id = ?1 AND uid IS NULL LIMIT 1",
    )?;
    Ok(statement.exists([folder_id])?)
}

/// Removes messages that are expected in a folder but did not turn up. Call this only if nothing of
/// the folder is left to be fetched.
pub fn tidy(tx: &Transaction<'_>, folder_id: i64) -> Result<()> {
    // Those that the user has moved on or deleted, unless they are still to come.
    let missing = tx
        .prepare_cached(&format!(
            "SELECT id, operation_id, placement_id FROM departures d
             WHERE folder_id = ?1 AND uid IS NULL AND {IS_SETTLED}
                 -- Restoring labels waits for what was done before that.
                 AND NOT EXISTS (SELECT 1 FROM label_goals g
                     WHERE g.message_id = d.message_id AND g.operation_id < d.operation_id)"
        ))?
        .query_map([folder_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<Vec<(i64, i64, i64)>>>()?;
    for (id, operation_id, placement_id) in missing {
        if !operations::is_unsent(tx, operation_id)? {
            // It has left, although the answer was lost. Whether it has arrived is found out in its
            // new folder. If the user has moved it on meanwhile, that continues there.
            tx.execute("DELETE FROM departures WHERE id = ?1", [id])?;
            continue;
        }
        tx.execute(
            "DELETE FROM departures WHERE placement_id = ?1",
            [placement_id],
        )?;
        tx.execute(
            "DELETE FROM placements WHERE id = ?1 AND uid < 0",
            [placement_id],
        )?;
    }
    tx.execute(
        &format!(
            "DELETE FROM placements AS d WHERE folder_id = ?1 AND uid < 0
                 AND NOT EXISTS (SELECT 1 FROM departures WHERE placement_id = d.id)
                 -- The server will get those from here.
                 AND NOT EXISTS (SELECT 1 FROM drafts WHERE message_id = d.message_id)
                 AND {HAS_NO_GOAL}"
        ),
        [folder_id],
    )?;
    Ok(())
}
