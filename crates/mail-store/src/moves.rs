//! Moving and deleting messages (DESIGN.md section 5).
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
    folder_changes,
    folders::{self, Folder, FolderRole},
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
}

impl Outcome {
    pub fn merge(&mut self, other: Self) {
        self.accounts.extend(other.accounts);
        self.impossible += other.impossible;
        self.open_drafts += other.open_drafts;
        self.unsent_drafts += other.unsent_drafts;
        self.sending_drafts += other.sending_drafts;
    }

    /// Whether a message can be moved. If it is a draft, it becomes an ordinary message by that.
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
struct Placement {
    id: i64,
    message_id: i64,
    folder_id: i64,
    /// `None` until the server has given it one.
    uid: Option<u32>,
    role: Option<FolderRole>,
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
struct Known {
    account_id: i64,
    is_gmail: bool,
    placements: Vec<Placement>,
}

fn known(tx: &Transaction<'_>, message_id: i64) -> Result<Option<Known>> {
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
fn placements(tx: &Transaction<'_>, message_id: i64) -> Result<Vec<Placement>> {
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
    /// Which copies the user means who looks at the message in one of the folders `within`. If it is
    /// in none of these, for example in the results of a search, all copies are meant.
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
fn with_role(tx: &Transaction<'_>, account_id: i64, role: FolderRole) -> Result<Option<i64>> {
    let folder = tx
        .prepare_cached(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = ?2 AND selectable = 1
             ORDER BY id LIMIT 1",
        )?
        .query_row(params![account_id, role], |row| row.get(0))
        .optional()?;
    Ok(folder)
}

/// Collects the operations of one request: one for each pair of folders.
struct Queue<'a> {
    tx: &'a Transaction<'a>,
    now: i64,
    operations: BTreeMap<(i64, Change), i64>,
}

impl<'a> Queue<'a> {
    fn new(tx: &'a Transaction<'a>, now: i64) -> Self {
        Self {
            tx,
            now,
            operations: BTreeMap::new(),
        }
    }

    fn operation(&mut self, account_id: i64, change: Change) -> Result<i64> {
        if let Some(&id) = self.operations.get(&(account_id, change)) {
            return Ok(id);
        }
        let id = operations::queue(self.tx, account_id, change, self.now)?;
        self.operations.insert((account_id, change), id);
        Ok(id)
    }

    /// Moves a placement to another folder, or deletes it for good.
    fn send(&mut self, known: &Known, placement: Placement, to: Option<i64>) -> Result<()> {
        let tx = self.tx;
        operations::forget_failed_move(tx, placement.message_id)?;
        let start = unsent_start(tx, placement)?;
        if to == Some(start.folder_id) {
            // It is back where the server has it.
            return place(tx, placement.id, start.folder_id, start.uid);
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
            return remove(tx, placement.id);
        };
        if !known.is_gmail {
            return place(tx, placement.id, to, None);
        }

        let role: Option<FolderRole> =
            tx.query_row("SELECT role FROM folders WHERE id = ?1", [to], |row| {
                row.get(0)
            })?;
        // Read again, because taking a move back can have restored some.
        let others = placements(tx, placement.message_id)?;
        let mut has_label = false;
        for other in others.into_iter().filter(|p| p.id != placement.id) {
            if other.folder_id == to {
                has_label = true;
            } else if matches!(role, Some(FolderRole::Trash | FolderRole::Junk)) {
                // It leaves all other folders as well.
                let start = unsent_start(tx, other)?;
                depart(tx, operation_id, start)?;
                remove(tx, other.id)?;
            }
        }
        if has_label {
            remove(tx, placement.id)
        } else {
            place(tx, placement.id, to, None)
        }
    }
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
        tx.prepare_cached("DELETE FROM departures WHERE placement_id = ?1")?
            .execute([other_id])?;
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

fn remove(tx: &Transaction<'_>, placement_id: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM placements WHERE id = ?1")?
        .execute([placement_id])?;
    Ok(())
}

/// Puts an existing placement into another folder. It is deleted and added again, because the counts
/// and the newest messages of the conversations depend on that.
fn place(tx: &Transaction<'_>, id: i64, folder_id: i64, uid: Option<u32>) -> Result<()> {
    copy(tx, id, id, folder_id, uid)
}

fn copy(tx: &Transaction<'_>, from: i64, id: i64, folder_id: i64, uid: Option<u32>) -> Result<()> {
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS moving AS SELECT * FROM main.placements LIMIT 0",
    )?;
    tx.prepare_cached("INSERT INTO temp.moving SELECT * FROM main.placements WHERE id = ?1")?
        .execute([from])?;
    if from == id {
        remove(tx, id)?;
    }
    let uid = uid.map_or(-id, i64::from);
    tx.prepare_cached("UPDATE temp.moving SET id = ?1, folder_id = ?2, uid = ?3, is_latest = 0")?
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
                queue.send(&known, placement, Some(to))?;
            }
        }
        outcome.accounts.insert(known.account_id);
    }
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
                queue.send(&known, placement, Some(to))?;
            }
        }
        outcome.accounts.insert(known.account_id);
    }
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
            queue.send(&known, placement, Some(to))?;
        }
        outcome.accounts.insert(known.account_id);
    }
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
            match deletion(tx, &known, &placement)? {
                Deletion::ToTrash(trash) => queue.send(&known, placement, Some(trash))?,
                Deletion::ForGood if for_good => queue.send(&known, placement, None)?,
                Deletion::ForGood => continue,
                Deletion::Impossible => {
                    outcome.impossible += 1;
                    continue;
                }
            }
            outcome.accounts.insert(known.account_id);
        }
    }
    Ok(outcome)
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
    let mut accounts = BTreeSet::new();
    for &message_id in messages {
        if !Outcome::default().takes(tx, message_id)? {
            continue;
        }
        let Some(known) = known(tx, message_id)? else {
            continue;
        };
        for &placement in known.placements.iter().filter(|p| p.folder_id == from) {
            queue.send(&known, placement, to)?;
            accounts.insert(known.account_id);
        }
    }
    Ok(accounts)
}

