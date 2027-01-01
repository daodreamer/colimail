//! Messages that are being sent.
//!
//! The whole message is saved with its Message-ID before anything is sent, and [`begin`] must be
//! committed before its first byte leaves. A message that is still [`State::Sending`] when nothing
//! sends it may or may not have arrived. It becomes [`State::Unknown`], and only the user can send
//! it again. That an attempt may have arrived is never forgotten ([`Entry::may_have_arrived`]).
//!
//! A message can have a time ([`Entry::send_at`]). Before that, nothing sends it, and if it is missed
//! by more than [`LATEST`], the user decides.
//!
//! The draft stays until it is certain that the message was sent. Afterwards, the row here stays
//! until the folder for sent messages has a copy.

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::{
    Result,
    accounts::Provider,
    addresses, drafts,
    folders::{Folder, FolderRole},
    messages::NewMessage,
    moves,
    text_enum::text_enum,
    threads,
};

/// The name of the folder for an account that has none.
const FOLDER_NAME: &str = "Sent";
/// How many seconds after its time a message is still sent without asking.
pub const LATEST: i64 = 24 * 60 * 60;
/// Why a message has failed whose time was missed by more than that.
pub const OVERDUE: &str = "overdue";

text_enum!(State {
    Queued = "queued",
    /// Some of it may have left this computer.
    Sending = "sending",
    /// The last attempt has certainly failed, and there is no other unless the user wants that. An
    /// earlier one may have arrived, see [`Entry::may_have_arrived`].
    Failed = "failed",
    /// Nobody knows whether it was sent.
    Unknown = "unknown",
    /// Certainly sent. The folder for sent messages has no copy yet.
    Sent = "sent",
    /// Like [`Self::Sent`], but that copy cannot be saved.
    Uncopied = "uncopied",
});

/// A recipient that the server does not accept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejected {
    pub address: String,
    /// The explanation of the server.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub account_id: i64,
    /// `None` after it was sent.
    pub draft_id: Option<i64>,
    pub state: State,
    pub message_id_header: String,
    pub blob_key: String,
    pub subject: String,
    pub sender: String,
    /// Everybody who gets it.
    pub recipients: Vec<String>,
    /// Those that the message does not mention.
    pub bcc: Vec<String>,
    /// How often sending it was tried without success.
    pub attempts: u32,
    pub next_attempt_at: Option<i64>,
    pub last_error: Option<String>,
    pub error_text: Option<String>,
    pub rejected: Vec<Rejected>,
    pub checks: u32,
    /// The result of an attempt was unknown, so somebody may have got the message.
    pub may_have_arrived: bool,
    /// Not before this time, in Unix seconds.
    pub send_at: Option<i64>,
    /// Its date has to be set when it is sent, see [`set_date`].
    pub needs_date: bool,
    pub created_at: i64,
    /// Since when it is in this state.
    pub changed_at: i64,
}

fn list_from(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

fn to_json(list: &[String]) -> String {
    serde_json::to_string(list).expect("plain strings serialize")
}

impl Entry {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let rejected: Option<String> = row.get("rejected_json")?;
        let rejected: Vec<(String, String)> = rejected
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Ok(Self {
            id: row.get("id")?,
            account_id: row.get("account_id")?,
            draft_id: row.get("draft_id")?,
            state: row.get("state")?,
            message_id_header: row.get("message_id_header")?,
            blob_key: row.get("blob_key")?,
            subject: row.get("subject")?,
            sender: row.get("sender")?,
            recipients: list_from(&row.get::<_, String>("recipients_json")?),
            bcc: list_from(&row.get::<_, String>("bcc_json")?),
            attempts: row.get("attempts")?,
            next_attempt_at: row.get("next_attempt_at")?,
            last_error: row.get("last_error")?,
            error_text: row.get("error_text")?,
            rejected: rejected
                .into_iter()
                .map(|(address, text)| Rejected { address, text })
                .collect(),
            checks: row.get("checks")?,
            may_have_arrived: row.get("may_have_arrived")?,
            send_at: row.get("send_at")?,
            needs_date: row.get("needs_date")?,
            created_at: row.get("created_at")?,
            changed_at: row.get("changed_at")?,
        })
    }
}

