//! Undoing changes at Gmail, where a message has labels instead of being in folders.
//!
//! What the user sees is what the message is to have at the end: its placements. A row in
//! `label_goals` says that the server has to be brought there. One change after the other could not do
//! that, because each depends on which of those before it have arrived. Instead, [`plan`] compares what
//! the server has with what it should have, and says what to send next. That can be repeated: adding a
//! label twice changes nothing, because Gmail has every message only once.
//!
//! What the server has:
//! - a placement with a UID: the message is there, and should be,
//! - a placement without one: it should be there, and is not, or nobody knows,
//! - a row in `departures` that belongs to the operation: it is there, and should not be.
//!
//! After an answer was lost, all folders are compared before anything else is sent.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    Result, folder_changes,
    folders::{Folder, FolderRole},
    moves,
    moves::{Found, Known, Origin, Placement, Queue},
    operations::{self, Batch, Change},
};

/// How often the folders are compared for one message before it is given up.
const MAX_CHECKS: u32 = 8;
/// How many messages that need something else are skipped while a batch is filled.
const MAX_SKIPPED: usize = 1000;

/// How sure it is what the server has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doubt {
    None = 0,
    /// Something was sent, and there is no answer yet.
    Sent = 1,
    /// The folders are being compared.
    Checking = 2,
}

/// What to do for one message.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Plan {
    /// An earlier change has to be finished first, or the folders are still being compared.
    Wait,
    /// All folders have to be compared.
    Check,
    /// The server has it as it should be.
    Done,
    /// The server does not have the message anymore, or does not do what it is told.
    GiveUp,
    Send(Send),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Send {
    change: Change,
    folder_id: i64,
    uid: u32,
    is_copied: bool,
}

/// What [`operations::next`] has to do for an operation.
pub(crate) enum Next {
    Nothing,
    /// These have to be compared completely.
    Check(Vec<Folder>),
    Send(Change, Box<Folder>),
}

fn goal(tx: &Transaction<'_>, message_id: i64) -> Result<Option<i64>> {
    let goal = tx
        .prepare_cached("SELECT operation_id FROM label_goals WHERE message_id = ?1")?
        .query_row([message_id], |row| row.get(0));
    Ok(goal.optional()?)
}

/// Whether the labels of a message are being restored.
pub(crate) fn has_goal(tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
    Ok(goal(tx, message_id)?.is_some())
}

/// Whether a batch belongs to this module.
pub(crate) fn is_own(tx: &Transaction<'_>, operation_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM label_goals WHERE operation_id = ?1";
    Ok(tx.prepare_cached(query)?.exists([operation_id])?)
}

fn is_bin(role: Option<FolderRole>) -> bool {
    matches!(role, Some(FolderRole::Trash | FolderRole::Junk))
}

/// Whether messages are in the folder by themselves, so that nothing can be moved there. In the one with
/// all mail they are unless they are in the trash, and in the others because of what they are.
fn is_automatic(role: Option<FolderRole>) -> bool {
    matches!(
        role,
        Some(FolderRole::All | FolderRole::Flagged | FolderRole::Sent | FolderRole::Drafts)
    )
}

fn role(tx: &Transaction<'_>, folder_id: i64) -> Result<Option<FolderRole>> {
    Ok(moves::find_folder(tx, folder_id)?.and_then(|folder| folder.role))
}

