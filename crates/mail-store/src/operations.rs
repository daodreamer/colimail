//! The queue of local changes that the server does not have yet (DESIGN.md section 5).
//!
//! A change is visible at once: [`set_flag`] writes it to the placements and queues it in the same
//! transaction. Until the server has it, `server_seen` and `server_flagged` keep what the server is
//! known to have. This way sync cannot overwrite the change, and undoing it shows the latest state
//! of the server instead of an old one.
//!
//! To send changes, ask for the [`next`] one, open its folder, call [`begin`], and report the result
//! with [`complete`] or [`fail`]. All of this can stop anywhere and be repeated.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{Result, folders::Folder, text_enum::text_enum};

text_enum!(
    /// A flag that the user can change.
    Flag {
        Seen = "seen",
        Flagged = "flagged",
    }
);

text_enum!(State {
    Queued = "queued",
    /// It was sent at least once. If no answer came, nobody knows whether the server has the change,
    /// so it has to be sent again even if the user has changed their mind.
    Started = "started",
    /// It was given up and undone. The row stays until the user has seen it.
    Failed = "failed",
});

impl Flag {
    const ALL: [Self; 2] = [Self::Seen, Self::Flagged];

    /// The value of `operations.kind`.
    fn kind(self) -> &'static str {
        match self {
            Self::Seen => "set_seen",
            Self::Flagged => "set_flagged",
        }
    }

    fn from_kind(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|flag| flag.kind() == kind)
    }

    /// The column with the state that the user sees.
    pub(crate) fn column(self) -> &'static str {
        self.as_str()
    }

    fn server_column(self) -> &'static str {
        match self {
            Self::Seen => "server_seen",
            Self::Flagged => "server_flagged",
        }
    }
}

/// The value of `operations.payload_json`.
fn payload(value: bool) -> &'static str {
    if value {
        r#"{"value":true}"#
    } else {
        r#"{"value":false}"#
    }
}

/// What to do next for an account.
#[derive(Clone, Debug)]
pub enum Next {
    Nothing,
    /// Not before this time, in Unix seconds.
    Later(i64),
    /// Open this folder and call [`begin`].
    Now {
        operation_id: i64,
        folder: Folder,
        /// How often it was tried in a row without success.
        attempts: u32,
        /// Why the last attempt failed.
        last_error: Option<String>,
    },
}

/// Messages in one folder that get the same change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub operation_id: i64,
    pub flag: Flag,
    pub value: bool,
    pub folder_id: i64,
    /// Message IDs with their UIDs in the folder.
    pub messages: Vec<(i64, u32)>,
}

/// Changes that were undone because the server did not accept them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub id: i64,
    pub account_id: i64,
    pub flag: Flag,
    pub value: bool,
    pub messages: u32,
    pub error: Option<String>,
}

/// Changes a flag of messages in all of their folders, and queues that for the server. Returns the
/// accounts that have something to send.
///
/// Changing something back before it was sent leaves nothing to do.
pub fn set_flag(
    tx: &Transaction<'_>,
    messages: &[i64],
    flag: Flag,
    value: bool,
    now: i64,
) -> Result<BTreeSet<i64>> {
    let (shown, known) = (flag.column(), flag.server_column());
    let mut find = tx.prepare_cached(&format!(
        "SELECT account_id FROM messages m WHERE id = ?1
             AND EXISTS (SELECT 1 FROM placements WHERE message_id = m.id AND {shown} <> ?2)"
    ))?;
    // A failure is no news anymore if the user has just tried again.
    let mut replace = tx.prepare_cached(
        "DELETE FROM operation_targets WHERE message_id = ?1 AND operation_id IN (
             SELECT o.id FROM operation_targets t JOIN operations o ON o.id = t.operation_id
             WHERE t.message_id = ?1 AND o.kind = ?2 AND o.state <> ?3)",
    )?;
    let mut change = tx.prepare_cached(&format!(
        "UPDATE placements SET {known} = ifnull({known}, {shown}), {shown} = ?2
         WHERE message_id = ?1"
    ))?;
    let mut is_needed = tx.prepare_cached(&format!(
        "SELECT 1 FROM placements WHERE message_id = ?1 AND {known} <> ?2"
    ))?;
    let mut add = tx.prepare_cached("INSERT INTO operation_targets VALUES (?1, ?2)")?;

    let mut operations = BTreeMap::new();
    for &message_id in messages {
        let account_id: Option<i64> = find
            .query_row(params![message_id, value], |row| row.get(0))
            .optional()?;
        let Some(account_id) = account_id else {
            continue;
        };
        replace.execute(params![message_id, flag.kind(), State::Started])?;
        change.execute(params![message_id, value])?;
        if !is_needed.exists(params![message_id, value])? && active(tx, message_id, flag)?.is_none()
        {
            release(tx, message_id, flag)?;
            continue;
        }
        let operation_id = match operations.get(&account_id) {
            Some(&id) => id,
            None => {
                let id = insert(tx, account_id, flag, value, State::Queued, now)?;
                operations.insert(account_id, id);
                id
            }
        };
        add.execute([operation_id, message_id])?;
    }
    Ok(operations.into_keys().collect())
}