impl Entry {
    /// Whether the draft must stay as it is, because the message is or may be on its way. After an
    /// attempt that may have arrived, only [`take_back`] makes another message of it.
    pub fn is_locked(&self) -> bool {
        self.state != State::Failed || self.may_have_arrived
    }

    /// Whether it waits for its time.
    pub fn is_scheduled(&self, now: i64) -> bool {
        self.state == State::Queued && self.send_at.is_some_and(|time| time > now)
    }

    /// Whether finding the message on the server would show that it was sent.
    pub fn is_unsettled(&self) -> bool {
        self.state == State::Unknown
            || (self.may_have_arrived && matches!(self.state, State::Queued | State::Failed))
    }
}

/// A message that is ready to be sent.
#[derive(Clone, Debug)]
pub struct NewEntry {
    pub draft_id: i64,
    /// Which version of the draft it was made of.
    pub version: i64,
    /// The file with the whole message.
    pub blob_key: String,
    pub sender: String,
    pub recipients: Vec<String>,
    pub bcc: Vec<String>,
    /// As in [`Entry::send_at`].
    pub send_at: Option<i64>,
}

/// Why something did not work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reason {
    pub code: String,
    pub text: Option<String>,
    pub rejected: Vec<Rejected>,
}

impl Reason {
    pub fn new(code: &str) -> Self {
        Self {
            code: code.to_owned(),
            ..Self::default()
        }
    }
}

pub fn get(tx: &Transaction<'_>, id: i64) -> Result<Option<Entry>> {
    let entry = tx
        .prepare_cached("SELECT * FROM outbox WHERE id = ?1")?
        .query_row([id], Entry::from_row);
    Ok(entry.optional()?)
}

/// Everything that is in the outbox, in the order in which it is sent.
pub fn list(tx: &Transaction<'_>) -> Result<Vec<Entry>> {
    let mut statement = tx.prepare_cached("SELECT * FROM outbox ORDER BY id")?;
    let entries = statement.query_map([], Entry::from_row)?;
    Ok(entries.collect::<rusqlite::Result<_>>()?)
}

/// How many messages still have to leave this computer, without those that wait for their time.
pub fn count_unsent(tx: &Transaction<'_>, now: i64) -> Result<u32> {
    let query = "SELECT count(*) FROM outbox
        WHERE state = 'sending' OR (state = 'queued' AND ifnull(send_at, ?1) <= ?1)";
    Ok(tx
        .prepare_cached(query)?
        .query_row([now], |row| row.get(0))?)
}

/// How many messages wait for a time that comes until `end`.
pub fn count_scheduled(tx: &Transaction<'_>, now: i64, end: i64) -> Result<u32> {
    let query = "SELECT count(*) FROM outbox
        WHERE state = 'queued' AND send_at > ?1 AND send_at <= ?2";
    Ok(tx
        .prepare_cached(query)?
        .query_row([now, end], |row| row.get(0))?)
}

/// Whether deleting the account would lose a message that may still have to be sent.
pub fn is_in_use(tx: &Transaction<'_>, account_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM outbox WHERE account_id = ?1
         AND (state IN ('queued', 'sending', 'unknown')
             OR (state = 'failed' AND may_have_arrived = 1))";
    Ok(tx.prepare_cached(query)?.exists([account_id])?)
}

/// Where the message of a draft is on its way, if it is.
pub fn of_draft(tx: &Transaction<'_>, draft_id: i64) -> Result<Option<Entry>> {
    let entry = tx
        .prepare_cached("SELECT * FROM outbox WHERE draft_id = ?1")?
        .query_row([draft_id], Entry::from_row);
    Ok(entry.optional()?)
}