/// Starts to look at the message as a whole. From now on, only its placements say what the user wants.
/// What was not sent yet is not sent anymore.
fn open(queue: &mut Queue<'_>, account_id: i64, message_id: i64) -> Result<i64> {
    let tx = queue.tx;
    if let Some(operation_id) = goal(tx, message_id)? {
        return Ok(operation_id);
    }
    let operation_id = queue.labels(account_id)?;
    tx.prepare_cached("INSERT INTO label_goals (message_id, operation_id) VALUES (?1, ?2)")?
        .execute([message_id, operation_id])?;
    // Sync has seen that it left its old folder, and is still to find it in the new one.
    let is_on_its_way = "SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
        WHERE p.message_id = ?1 AND p.uid < 0
            AND ifnull(f.role, '') NOT IN ('all', 'flagged', 'sent', 'drafts')
            AND NOT EXISTS (SELECT 1 FROM departures WHERE placement_id = p.id)";
    if tx.prepare_cached(is_on_its_way)?.exists([message_id])? {
        doubt(tx, message_id, Doubt::Sent)?;
    }
    let left: Vec<(i64, i64, i64, Option<u32>)> = tx
        .prepare_cached(
            "SELECT id, operation_id, folder_id, uid FROM departures WHERE message_id = ?1",
        )?
        .query_map([message_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (id, other_id, folder_id, uid) in left {
        if !operations::is_unsent(tx, other_id)? {
            // Unless there is an answer after all ([`arrived`]).
            doubt(tx, message_id, Doubt::Sent)?;
            continue;
        }
        tx.prepare_cached("DELETE FROM departures WHERE id = ?1")?
            .execute([id])?;
        if let Some(uid) = uid {
            record(tx, operation_id, message_id, folder_id, uid)?;
        }
    }
    Ok(operation_id)
}

fn doubt(tx: &Transaction<'_>, message_id: i64, doubt: Doubt) -> Result<()> {
    tx.prepare_cached("UPDATE label_goals SET doubt = ?2 WHERE message_id = ?1")?
        .execute([message_id, doubt as i64])?;
    Ok(())
}

/// Records where an earlier change has brought a message. Returns whether its labels are being
/// restored.
pub(crate) fn arrived(
    tx: &Transaction<'_>,
    message_id: i64,
    folder_id: i64,
    uid: u32,
) -> Result<bool> {
    let Some(operation_id) = goal(tx, message_id)? else {
        return Ok(false);
    };
    record(tx, operation_id, message_id, folder_id, uid)?;
    doubt(tx, message_id, Doubt::None)?;
    Ok(true)
}

/// The placement of a message in a folder, with its UID.
fn placement(
    tx: &Transaction<'_>,
    message_id: i64,
    folder_id: i64,
) -> Result<Option<(i64, Option<u32>)>> {
    let placement = tx
        .prepare_cached(
            "SELECT id, iif(uid > 0, uid, NULL) FROM placements
             WHERE message_id = ?1 AND folder_id = ?2 ORDER BY id LIMIT 1",
        )?
        .query_row([message_id, folder_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        });
    Ok(placement.optional()?)
}

/// Records that the server has the message in a folder. Returns whether it should be there.
fn record(
    tx: &Transaction<'_>,
    operation_id: i64,
    message_id: i64,
    folder_id: i64,
    uid: u32,
) -> Result<bool> {
    if let Some((id, _)) = placement(tx, message_id, folder_id)? {
        tx.prepare_cached("UPDATE OR IGNORE placements SET uid = ?2 WHERE id = ?1")?
            .execute(params![id, uid])?;
        return Ok(true);
    }
    // Something that comes afterwards may need to know it, for example deleting it for good.
    let is_expected = tx
        .prepare_cached(
            "UPDATE OR IGNORE departures SET uid = ?4
             WHERE message_id = ?1 AND folder_id = ?2 AND uid IS NULL AND operation_id > ?3",
        )?
        .execute(params![message_id, folder_id, operation_id, uid])?;
    if is_expected == 0 {
        tx.prepare_cached(
            "DELETE FROM departures WHERE operation_id = ?1 AND message_id = ?2 AND folder_id = ?3",
        )?
        .execute([operation_id, message_id, folder_id])?;
        tx.prepare_cached(
            "INSERT OR IGNORE INTO departures (operation_id, message_id, folder_id, uid, placement_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![operation_id, message_id, folder_id, uid, moves::new_id(tx)?])?;
    }
    Ok(false)
}

/// Decides about a message that sync has found in a folder under a UID that was unknown.
pub(crate) fn found(
    tx: &Transaction<'_>,
    message_id: i64,
    folder_id: i64,
    uid: u32,
) -> Result<Option<Found>> {
    let Some(operation_id) = goal(tx, message_id)? else {
        return Ok(None);
    };
    if is_automatic(role(tx, folder_id)?)
        && placement(tx, message_id, folder_id)?.is_none()
        && !is_to_leave_all(tx, message_id)?
    {
        return Ok(Some(Found::New));
    }
    Ok(Some(
        if record(tx, operation_id, message_id, folder_id, uid)? {
            Found::Arrived
        } else {
            Found::Left
        },
    ))
}

/// Whether the message should be in the trash or the junk folder.
fn is_to_leave_all(tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
    Ok(wanted_bin(tx, message_id)?.is_some())
}

/// The trash or the junk folder, if the message should be there.
fn wanted_bin(tx: &Transaction<'_>, message_id: i64) -> Result<Option<i64>> {
    let bin = tx
        .prepare_cached(
            "SELECT f.id FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = ?1 AND f.role IN ('trash', 'junk')
             -- It is to be deleted for good from there.
             UNION ALL SELECT f.id FROM departures d JOIN folders f ON f.id = d.folder_id
             WHERE d.message_id = ?1 AND f.role IN ('trash', 'junk') AND d.operation_id > (
                 SELECT operation_id FROM label_goals WHERE message_id = ?1)
             LIMIT 1",
        )?
        .query_row([message_id], |row| row.get(0));
    Ok(bin.optional()?)
}

/// Shows a message in a folder, like another placement of it.
fn show(tx: &Transaction<'_>, operation_id: i64, like: i64, id: i64, folder_id: i64) -> Result<()> {
    let known: Option<(i64, u32)> = tx
        .prepare_cached(
            "SELECT id, uid FROM departures WHERE operation_id = ?1 AND folder_id = ?2
                 AND message_id = (SELECT message_id FROM placements WHERE id = ?3)",
        )?
        .query_row([operation_id, folder_id, like], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    if let Some((departure, _)) = known {
        tx.prepare_cached("DELETE FROM departures WHERE id = ?1")?
            .execute([departure])?;
    }
    moves::copy(tx, like, id, folder_id, known.map(|(_, uid)| uid))
}

/// Does not show a message in a folder anymore.
fn hide(tx: &Transaction<'_>, operation_id: i64, placement: Placement) -> Result<()> {
    moves::remove(tx, placement.id)?;
    if let Some(uid) = placement.uid {
        record(
            tx,
            operation_id,
            placement.message_id,
            placement.folder_id,
            uid,
        )?;
    }
    Ok(())
}

/// Shows a message in some more folders.
fn show_in(
    tx: &Transaction<'_>,
    operation_id: i64,
    account_id: i64,
    message_id: i64,
    folders: impl IntoIterator<Item = i64>,
) -> Result<()> {
    for folder_id in folders {
        let placements = moves::placements(tx, message_id)?;
        let Some(like) = placements.first() else {
            return Ok(());
        };
        if placements.iter().all(|p| p.folder_id != folder_id)
            && moves::is_usable(tx, account_id, folder_id)?
        {
            show(tx, operation_id, like.id, moves::new_id(tx)?, folder_id)?;
        }
    }
    Ok(())
}

/// Takes back what `origin` describes. The message must still be in that folder, `placement`.
pub(crate) fn undo(
    queue: &mut Queue<'_>,
    known: &Known,
    placement: Placement,
    origin: &Origin,
) -> Result<()> {
    let tx = queue.tx;
    let message_id = origin.message_id;
    operations::forget_failed_move(tx, message_id)?;
    let operation_id = open(queue, known.account_id, message_id)?;
    let folders = [origin.from]
        .into_iter()
        .chain(origin.others.iter().copied());
    show_in(tx, operation_id, known.account_id, message_id, folders)?;
    // In the trash, it has no labels.
    let had_labels = !is_bin(role(tx, origin.from)?);
    let was_there =
        had_labels && !is_bin(placement.role) && (origin.is_merged || is_automatic(placement.role));
    // Read again, because opening may have found out the UID.
    for shown in moves::placements(tx, message_id)? {
        let is_new = shown.folder_id == origin.to && !was_there;
        if is_new || (!had_labels && shown.folder_id != origin.from) {
            hide(tx, operation_id, shown)?;
        }
    }
    settle(tx, message_id)
}

/// Moves a message whose labels are being restored, as [`Queue::send`] does with others.
pub(crate) fn change(
    queue: &mut Queue<'_>,
    known: &Known,
    placement: Placement,
    to: i64,
) -> Result<Origin> {
    let tx = queue.tx;
    let operation_id = open(queue, known.account_id, placement.message_id)?;
    let is_merged = known.placements.iter().any(|p| p.folder_id == to);
    if !is_merged {
        show(tx, operation_id, placement.id, moves::new_id(tx)?, to)?;
    }
    let mut others = Vec::new();
    let leaves_all = is_bin(role(tx, to)?);
    for other in moves::placements(tx, placement.message_id)? {
        if other.id == placement.id || (leaves_all && other.folder_id != to) {
            hide(tx, operation_id, other)?;
            if other.id != placement.id {
                others.push(other.folder_id);
            }
        }
    }
    let now = moves::placements(tx, placement.message_id)?;
    let there = now.iter().find(|p| p.folder_id == to);
    settle(tx, placement.message_id)?;
    Ok(Origin {
        message_id: placement.message_id,
        placement_id: there.map_or(placement.id, |p| p.id),
        from: placement.folder_id,
        to,
        is_merged,
        others,
    })
}

/// Gives messages labels again whose adding has failed before.
pub(crate) fn add(queue: &mut Queue<'_>, known: &Known, message_id: i64, to: i64) -> Result<()> {
    let tx = queue.tx;
    let operation_id = open(queue, known.account_id, message_id)?;
    show_in(tx, operation_id, known.account_id, message_id, [to])?;
    settle(tx, message_id)
}

/// Forgets the goal if there is nothing to do.
fn settle(tx: &Transaction<'_>, message_id: i64) -> Result<()> {
    let goal = tx
        .prepare_cached(
            "SELECT operation_id, doubt, checks FROM label_goals WHERE message_id = ?1",
        )?
        .query_row([message_id], Goal::from_row(message_id))?;
    if plan(tx, &goal)? == Plan::Done {
        finish(tx, &goal)?;
    }
    Ok(())
}

/// A row of `label_goals`.
struct Goal {
    message_id: i64,
    operation_id: i64,
    doubt: Doubt,
    checks: u32,
}

impl Goal {
    fn from_row(message_id: i64) -> impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        move |row| {
            Ok(Self {
                message_id,
                operation_id: row.get(0)?,
                doubt: match row.get(1)? {
                    0 => Doubt::None,
                    1 => Doubt::Sent,
                    _ => Doubt::Checking,
                },
                checks: row.get(2)?,
            })
        }
    }
}

/// Where the server has a message.
#[derive(Clone, Copy, Debug)]
struct There {
    folder_id: i64,
    uid: u32,
    role: Option<FolderRole>,
    is_copied: bool,
}

/// Compares what the server has with what it should have.
fn plan(tx: &Transaction<'_>, goal: &Goal) -> Result<Plan> {
    let is_moving = "SELECT 1 FROM departures WHERE message_id = ?1 AND operation_id < ?2";
    if tx
        .prepare_cached(is_moving)?
        .exists([goal.message_id, goal.operation_id])?
    {
        return Ok(Plan::Wait);
    }
    let is_checked = match goal.doubt {
        Doubt::None => false,
        Doubt::Sent => return Ok(Plan::Check),
        Doubt::Checking => {
            let is_outdated =
                "SELECT 1 FROM folders f JOIN messages m ON m.account_id = f.account_id
                WHERE m.id = ?1 AND f.selectable = 1 AND f.uidvalidity IS NOT NULL
                    AND f.last_reconciled_at IS NULL";
            if tx.prepare_cached(is_outdated)?.exists([goal.message_id])? {
                return Ok(Plan::Wait);
            }
            true
        }
    };

    // Where it should not be.
    let extra: Vec<There> = tx
        .prepare_cached(
            "SELECT d.folder_id, d.uid, f.role, d.is_copied
             FROM departures d JOIN folders f ON f.id = d.folder_id
             WHERE d.message_id = ?1 AND d.operation_id = ?2 AND d.uid IS NOT NULL
                 AND f.uidvalidity IS NOT NULL ORDER BY d.id",
        )?
        .query_map([goal.message_id, goal.operation_id], |row| {
            Ok(There {
                folder_id: row.get(0)?,
                uid: row.get(1)?,
                role: row.get(2)?,
                is_copied: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let wanted = moves::placements(tx, goal.message_id)?;
    let send = |from: There, to: i64| {
        Ok(Plan::Send(Send {
            change: Change::Move {
                from: from.folder_id,
                to,
            },
            folder_id: from.folder_id,
            uid: from.uid,
            is_copied: from.is_copied,
        }))
    };
    let unknown = if is_checked {
        Plan::GiveUp
    } else {
        Plan::Check
    };

    if let Some(bin) = wanted_bin(tx, goal.message_id)? {
        let is_there = tx
            .prepare_cached(
                "SELECT 1 FROM placements WHERE message_id = ?1 AND folder_id = ?2 AND uid > 0
                 UNION ALL SELECT 1 FROM departures WHERE message_id = ?1 AND folder_id = ?2
                     AND uid IS NOT NULL AND operation_id > ?3",
            )?
            .exists([goal.message_id, bin, goal.operation_id])?;
        return match extra.first() {
            _ if is_there => Ok(Plan::Done),
            Some(&from) => send(from, bin),
            None => Ok(unknown),
        };
    }

    let is_missing = |p: &&Placement| p.uid.is_none() && !is_automatic(p.role);
    let is_inbox = |p: &&Placement| p.role == Some(FolderRole::Inbox);
    let mut missing = wanted.iter().filter(is_missing);
    let missing = missing.clone().find(is_inbox).or_else(|| missing.next());
    let bin = extra.iter().find(|there| is_bin(there.role));
    let label = extra.iter().find(|there| !is_automatic(there.role));
    let is_waiting = |to| folder_changes::is_new(tx, to);
    if let Some(&from) = bin.or(label) {
        let to = match missing {
            Some(placement) => Some(placement.folder_id),
            // Without another one, its label only goes away.
            None => moves::with_role(tx, known_account(tx, goal.message_id)?, FolderRole::All)?,
        };
        return match to {
            Some(to) if is_waiting(to)? => Ok(Plan::Wait),
            Some(to) => send(from, to),
            None => Ok(Plan::GiveUp),
        };
    }
    let mut sources = wanted
        .iter()
        .filter_map(|p| Some((p.folder_id, p.uid?)))
        .chain(extra.iter().map(|there| (there.folder_id, there.uid)));
    let source = sources.next();
    Ok(match (missing, source) {
        (_, None) => unknown,
        (None, Some(_)) => Plan::Done,
        (Some(to), Some(_)) if is_waiting(to.folder_id)? => Plan::Wait,
        (Some(to), Some((folder_id, uid))) => Plan::Send(Send {
            change: Change::Copy { to: to.folder_id },
            folder_id,
            uid,
            is_copied: false,
        }),
    })
}

fn known_account(tx: &Transaction<'_>, message_id: i64) -> Result<i64> {
    let account = "SELECT account_id FROM messages WHERE id = ?1";
    Ok(tx
        .prepare_cached(account)?
        .query_row([message_id], |row| row.get(0))?)
}

/// The server has the message as it should be. It may also be in folders where it is by itself.
fn finish(tx: &Transaction<'_>, goal: &Goal) -> Result<()> {
    let is_deleted = is_to_leave_all(tx, goal.message_id)?;
    close(tx, goal.message_id, goal.operation_id, !is_deleted)
}

/// Ends the goal, and shows the message also where the server still has it, if that is wanted.
fn close(
    tx: &Transaction<'_>,
    message_id: i64,
    operation_id: i64,
    shows_others: bool,
) -> Result<()> {
    let left: Vec<(i64, i64, u32)> = tx
        .prepare_cached(
            "SELECT placement_id, folder_id, uid FROM departures
             WHERE message_id = ?1 AND operation_id = ?2 AND uid IS NOT NULL",
        )?
        .query_map([message_id, operation_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    tx.prepare_cached("DELETE FROM departures WHERE message_id = ?1 AND operation_id = ?2")?
        .execute([message_id, operation_id])?;
    if shows_others && let Some(like) = moves::placements(tx, message_id)?.first() {
        for (id, folder_id, uid) in left {
            moves::copy(tx, like.id, id, folder_id, Some(uid))?;
        }
    }
    tx.prepare_cached("DELETE FROM label_goals WHERE message_id = ?1")?
        .execute([message_id])?;
    Ok(())
}

/// Shows the message where the server has it. Returns whether it should have been changed.
pub(crate) fn give_up(tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
    let Some(operation_id) = goal(tx, message_id)? else {
        return Ok(false);
    };
    close(tx, message_id, operation_id, true)?;
    // If it is nowhere, sync finds it again, or the server does not have it anymore.
    tx.prepare_cached("DELETE FROM placements WHERE message_id = ?1 AND uid < 0")?
        .execute([message_id])?;
    tx.prepare_cached("UPDATE messages SET maybe_orphaned = 1 WHERE id = ?1")?
        .execute([message_id])?;
    Ok(true)
}

/// The goals of an operation, by message.
fn goals(tx: &Transaction<'_>, operation_id: i64) -> Result<Vec<Goal>> {
    let mut statement = tx.prepare_cached(
        "SELECT operation_id, doubt, checks, message_id FROM label_goals WHERE operation_id = ?1
         ORDER BY message_id",
    )?;
    let goals = statement.query_map([operation_id], |row| Goal::from_row(row.get(3)?)(row))?;
    Ok(goals.collect::<rusqlite::Result<_>>()?)
}

/// Finds out what to send next, and finishes what is done.
pub(crate) fn next(tx: &Transaction<'_>, operation_id: i64) -> Result<Next> {
    let mut account_to_check = None;
    let mut to_send = None;
    for goal in goals(tx, operation_id)? {
        match plan(tx, &goal)? {
            Plan::Wait => {}
            Plan::Done => finish(tx, &goal)?,
            Plan::Check if goal.checks < MAX_CHECKS => {
                tx.prepare_cached(
                    "UPDATE label_goals SET doubt = ?2, checks = checks + 1 WHERE message_id = ?1",
                )?
                .execute([goal.message_id, Doubt::Checking as i64])?;
                account_to_check = Some(known_account(tx, goal.message_id)?);
            }
            Plan::Check | Plan::GiveUp => {
                give_up(tx, goal.message_id)?;
            }
            Plan::Send(send) => {
                to_send = Some(send);
                break;
            }
        }
    }
    if let Some(account_id) = account_to_check {
        return Ok(Next::Check(moves::compare_all(tx, account_id)?));
    }
    let Some(send) = to_send else {
        return Ok(Next::Nothing);
    };
    Ok(match moves::find_folder(tx, send.folder_id)? {
        Some(folder) => Next::Send(send.change, Box::new(folder)),
        None => Next::Nothing,
    })
}

/// Collects messages that need the same change from this folder, and records that it is sent.
pub(crate) fn begin(
    tx: &Transaction<'_>,
    operation_id: i64,
    folder_id: i64,
    limit: i64,
) -> Result<Option<Batch>> {
    let mut batch: Option<Batch> = None;
    let mut skipped = 0;
    for goal in goals(tx, operation_id)? {
        let Plan::Send(send) = plan(tx, &goal)? else {
            continue;
        };
        let batch = batch.get_or_insert_with(|| Batch {
            operation_id,
            change: send.change,
            folder_id,
            messages: Vec::new(),
            is_copied: send.is_copied,
        });
        if send.folder_id == folder_id
            && send.change == batch.change
            && send.is_copied == batch.is_copied
        {
            batch.messages.push((goal.message_id, send.uid));
            if i64::try_from(batch.messages.len()).unwrap_or(i64::MAX) >= limit {
                break;
            }
        } else {
            skipped += 1;
            if skipped > MAX_SKIPPED {
                break;
            }
        }
    }
    let Some(mut batch) = batch else {
        return Ok(None);
    };
    for (message_id, _) in &batch.messages {
        doubt(tx, *message_id, Doubt::Sent)?;
    }
    batch.messages.sort_unstable_by_key(|(_, uid)| *uid);
    Ok(Some(batch))
}

/// Records that the server has made a change. `new_uids` and the result are as in [`moves::complete`].
pub(crate) fn complete(
    tx: &Transaction<'_>,
    batch: &Batch,
    new_uids: &[(u32, u32)],
) -> Result<Vec<Folder>> {
    let (Change::Move { to, .. } | Change::Copy { to }) = batch.change else {
        return Ok(Vec::new());
    };
    let is_move = matches!(batch.change, Change::Move { .. });
    let to_bin = is_bin(role(tx, to)?);
    let stays = is_automatic(role(tx, batch.folder_id)?) && !to_bin;
    let mut is_unknown = false;
    for (message_id, uid) in &batch.messages {
        if to_bin {
            // It has no labels anymore, also where the user wants it again meanwhile.
            tx.prepare_cached(
                "DELETE FROM departures WHERE message_id = ?1 AND operation_id = ?2",
            )?
            .execute([*message_id, batch.operation_id])?;
            tx.prepare_cached(
                "UPDATE placements SET uid = -id
                 WHERE message_id = ?1 AND folder_id <> ?2 AND uid > 0",
            )?
            .execute([*message_id, to])?;
        } else if is_move && !stays {
            left(tx, *message_id, batch.folder_id, *uid)?;
        }
        let new_uid = new_uids.iter().find(|(old, _)| old == uid);
        let doubt = if let Some(&(_, new_uid)) = new_uid {
            if goal(tx, *message_id)? == Some(batch.operation_id) {
                record(tx, batch.operation_id, *message_id, to, new_uid)?;
            }
            Doubt::None
        } else {
            is_unknown = true;
            Doubt::Checking
        };
        tx.prepare_cached(
            "UPDATE label_goals SET doubt = ?2, checks = checks + ?3 WHERE message_id = ?1",
        )?
        .execute([
            *message_id,
            doubt as i64,
            i64::from(doubt == Doubt::Checking),
        ])?;
    }
    operations::start_over(tx, batch.operation_id)?;
    let unknown = is_unknown
        .then(|| moves::find_folder(tx, to))
        .transpose()?
        .flatten();
    // Until it was compared, nobody knows what to do next.
    let unknown = unknown.map(|folder| moves::compare_soon(tx, folder));
    let mut to_look_at = automatic_folders(tx, batch)?;
    to_look_at.extend(unknown.transpose()?);
    Ok(to_look_at)
}

/// The folders where the messages of a batch are by themselves now, but nobody has seen them there yet.
fn automatic_folders(tx: &Transaction<'_>, batch: &Batch) -> Result<Vec<Folder>> {
    let mut statement = tx.prepare_cached(
        "SELECT folder_id FROM placements p JOIN folders f ON f.id = p.folder_id
         WHERE message_id = ?1 AND uid < 0 AND f.role IN ('all', 'flagged', 'sent', 'drafts')",
    )?;
    let mut ids = BTreeSet::new();
    for (message_id, _) in &batch.messages {
        for id in statement.query_map([*message_id], |row| row.get(0))? {
            ids.insert(id?);
        }
    }
    let mut folders = Vec::new();
    for id in ids {
        folders.extend(moves::find_folder(tx, id)?);
    }
    Ok(folders)
}

/// Records that the server does not have a message in a folder anymore.
fn left(tx: &Transaction<'_>, message_id: i64, folder_id: i64, uid: u32) -> Result<()> {
    tx.prepare_cached("DELETE FROM departures WHERE folder_id = ?1 AND uid = ?2")?
        .execute(params![folder_id, uid])?;
    tx.prepare_cached(
        "UPDATE placements SET uid = -id WHERE message_id = ?1 AND folder_id = ?2 AND uid = ?3",
    )?
    .execute(params![message_id, folder_id, uid])?;
    Ok(())
}

/// Records that an earlier change has taken all labels from a message, except where it is now.
pub(crate) fn lost(tx: &Transaction<'_>, message_id: i64, to: Option<i64>) -> Result<()> {
    if has_goal(tx, message_id)? {
        tx.prepare_cached(
            "UPDATE placements SET uid = -id
             WHERE message_id = ?1 AND folder_id IS NOT ?2 AND uid > 0",
        )?
        .execute(params![message_id, to])?;
    }
    Ok(())
}

/// Keeps a message in a folder where the server does not have it anymore, if it should be there.
pub(crate) fn keep(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<bool> {
    let kept = tx
        .prepare_cached(
            "UPDATE placements SET uid = -id WHERE folder_id = ?1 AND uid = ?2
                 AND EXISTS (SELECT 1 FROM label_goals g WHERE g.message_id = placements.message_id)",
        )?
        .execute(params![folder_id, uid])?;
    Ok(kept > 0)
}

/// Prepares for forgetting all UIDs of a folder ([`crate::folders::reset`]).
pub(crate) fn forget_uids(tx: &Transaction<'_>, folder_id: i64) -> Result<()> {
    for sql in [
        "UPDATE placements SET uid = -id WHERE folder_id = ?1 AND uid > 0
             AND EXISTS (SELECT 1 FROM label_goals g WHERE g.message_id = placements.message_id)",
        "DELETE FROM departures WHERE folder_id = ?1
             AND operation_id IN (SELECT operation_id FROM label_goals)",
    ] {
        tx.execute(sql, [folder_id])?;
    }
    Ok(())
}