fn insert(
    tx: &Transaction<'_>,
    account_id: i64,
    flag: Flag,
    value: bool,
    state: State,
    now: i64,
) -> Result<i64> {
    let id = tx
        .prepare_cached(
            "INSERT INTO operations (account_id, kind, payload_json, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .insert(params![account_id, flag.kind(), payload(value), state, now])?;
    Ok(id)
}

/// Whether changes of the account still have to reach the server.
pub fn is_waiting(tx: &Transaction<'_>, account_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM operations WHERE account_id = ?1 AND state <> ?2";
    let mut statement = tx.prepare_cached(query)?;
    Ok(statement.exists(params![account_id, State::Failed])?)
}

/// How many messages of the account have a change that still has to reach the server. A message
/// with several changes counts for each.
pub fn count_waiting(tx: &Transaction<'_>, account_id: i64) -> Result<u32> {
    Ok(tx.query_row(
        "SELECT count(*) FROM operation_targets t JOIN operations o ON o.id = t.operation_id
         WHERE o.account_id = ?1 AND o.state <> ?2",
        params![account_id, State::Failed],
        |row| row.get(0),
    )?)
}

/// Returns the value that a flag of the message gets from the latest change that is waiting.
fn active(tx: &Transaction<'_>, message_id: i64, flag: Flag) -> Result<Option<bool>> {
    let payload: Option<String> = tx
        .prepare_cached(
            "SELECT payload_json FROM operation_targets t
             JOIN operations o ON o.id = t.operation_id
             WHERE t.message_id = ?1 AND o.kind = ?2 AND o.state <> ?3
             ORDER BY o.id DESC LIMIT 1",
        )?
        .query_row(params![message_id, flag.kind(), State::Failed], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(payload.map(|text| text == self::payload(true)))
}

/// Shows waiting changes also where sync has just found the message.
pub(crate) fn apply_to_new(tx: &Transaction<'_>, message_id: i64) -> Result<()> {
    let has_any = tx
        .prepare_cached("SELECT 1 FROM operation_targets WHERE message_id = ?1")?
        .exists([message_id])?;
    if !has_any {
        return Ok(());
    }
    for flag in Flag::ALL {
        if let Some(value) = active(tx, message_id, flag)? {
            let (shown, known) = (flag.column(), flag.server_column());
            tx.prepare_cached(&format!(
                "UPDATE placements SET {known} = {shown}, {shown} = ?2
                 WHERE message_id = ?1 AND {known} IS NULL"
            ))?
            .execute(params![message_id, value])?;
        }
    }
    Ok(())
}

/// Shows what the server has, unless another change is waiting.
fn release(tx: &Transaction<'_>, message_id: i64, flag: Flag) -> Result<()> {
    if active(tx, message_id, flag)?.is_some() {
        return Ok(());
    }
    let (shown, known) = (flag.column(), flag.server_column());
    // Separate, because the interface reads messages again when the first one changes something.
    for sql in [
        format!(
            "UPDATE placements SET {shown} = {known} WHERE message_id = ?1 AND {known} <> {shown}"
        ),
        format!(
            "UPDATE placements SET {known} = NULL WHERE message_id = ?1 AND {known} IS NOT NULL"
        ),
    ] {
        tx.prepare_cached(&sql)?.execute([message_id])?;
    }
    Ok(())
}

struct Operation {
    id: i64,
    flag: Flag,
    value: bool,
    attempts: u32,
    next_attempt_at: Option<i64>,
    last_error: Option<String>,
}

impl Operation {
    const COLUMNS: &str = "id, kind, payload_json, attempts, next_attempt_at, last_error";

    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let kind = row.get_ref(1)?.as_str()?;
        let flag = Flag::from_kind(kind).ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(1, "kind".to_owned(), rusqlite::types::Type::Text)
        })?;
        Ok(Self {
            id: row.get(0)?,
            flag,
            value: row.get_ref(2)?.as_str()? == payload(true),
            attempts: row.get(3)?,
            next_attempt_at: row.get(4)?,
            last_error: row.get(5)?,
        })
    }
}