/// Whether the message of a draft is, or may be, on its way, so that the draft must stay as it is.
/// The SQL is the same with `drafts.id`.
pub(crate) const IS_LOCKED: &str = "EXISTS (SELECT 1 FROM outbox
    WHERE draft_id = drafts.id AND (state <> 'failed' OR may_have_arrived = 1))";

pub(crate) fn is_locked(tx: &Transaction<'_>, draft_id: i64) -> Result<bool> {
    let entry = of_draft(tx, draft_id)?;
    Ok(entry.is_some_and(|entry| entry.is_locked()))
}

/// Puts the message of a draft into the outbox and closes the draft. Returns `None` if the draft is
/// gone, has changed since the message was made, or is on its way already.
pub fn add(tx: &Transaction<'_>, new: &NewEntry, now: i64) -> Result<Option<i64>> {
    let Some(draft) = drafts::get(tx, new.draft_id)?.filter(|d| d.version == new.version) else {
        return Ok(None);
    };
    if of_draft(tx, draft.id)?.is_some() {
        return Ok(None);
    }
    let id = tx
        .prepare_cached(
            "INSERT INTO outbox (account_id, draft_id, message_id_header, blob_key, state, subject,
                 sender, recipients_json, bcc_json, created_at, changed_at, send_at, needs_date)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?11 IS NOT NULL)",
        )?
        .insert(params![
            draft.content.account_id,
            draft.id,
            draft.message_id_header,
            new.blob_key,
            State::Queued,
            draft.content.subject,
            new.sender,
            to_json(&new.recipients),
            to_json(&new.bcc),
            now,
            new.send_at
        ])?;
    tx.execute("UPDATE drafts SET is_open = 0 WHERE id = ?1", [draft.id])?;
    drafts::drop_unused(tx, &draft)?;
    Ok(Some(id))
}

/// What to send next for an account.
#[derive(Clone, Debug)]
pub enum Next {
    Nothing,
    /// First, [`recover`] has something to do.
    Unsettled,
    /// Not before this time, in Unix seconds.
    Later(i64),
    Now(Box<Entry>),
}

/// The messages of account ?1 that [`recover`] settles at the time ?2: those whose sending was
/// interrupted, and those that are too late.
const IS_UNSETTLED: &str = "account_id = ?1 AND (state = 'sending'
    OR (state = 'queued' AND send_at < ?2 - ?3))";

/// Finds the oldest message that can be sent. One that has to wait, after a failure or for its
/// time, does not keep later ones from being sent. If something should wait longer than `max_pause`
/// after a failure, the clock was set back. This says nothing about the time that the user has
/// chosen, which can be far away.
///
/// Call this when nothing sends messages of the account.
pub fn next(tx: &Transaction<'_>, account_id: i64, now: i64, max_pause: i64) -> Result<Next> {
    // In the same transaction as the rest. Otherwise an interrupted one could appear in between,
    // and nobody would look again.
    let is_unsettled = format!("SELECT 1 FROM outbox WHERE {IS_UNSETTLED}");
    if tx
        .prepare_cached(&is_unsettled)?
        .exists([account_id, now, LATEST])?
    {
        return Ok(Next::Unsettled);
    }
    let mut statement = tx.prepare_cached(
        "SELECT * FROM outbox WHERE account_id = ?1 AND state = 'queued' ORDER BY id",
    )?;
    let entries = statement.query_map([account_id], Entry::from_row)?;
    let mut later = None;
    for entry in entries {
        let entry = entry?;
        let pause = entry.next_attempt_at;
        let pause = pause.filter(|time| *time > now && time - now <= max_pause);
        let time = entry.send_at.filter(|time| *time > now);
        match pause.max(time) {
            Some(time) => later = Some(later.map_or(time, |other: i64| other.min(time))),
            None => return Ok(Next::Now(Box::new(entry))),
        }
    }
    Ok(later.map_or(Next::Nothing, Next::Later))
}

/// What [`begin`] has found out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Begin {
    /// Send it.
    Go,
    /// It must not be sent, because the user has taken it back or chosen another time, or because
    /// it is too late.
    Gone,
    /// It must not be sent, because the server has shown that an earlier attempt has arrived. The
    /// rest is as after [`sent`], including what is returned.
    Arrived(Vec<i64>),
}