/// Returns a folder in which messages of the operation can be found on the server.
pub(crate) fn folder(tx: &Transaction<'_>, operation_id: i64) -> Result<Option<Folder>> {
    let folder = tx
        .prepare_cached(
            "SELECT f.* FROM departures d CROSS JOIN folders f ON f.id = d.folder_id
             WHERE d.operation_id = ?1 AND d.uid IS NOT NULL AND f.uidvalidity IS NOT NULL
             ORDER BY d.id LIMIT 1",
        )?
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
    let mut statement = tx.prepare_cached(
        "SELECT message_id, uid FROM departures
         WHERE operation_id = ?1 AND folder_id = ?2 AND uid IS NOT NULL AND is_copied = ?3
         ORDER BY uid LIMIT ?4",
    )?;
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

/// Records that the new folder has the messages now, while the old one still has them as well.
/// `new_uids` has the UIDs in the old folder with those in the new one, as far as they are known.
pub fn copied(tx: &Transaction<'_>, batch: &Batch, new_uids: &[(u32, u32)]) -> Result<()> {
    let Change::Move { to, .. } = batch.change else {
        return Ok(());
    };
    let new_uids: BTreeMap<_, _> = new_uids.iter().copied().collect();
    for (_, uid) in &batch.messages {
        tx.prepare_cached("UPDATE departures SET is_copied = 1 WHERE folder_id = ?1 AND uid = ?2")?
            .execute([batch.folder_id, i64::from(*uid)])?;
        if let Some(&new_uid) = new_uids.get(uid) {
            arrive(tx, batch, *uid, to, new_uid)?;
        }
    }
    Ok(())
}

/// Records the UID that a message has in its new folder.
fn arrive(tx: &Transaction<'_>, batch: &Batch, uid: u32, to: i64, new_uid: u32) -> Result<()> {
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
    if moved_on > 0 {
        return Ok(());
    }
    let updated = tx
        .prepare_cached(
            "UPDATE OR IGNORE placements SET uid = ?3
             WHERE id = ?1 AND folder_id = ?2 AND uid < 0",
        )?
        .execute(params![placement_id, to, new_uid])?;
    if updated == 0 {
        // Sync has found it already, as another placement.
        tx.prepare_cached(
            "DELETE FROM placements WHERE id = ?1 AND folder_id = ?2 AND uid < 0
                 AND EXISTS (SELECT 1 FROM placements WHERE folder_id = ?2 AND uid = ?3)",
        )?
        .execute(params![placement_id, to, new_uid])?;
    }
    Ok(())
}

/// Records that the server has moved or deleted the messages. `new_uids` is as in [`copied`].
/// Returns the folders that sync has to look at soon, because something about them is not known.
pub fn complete(
    tx: &Transaction<'_>,
    batch: &Batch,
    new_uids: &[(u32, u32)],
) -> Result<Vec<Folder>> {
    let to = match batch.change {
        Change::Move { to, .. } => Some(to),
        _ => None,
    };
    copied(tx, batch, new_uids)?;
    let new_folder = to.map(|to| find_folder(tx, to)).transpose()?.flatten();
    let leaves_all = new_folder
        .as_ref()
        .is_some_and(|f| matches!(f.role, Some(FolderRole::Trash | FolderRole::Junk)));
    for (message_id, uid) in &batch.messages {
        tx.prepare_cached("DELETE FROM departures WHERE folder_id = ?1 AND uid = ?2")?
            .execute([batch.folder_id, i64::from(*uid)])?;
        if leaves_all {
            tx.prepare_cached(
                "DELETE FROM departures WHERE operation_id = ?1 AND message_id = ?2
                     AND EXISTS (SELECT 1 FROM messages WHERE id = ?2 AND gm_msgid IS NOT NULL)",
            )?
            .execute([batch.operation_id, *message_id])?;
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

/// Makes the next sync of the folder compare it completely.
fn compare_soon(tx: &Transaction<'_>, folder: Folder) -> Result<Folder> {
    let update = "UPDATE folders SET last_reconciled_at = NULL WHERE id = ?1";
    tx.execute(update, [folder.id])?;
    Ok(Folder {
        last_reconciled_at: None,
        ..folder
    })
}

/// Forgets that a message was to be moved or deleted, and everything that should have happened to it
/// afterwards. Returns `false` if that was not the case anymore.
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
    tx.prepare_cached("DELETE FROM placements WHERE id = ?1 AND uid < 0")?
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
        Change::Move { to, .. } => Some(to),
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

/// Whether the user has moved or deleted this message, so that it is not shown here anymore.
pub(crate) fn has_left(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<bool> {
    let mut statement =
        tx.prepare_cached("SELECT 1 FROM departures WHERE folder_id = ?1 AND uid = ?2")?;
    Ok(statement.exists(params![folder_id, uid])?)
}

/// Who a message is that sync has just found under a UID that was unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    New,
    /// It was moved here before, and its placement has the UID now.
    Arrived,
    /// It was moved on from here before.
    Left,
}

pub(crate) fn find_again(
    tx: &Transaction<'_>,
    message_id: i64,
    folder_id: i64,
    uid: u32,
) -> Result<Found> {
    let departure: Option<(i64, i64, i64)> = tx
        .prepare_cached(
            "SELECT id, placement_id, operation_id FROM departures
             WHERE message_id = ?1 AND folder_id = ?2 AND uid IS NULL ORDER BY id LIMIT 1",
        )?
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
    let placement: Option<i64> = tx
        .prepare_cached(
            "SELECT id FROM placements WHERE message_id = ?1 AND folder_id = ?2 AND uid < 0
             ORDER BY id LIMIT 1",
        )?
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

/// Records that the server does not have a message anymore that was to be moved or deleted: that
/// has happened, or somebody else was faster.
pub(crate) fn is_gone(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<()> {
    tx.prepare_cached("DELETE FROM departures WHERE folder_id = ?1 AND uid = ?2")?
        .execute(params![folder_id, uid])?;
    Ok(())
}

/// Whether [`tidy`] may have something to do in a folder.
pub fn is_untidy(tx: &Transaction<'_>, folder_id: i64) -> Result<bool> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM placements p WHERE folder_id = ?1 AND uid < 0
             AND NOT EXISTS (SELECT 1 FROM drafts WHERE message_id = p.message_id)
         UNION ALL SELECT 1 FROM departures WHERE folder_id = ?1 AND uid IS NULL LIMIT 1",
    )?;
    Ok(statement.exists([folder_id])?)
}

/// Removes messages that are expected in a folder but did not turn up, although nothing of it is
/// left to be fetched. Call this only then.
pub fn tidy(tx: &Transaction<'_>, folder_id: i64) -> Result<()> {
    // Those that the user has moved on or deleted, unless they are still to come.
    let missing = tx
        .prepare_cached(
            "SELECT placement_id FROM departures d WHERE folder_id = ?1 AND uid IS NULL
                 AND NOT EXISTS (SELECT 1 FROM departures earlier
                     WHERE earlier.placement_id = d.placement_id
                         AND earlier.operation_id < d.operation_id)",
        )?
        .query_map([folder_id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    for placement_id in missing {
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
        "DELETE FROM placements WHERE folder_id = ?1 AND uid < 0
             AND NOT EXISTS (SELECT 1 FROM departures WHERE placement_id = placements.id)
             -- The server will get those from here.
             AND NOT EXISTS (SELECT 1 FROM drafts WHERE message_id = placements.message_id)",
        [folder_id],
    )?;
    Ok(())
}