/// Finds the oldest change that can be sent. Those whose messages are in no folder at the moment
/// have to wait until sync finds them again, or notices that they are gone.
///
/// `max_pause` is the longest time that is ever passed to [`begin`]. If a change should wait longer
/// than that, the clock was set back.
pub fn next(tx: &Transaction<'_>, account_id: i64, now: i64, max_pause: i64) -> Result<Next> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT {} FROM operations WHERE account_id = ?1 AND state <> ?2 ORDER BY id",
        Operation::COLUMNS
    ))?;
    let operations = statement
        .query_map(params![account_id, State::Failed], Operation::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for operation in operations {
        // Somebody else may have made the same change on the server.
        settle(tx, operation.id, operation.flag, operation.value)?;
        let folder = tx
            .prepare_cached(&format!(
                "SELECT f.* FROM operation_targets t
                 CROSS JOIN placements p ON p.message_id = t.message_id
                 CROSS JOIN folders f ON f.id = p.folder_id
                 WHERE t.operation_id = ?1 AND p.{} <> ?2 AND f.uidvalidity IS NOT NULL LIMIT 1",
                operation.flag.server_column()
            ))?
            .query_row(params![operation.id, operation.value], Folder::from_row)
            .optional()?;
        let Some(folder) = folder else {
            continue;
        };
        // Later changes may depend on this one, so they wait as well.
        return Ok(match operation.next_attempt_at {
            Some(time) if time > now && time - now <= max_pause => Next::Later(time),
            _ => Next::Now {
                operation_id: operation.id,
                folder,
                attempts: operation.attempts,
                last_error: operation.last_error,
            },
        });
    }
    Ok(Next::Nothing)
}