/// Whether message ?1 may be sent at the time ?2. ?3 is [`LATEST`].
const IS_DUE: &str = "id = ?1 AND state = 'queued'
    AND (send_at IS NULL OR send_at BETWEEN ?2 - ?3 AND ?2)";

/// Records that a message has another file now, which only differs in its date. Returns `false` if it
/// must not be sent anymore, or has another file already.
pub fn set_date(
    tx: &Transaction<'_>,
    id: i64,
    old_blob_key: &str,
    blob_key: &str,
    now: i64,
) -> Result<bool> {
    // What may have arrived has to stay the same message.
    let update = format!(
        "UPDATE outbox SET blob_key = ?5
         WHERE {IS_DUE} AND blob_key = ?4 AND needs_date = 1 AND may_have_arrived = 0"
    );
    let values = params![id, now, LATEST, old_blob_key, blob_key];
    Ok(tx.execute(&update, values)? > 0)
}

/// Records that the message is about to leave this computer. Commit this before its first byte
/// does.
pub fn begin(tx: &Transaction<'_>, id: i64, now: i64) -> Result<Begin> {
    let entry = get(tx, id)?;
    if entry.is_some_and(|entry| entry.is_unsettled()) && is_there(tx, id, true)? {
        return Ok(match sent(tx, id, now)? {
            Some(accounts) => Begin::Arrived(accounts),
            None => Begin::Gone,
        });
    }
    let update = format!("UPDATE outbox SET state = 'sending', changed_at = ?2 WHERE {IS_DUE}");
    Ok(if tx.execute(&update, [id, now, LATEST])? > 0 {
        Begin::Go
    } else {
        Begin::Gone
    })
}

/// Marks messages whose sending was interrupted, and those that are too late to be sent without
/// asking. Call this when nothing sends messages of the account.
pub fn recover(tx: &Transaction<'_>, account_id: i64, now: i64) -> Result<()> {
    let unsettled = tx
        .prepare_cached(&format!(
            "SELECT id, state FROM outbox WHERE {IS_UNSETTLED}"
        ))?
        .query_map([account_id, now, LATEST], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<(i64, State)>>>()?;
    for (id, state) in unsettled {
        if state == State::Sending {
            lose(tx, id, "interrupted", now)?;
        } else {
            fail(tx, id, &Reason::new(OVERDUE), now)?;
        }
    }
    Ok(())
}

/// Records that nobody knows whether a message was sent, and why.
pub fn lose(tx: &Transaction<'_>, id: i64, error: &str, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE outbox SET state = 'unknown', last_error = ?2, changed_at = ?3, checks = 0,
             next_check_at = ?3, error_text = NULL, rejected_json = NULL, may_have_arrived = 1
         WHERE id = ?1 AND state = 'sending'",
        params![id, error, now],
    )?;
    Ok(())
}

fn set_reason(tx: &Transaction<'_>, id: i64, reason: &Reason) -> Result<()> {
    let rejected: Vec<_> = reason
        .rejected
        .iter()
        .map(|rejected| (&rejected.address, &rejected.text))
        .collect();
    let rejected = (!rejected.is_empty())
        .then(|| serde_json::to_string(&rejected).expect("plain strings serialize"));
    tx.execute(
        "UPDATE outbox SET last_error = ?2, error_text = ?3, rejected_json = ?4 WHERE id = ?1",
        params![id, reason.code, reason.text, rejected],
    )?;
    Ok(())
}

/// Records that a message was certainly not sent, and will be tried again at `next_attempt_at`.
pub fn defer(tx: &Transaction<'_>, id: i64, reason: &Reason, next_attempt_at: i64) -> Result<()> {
    let updated = tx.execute(
        "UPDATE outbox SET state = 'queued', attempts = attempts + 1, next_attempt_at = ?2
         WHERE id = ?1 AND state IN ('queued', 'sending')",
        [id, next_attempt_at],
    )?;
    if updated > 0 {
        set_reason(tx, id, reason)?;
    }
    Ok(())
}

/// Records why the messages of an account have to wait, which has nothing to do with them. Those
/// whose time has not come yet do not wait for that.
pub fn set_waiting(tx: &Transaction<'_>, account_id: i64, code: &str, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE outbox SET last_error = ?2, error_text = NULL, rejected_json = NULL
         WHERE account_id = ?1 AND state = 'queued' AND last_error IS NOT ?2
             AND ifnull(send_at, ?3) <= ?3",
        params![account_id, code, now],
    )?;
    Ok(())
}

/// Records that a message was certainly not sent, and is not tried again. The draft can be changed.
pub fn fail(tx: &Transaction<'_>, id: i64, reason: &Reason, now: i64) -> Result<()> {
    let updated = tx.execute(
        "UPDATE outbox SET state = 'failed', changed_at = ?2, next_attempt_at = NULL
         WHERE id = ?1 AND state IN ('queued', 'sending')",
        [id, now],
    )?;
    if updated > 0 {
        set_reason(tx, id, reason)?;
    }
    Ok(())
}

/// Like [`fail`] for everything that waits to be sent from an account, because none of it can be.
/// Until the time of the others, that may be over.
pub fn fail_all(tx: &Transaction<'_>, account_id: i64, reason: &Reason, now: i64) -> Result<()> {
    let waiting = tx
        .prepare_cached(
            "SELECT id FROM outbox
             WHERE account_id = ?1 AND state = 'queued' AND ifnull(send_at, ?2) <= ?2",
        )?
        .query_map([account_id, now], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in waiting {
        fail(tx, id, reason, now)?;
    }
    Ok(())
}

/// Records that a message was sent, which is certain or what the user has decided. Its draft is
/// deleted, and the message that it answers or forwards is marked. Returns the accounts that have
/// something to send, or `None` if no attempt was made that can have arrived.
pub fn sent(tx: &Transaction<'_>, id: i64, now: i64) -> Result<Option<Vec<i64>>> {
    let entry = get(tx, id)?.filter(|e| e.state == State::Sending || e.is_unsettled());
    let Some(entry) = entry else {
        return Ok(None);
    };
    // First, because the row disappears with its draft.
    tx.execute(
        "UPDATE outbox SET state = 'sent', draft_id = NULL, changed_at = ?2, checks = 0,
             next_check_at = ?2, last_error = NULL, error_text = NULL, rejected_json = NULL
         WHERE id = ?1",
        [id, now],
    )?;
    let mut accounts = vec![entry.account_id];
    let draft = entry.draft_id.map(|id| drafts::get(tx, id)).transpose()?;
    let draft = draft.flatten();
    let content = draft.as_ref().map(|draft| &draft.content);
    let names = content.map_or([None; 3], |content| {
        [&content.to_json, &content.cc_json, &content.bcc_json].map(Option::as_deref)
    });
    // Those in Bcc are among them.
    addresses::written_to(tx, entry.account_id, &entry.recipients, &names, now)?;
    if let Some(draft_id) = entry.draft_id {
        if let Some(origin) = draft.and_then(|draft| draft.origin)
            && let Some(message_id) = origin.message_id
        {
            tx.execute(
                "INSERT INTO origin_marks (account_id, message_id, kind)
                 SELECT account_id, id, ?2 FROM messages WHERE id = ?1",
                params![message_id, origin.kind],
            )?;
            // Another account may have received it.
            let account = "SELECT account_id FROM messages WHERE id = ?1";
            accounts.push(tx.query_row(account, [message_id], |row| row.get(0))?);
        }
        accounts.extend(drafts::discard(tx, draft_id)?);
    }
    accounts.sort_unstable();
    accounts.dedup();
    Ok(Some(accounts))
}

/// Sends a message again that has failed, or whose result is unknown, or saves its copy again. This
/// is for the user to decide. Returns its account, or `None` if that is not possible.
///
/// A message whose time has not come still waits for it. Otherwise this is a new wish, so the old
/// time does not count anymore.
pub fn retry(tx: &Transaction<'_>, id: i64, now: i64) -> Result<Option<i64>> {
    let Some(entry) = get(tx, id)? else {
        return Ok(None);
    };
    let state = match entry.state {
        State::Failed | State::Unknown | State::Queued => State::Queued,
        State::Uncopied => State::Sent,
        State::Sending | State::Sent => return Ok(None),
    };
    tx.execute(
        "UPDATE outbox SET state = ?2, changed_at = ?3, attempts = 0, next_attempt_at = NULL,
             checks = 0, next_check_at = ?3, last_error = NULL, error_text = NULL,
             rejected_json = NULL,
             -- After an attempt that may have arrived, there is no other time than now.
             send_at = CASE WHEN send_at > ?3 AND may_have_arrived = 0 THEN send_at END
         WHERE id = ?1",
        params![id, state, now],
    )?;
    Ok(Some(entry.account_id))
}

/// Changes when a message is sent: at `send_at`, or as soon as possible. This is possible while it
/// waits, and after it has certainly failed. Returns its account, or `None` otherwise.
pub fn schedule(
    tx: &Transaction<'_>,
    id: i64,
    send_at: Option<i64>,
    now: i64,
) -> Result<Option<i64>> {
    let entry = get(tx, id)?.filter(|entry| {
        matches!(entry.state, State::Queued | State::Failed) && !entry.may_have_arrived
    });
    let Some(entry) = entry else {
        return Ok(None);
    };
    tx.execute(
        "UPDATE outbox SET state = 'queued', changed_at = ?3, send_at = ?2, needs_date = 1,
             attempts = 0, next_attempt_at = NULL, last_error = NULL, error_text = NULL,
             rejected_json = NULL
         WHERE id = ?1",
        params![id, send_at, now],
    )?;
    Ok(Some(entry.account_id))
}

/// Takes a message out of the outbox, so that its draft can be changed again. Returns the message
/// that shows the draft, or `None` if it is just being sent, or was.
///
/// If somebody may have got it already, the draft becomes another message with `new_message_id`.
/// Otherwise mail programs would take it for the same one, and hide it.
pub fn take_back(tx: &Transaction<'_>, id: i64, new_message_id: &str) -> Result<Option<i64>> {
    let Some(entry) = get(tx, id)? else {
        return Ok(None);
    };
    let Some(draft_id) = entry.draft_id else {
        return Ok(None);
    };
    if entry.state == State::Sending {
        return Ok(None);
    }
    if entry.may_have_arrived {
        tx.execute(
            "UPDATE drafts SET message_id_header = ?2 WHERE id = ?1",
            params![draft_id, new_message_id],
        )?;
        tx.execute(
            "UPDATE messages SET message_id_header = ?2
             WHERE id = (SELECT message_id FROM drafts WHERE id = ?1)",
            params![draft_id, new_message_id],
        )?;
        // The copy on the server has the old one.
        tx.execute(
            "UPDATE drafts SET version = version + 1, changed_at = updated_at WHERE id = ?1",
            [draft_id],
        )?;
    }
    tx.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
    let message_id = drafts::get(tx, draft_id)?.and_then(|draft| draft.message_id);
    if let Some(message_id) = message_id {
        threads::assign(tx, message_id)?;
    }
    Ok(message_id)
}

/// Forgets a message that was sent but has no copy. Returns whether there was one.
pub fn dismiss(tx: &Transaction<'_>, id: i64) -> Result<bool> {
    let delete = "DELETE FROM outbox WHERE id = ?1 AND state = 'uncopied'";
    Ok(tx.execute(delete, [id])? > 0)
}

/// Forgets a message that was sent, because nothing is left to do.
pub fn finish(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM outbox WHERE id = ?1 AND state = 'sent'", [id])?;
    Ok(())
}

/// Records that the copy of a message that was sent cannot be saved.
pub fn give_up_copy(tx: &Transaction<'_>, id: i64, reason: &Reason, now: i64) -> Result<()> {
    let updated = tx.execute(
        "UPDATE outbox SET state = 'uncopied', changed_at = ?2 WHERE id = ?1 AND state = 'sent'",
        [id, now],
    )?;
    if updated > 0 {
        set_reason(tx, id, reason)?;
    }
    Ok(())
}

/// The messages to search for: those that were sent, for their copy, and those of which an attempt
/// may have arrived, also while the next one waits or after it has failed.
const IS_SOUGHT: &str = "(state IN ('sent', 'unknown')
    OR (may_have_arrived = 1 AND state IN ('queued', 'failed')))";