/// Returns up to `limit` messages of the folder that need the change, and records the attempt.
/// Unless its result is reported, the next one is not before `next_attempt_at`. Returns `None` if
/// nothing is left to do there, for example because the user has undone it.
pub fn begin(
    tx: &Transaction<'_>,
    operation_id: i64,
    folder_id: i64,
    limit: usize,
    next_attempt_at: i64,
) -> Result<Option<Batch>> {
    let query = format!(
        "SELECT {} FROM operations WHERE id = ?1",
        Operation::COLUMNS
    );
    let operation = tx
        .query_row(&query, [operation_id], Operation::from_row)
        .optional()?;
    let Some(Operation { flag, value, .. }) = operation else {
        return Ok(None);
    };
    let mut statement = tx.prepare_cached(&format!(
        "SELECT p.message_id, p.uid FROM operation_targets t
         CROSS JOIN placements p ON p.message_id = t.message_id
         WHERE t.operation_id = ?1 AND p.folder_id = ?2 AND p.{} <> ?3 LIMIT ?4",
        flag.server_column()
    ))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let messages = statement
        .query_map(params![operation_id, folder_id, value, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if messages.is_empty() {
        return Ok(None);
    }
    tx.execute(
        "UPDATE operations SET state = ?2, attempts = attempts + 1, next_attempt_at = ?3
         WHERE id = ?1",
        params![operation_id, State::Started, next_attempt_at],
    )?;
    Ok(Some(Batch {
        operation_id,
        flag,
        value,
        folder_id,
        messages,
    }))
}

/// Records that the server has made the change.
pub fn complete(tx: &Transaction<'_>, batch: &Batch) -> Result<()> {
    // Gmail changes a message in all folders at once.
    let known = batch.flag.server_column();
    let mut update = tx.prepare_cached(&format!(
        "UPDATE placements SET {known} = ?4
         WHERE message_id = ?1 AND {known} <> ?4 AND (
             (folder_id = ?2 AND uid = ?3)
             OR EXISTS (SELECT 1 FROM messages WHERE id = ?1 AND gm_msgid IS NOT NULL))"
    ))?;
    for (message_id, uid) in &batch.messages {
        update.execute(params![message_id, batch.folder_id, uid, batch.value])?;
    }
    settle(tx, batch.operation_id, batch.flag, batch.value)?;
    start_over(tx, batch.operation_id)
}

/// Remembers why an attempt failed that will be repeated.
pub fn set_error(tx: &Transaction<'_>, operation_id: i64, error: &str) -> Result<()> {
    let update = "UPDATE operations SET last_error = ?2 WHERE id = ?1";
    tx.execute(update, params![operation_id, error])?;
    Ok(())
}

/// Gives the change up for these messages, so that they show what the server has. Messages that
/// have the change after all are left out.
pub fn fail(tx: &Transaction<'_>, batch: &Batch, error: &str) -> Result<()> {
    settle(tx, batch.operation_id, batch.flag, batch.value)?;
    let account: Option<(i64, i64)> = tx
        .query_row(
            "SELECT account_id, created_at FROM operations WHERE id = ?1",
            [batch.operation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((account_id, created_at)) = account else {
        return Ok(());
    };
    let mut remove = tx.prepare_cached(
        "DELETE FROM operation_targets WHERE operation_id = ?1 AND message_id = ?2",
    )?;
    let mut failed = None;
    for (message_id, _) in &batch.messages {
        if remove.execute([batch.operation_id, *message_id])? == 0 {
            continue;
        }
        let failed = match failed {
            Some(id) => id,
            None => {
                let (flag, value) = (batch.flag, batch.value);
                let id = failure(tx, account_id, flag, value, error, created_at)?;
                *failed.insert(id)
            }
        };
        tx.prepare_cached("INSERT OR IGNORE INTO operation_targets VALUES (?1, ?2)")?
            .execute([failed, *message_id])?;
        release(tx, *message_id, batch.flag)?;
    }
    start_over(tx, batch.operation_id)
}

/// Returns the row that collects failures of this kind, so that there are never many.
fn failure(
    tx: &Transaction<'_>,
    account_id: i64,
    flag: Flag,
    value: bool,
    error: &str,
    now: i64,
) -> Result<i64> {
    let known = tx
        .query_row(
            "SELECT id FROM operations WHERE account_id = ?1 AND kind = ?2 AND payload_json = ?3
                 AND state = ?4 AND last_error = ?5",
            params![
                account_id,
                flag.kind(),
                payload(value),
                State::Failed,
                error
            ],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = known {
        return Ok(id);
    }
    let id = insert(tx, account_id, flag, value, State::Failed, now)?;
    set_error(tx, id, error)?;
    Ok(id)
}

/// What was given up, until it is [dismissed](dismiss).
pub fn failures(tx: &Transaction<'_>) -> Result<Vec<Failure>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT {}, account_id,
             (SELECT count(*) FROM operation_targets WHERE operation_id = operations.id)
         FROM operations WHERE state = ?1 ORDER BY id",
        Operation::COLUMNS
    ))?;
    let failures = statement.query_map([State::Failed], |row| {
        let operation = Operation::from_row(row)?;
        Ok(Failure {
            id: operation.id,
            account_id: row.get(6)?,
            flag: operation.flag,
            value: operation.value,
            messages: row.get(7)?,
            error: operation.last_error,
        })
    })?;
    Ok(failures.collect::<rusqlite::Result<_>>()?)
}

/// Queues a change that failed once more, and forgets the failure. Returns the accounts that have
/// something to send.
pub fn retry(tx: &Transaction<'_>, id: i64, now: i64) -> Result<BTreeSet<i64>> {
    let query = format!(
        "SELECT {} FROM operations WHERE id = ?1 AND state = ?2",
        Operation::COLUMNS
    );
    let operation = tx
        .query_row(&query, params![id, State::Failed], Operation::from_row)
        .optional()?;
    let Some(Operation { flag, value, .. }) = operation else {
        return Ok(BTreeSet::new());
    };
    let messages = tx
        .prepare_cached("SELECT message_id FROM operation_targets WHERE operation_id = ?1")?
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // First, so that it cannot be mixed up with what happens now.
    dismiss(tx, id)?;
    set_flag(tx, &messages, flag, value, now)
}

/// Forgets a failure that the user has seen.
pub fn dismiss(tx: &Transaction<'_>, id: i64) -> Result<()> {
    let delete = "DELETE FROM operations WHERE id = ?1 AND state = ?2";
    tx.execute(delete, params![id, State::Failed])?;
    Ok(())
}

/// The next part of an operation has nothing to do with the attempts before it.
fn start_over(tx: &Transaction<'_>, operation_id: i64) -> Result<()> {
    tx.execute(
        "UPDATE operations SET attempts = 0, next_attempt_at = NULL, last_error = NULL
         WHERE id = ?1",
        [operation_id],
    )?;
    Ok(())
}

/// Takes the messages off the list that have the change everywhere on the server.
fn settle(tx: &Transaction<'_>, operation_id: i64, flag: Flag, value: bool) -> Result<()> {
    let known = flag.server_column();
    let mut statement = tx.prepare_cached(&format!(
        "SELECT message_id FROM operation_targets t WHERE operation_id = ?1
             AND EXISTS (SELECT 1 FROM placements WHERE message_id = t.message_id)
             AND NOT EXISTS (
                 SELECT 1 FROM placements WHERE message_id = t.message_id AND {known} <> ?2)
             -- An older change that is still on its way would replace this one.
             AND NOT EXISTS (
                 SELECT 1 FROM operation_targets older
                 JOIN operations o ON o.id = older.operation_id
                 WHERE older.message_id = t.message_id AND o.id < ?1 AND o.kind = ?3
                     AND o.state <> ?4)"
    ))?;
    let settled = statement
        .query_map(
            params![operation_id, value, flag.kind(), State::Failed],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let mut remove = tx.prepare_cached(
        "DELETE FROM operation_targets WHERE operation_id = ?1 AND message_id = ?2",
    )?;
    for message_id in settled {
        remove.execute([operation_id, message_id])?;
        release(tx, message_id, flag)?;
    }
    Ok(())
}