/// Finds the message that should be searched for on the server next.
pub fn next_check(tx: &Transaction<'_>, account_id: i64, now: i64, max_pause: i64) -> Result<Next> {
    let row = tx
        .prepare_cached(&format!(
            "SELECT * FROM outbox WHERE account_id = ?1 AND {IS_SOUGHT}
             ORDER BY ifnull(next_check_at, 0), id LIMIT 1"
        ))?
        .query_row([account_id], |row| {
            let time: Option<i64> = row.get("next_check_at")?;
            Ok((Entry::from_row(row)?, time))
        })
        .optional()?;
    Ok(match row {
        None => Next::Nothing,
        Some((_, Some(time))) if time > now && time - now <= max_pause => Next::Later(time),
        Some((entry, _)) => Next::Now(Box::new(entry)),
    })
}

/// Records that a message is searched for. The next time is not before `next_check_at`.
pub fn begin_check(tx: &Transaction<'_>, id: i64, next_check_at: i64) -> Result<()> {
    let update = "UPDATE outbox SET checks = checks + 1, next_check_at = ?2 WHERE id = ?1";
    tx.execute(update, [id, next_check_at])?;
    Ok(())
}

/// Folders where a message shows that it was sent: those for sent messages, whether the server or
/// the user says so, and all mail at Gmail. `f` is the folder.
const SENT: &str = "(f.role = 'sent' OR f.found_role = 'sent' OR (f.role = 'all' AND EXISTS (
    SELECT 1 FROM accounts WHERE id = f.account_id AND provider = 'gmail')))";

/// The folders to search. The inbox gets messages that the user sends to themselves, which proves
/// that a message was sent, but is no copy.
pub fn places(tx: &Transaction<'_>, account_id: i64, with_inbox: bool) -> Result<Vec<Folder>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT * FROM folders f WHERE account_id = ?1 AND selectable = 1
             AND ({SENT} OR (?2 AND f.role = 'inbox'))
             AND remote_name NOT LIKE '%' || char(10) || '%'
         -- What the user looks at comes first, because the search ends where the message is found.
         ORDER BY f.role = 'all', id"
    ))?;
    let folders = statement.query_map(params![account_id, with_inbox], Folder::from_row)?;
    Ok(folders.collect::<rusqlite::Result<_>>()?)
}

/// Whether the server has shown the message in one of the [`places`].
pub fn is_there(tx: &Transaction<'_>, id: i64, with_inbox: bool) -> Result<bool> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT 1 FROM outbox_sightings s
         JOIN placements p ON p.message_id = s.message_id JOIN folders f ON f.id = p.folder_id
         WHERE s.outbox_id = ?1 AND p.uid > 0 AND p.draft = 0 AND ({SENT} OR (?2 AND f.role = 'inbox'))"
    ))?;
    Ok(statement.exists(params![id, with_inbox])?)
}

/// Looks at a message that sync has found.
pub(crate) fn recognize(
    tx: &Transaction<'_>,
    account_id: i64,
    message_id: i64,
    message: &NewMessage,
) -> Result<()> {
    if message.flags.draft || message.draft_revision.is_some() {
        // The draft has the same Message-ID.
        return Ok(());
    }
    let ids = [&message.message_id_header, &message.original_message_id];
    for header in ids.into_iter().flatten() {
        tx.prepare_cached(
            "INSERT OR IGNORE INTO outbox_sightings
             SELECT id, ?3 FROM outbox WHERE account_id = ?1 AND message_id_header = ?2",
        )?
        .execute(params![account_id, header, message_id])?;
    }
    Ok(())
}

/// The folder for copies, which is created if there is none. `None` if that is not possible.
pub fn folder(tx: &Transaction<'_>, account_id: i64, now: i64) -> Result<Option<Folder>> {
    drafts::provide_folder(tx, account_id, FolderRole::Sent, FOLDER_NAME, now)
}

/// Whether the server knows the folder.
pub fn is_ready(tx: &Transaction<'_>, folder_id: i64) -> Result<bool> {
    Ok(!crate::folder_changes::is_new(tx, folder_id)?)
}

/// Whether the provider of an account saves a copy of everything that it sends. Gmail and Outlook
/// do, and GMX does not. For other servers it is unknown.
pub fn saves_itself(tx: &Transaction<'_>, account_id: i64) -> Result<bool> {
    let provider = drafts::provider(tx, account_id)?;
    Ok(matches!(
        provider,
        Some(Provider::Gmail | Provider::Outlook)
    ))
}

/// A message that has to be marked as answered or forwarded in a folder.
#[derive(Clone, Debug)]
pub struct Mark {
    pub id: i64,
    pub kind: drafts::OriginKind,
    pub message_id: i64,
    pub folder: Folder,
    pub uid: u32,
    pub attempts: u32,
}

#[derive(Clone, Debug)]
pub enum NextMark {
    Nothing,
    Later(i64),
    Now(Box<Mark>),
}

/// Finds a message to mark. One that is just being moved has to wait until the server has it in its
/// new folder.
pub fn next_mark(
    tx: &Transaction<'_>,
    account_id: i64,
    now: i64,
    max_pause: i64,
) -> Result<NextMark> {
    let mut statement = tx.prepare_cached(
        "SELECT m.id, m.kind, m.message_id, m.attempts, m.next_attempt_at, p.folder_id, p.uid
         FROM origin_marks m JOIN placements p ON p.message_id = m.message_id
         JOIN folders f ON f.id = p.folder_id
         WHERE m.account_id = ?1 AND p.uid > 0 AND f.uidvalidity IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM departures WHERE message_id = m.message_id)
         ORDER BY m.id, p.id",
    )?;
    let mut rows = statement.query([account_id])?;
    let mut later = None;
    while let Some(row) = rows.next()? {
        let time: Option<i64> = row.get(4)?;
        if let Some(time) = time.filter(|time| *time > now && time - now <= max_pause) {
            later = Some(later.map_or(time, |other: i64| other.min(time)));
            continue;
        }
        let Some(folder) = moves::find_folder(tx, row.get(5)?)? else {
            continue;
        };
        return Ok(NextMark::Now(Box::new(Mark {
            id: row.get(0)?,
            kind: row.get(1)?,
            message_id: row.get(2)?,
            attempts: row.get(3)?,
            uid: row.get(6)?,
            folder,
        })));
    }
    Ok(later.map_or(NextMark::Nothing, NextMark::Later))
}

/// Records an attempt to mark a message. Unless it succeeds, the next one is not before
/// `next_attempt_at`.
pub fn begin_mark(tx: &Transaction<'_>, id: i64, next_attempt_at: i64) -> Result<()> {
    tx.execute(
        "UPDATE origin_marks SET attempts = attempts + 1, next_attempt_at = ?2 WHERE id = ?1",
        [id, next_attempt_at],
    )?;
    Ok(())
}

/// Forgets a mark, because the server has it or does not want it.
pub fn end_mark(tx: &Transaction<'_>, mark: &Mark, is_set: bool) -> Result<()> {
    if is_set && mark.kind == drafts::OriginKind::Answered {
        tx.execute(
            "UPDATE placements SET answered = 1 WHERE folder_id = ?1 AND uid = ?2",
            params![mark.folder.id, mark.uid],
        )?;
    }
    tx.execute("DELETE FROM origin_marks WHERE id = ?1", [mark.id])?;
    Ok(())
}
