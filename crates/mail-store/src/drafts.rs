//! Messages that the user is writing, and their copies on the server (DESIGN.md section 5).
//!
//! What is written is saved here first. A draft also has a row in `messages` and a placement in the
//! folder for drafts, so that everything that shows messages shows it too, and only once.
//!
//! Every upload is a new message on the server, because IMAP cannot change one. It has a revision in
//! a header, which is recorded in `draft_copies` before it is sent. Sync recognizes it by that
//! ([`recognize`]), whether an answer arrived or not. An older copy is only deleted after a later
//! one was found, and no message is ever deleted that is not recorded here.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::{
    Result,
    accounts::Provider,
    folder_changes, folder_roles,
    folders::{Folder, FolderRole},
    messages::NewMessage,
    moves, operations, outbox,
    search::{self, Words},
    text_enum::text_enum,
    threads,
};

/// How long the server may take to show a message that it has accepted, in seconds.
const APPEND_DELAY: i64 = 600;
/// After this many seconds, a copy whose upload failed will not turn up anymore.
const LOST_AGE: i64 = 7 * 24 * 3600;
/// The name of the folder for an account that has none. Every mail program knows it.
const FOLDER_NAME: &str = "Drafts";

text_enum!(FileKind {
    /// The text refers to it.
    Picture = "picture",
    /// The quoted message refers to it.
    QuotedPicture = "quoted_picture",
    Attachment = "attachment",
});

text_enum!(OriginKind {
    Answered = "answered",
    Forwarded = "forwarded",
});

/// The message that a draft answers or forwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub kind: OriginKind,
    /// `None` if it does not exist here anymore.
    pub message_id: Option<i64>,
    pub message_id_header: Option<String>,
}

/// What the user writes. The lists of recipients are not looked at here, because they can contain
/// what is not an address yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub account_id: i64,
    pub subject: String,
    pub to_json: Option<String>,
    pub cc_json: Option<String>,
    pub bcc_json: Option<String>,
    pub body_html: String,
    /// What is said about the message that is quoted, or `None` to leave that message out.
    pub quote_intro: Option<String>,
    /// Attachments that the draft has no longer.
    pub removed_files: Vec<String>,
}

/// How a draft looks in lists, and what finds it.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub from_json: Option<String>,
    pub to_json: Option<String>,
    pub cc_json: Option<String>,
    pub preview: Option<String>,
    pub words: Words,
    /// Nothing is left of it.
    pub is_empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub id: i64,
    /// What shows it in lists, unless nothing was saved yet.
    pub message_id: Option<i64>,
    pub message_id_header: String,
    pub content: Content,
    pub origin: Option<Origin>,
    pub in_reply_to: Option<String>,
    pub references_json: Option<String>,
    pub version: i64,
    pub uploaded_version: i64,
    pub is_open: bool,
    pub is_empty: bool,
    pub is_raw: bool,
    pub is_detached: bool,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub updated_at: i64,
}

impl Draft {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            message_id: row.get("message_id")?,
            message_id_header: row.get("message_id_header")?,
            content: Content {
                account_id: row.get("account_id")?,
                subject: row.get::<_, Option<_>>("subject")?.unwrap_or_default(),
                to_json: row.get("to_json")?,
                cc_json: row.get("cc_json")?,
                bcc_json: row.get("bcc_json")?,
                body_html: row.get::<_, Option<_>>("body_html")?.unwrap_or_default(),
                quote_intro: row.get("quote_intro")?,
                removed_files: Vec::new(),
            },
            origin: match row.get("origin_kind")? {
                Some(kind) => Some(Origin {
                    kind,
                    message_id: row.get("origin_message_id")?,
                    message_id_header: row.get("origin_message_id_header")?,
                }),
                None => None,
            },
            in_reply_to: row.get("in_reply_to")?,
            references_json: row.get("references_json")?,
            version: row.get("version")?,
            uploaded_version: row.get("uploaded_version")?,
            is_open: row.get("is_open")?,
            is_empty: row.get("is_empty")?,
            is_raw: row.get("is_raw")?,
            is_detached: row.get("is_detached")?,
            attempts: row.get("attempts")?,
            last_error: row.get("last_error")?,
            updated_at: row.get("updated_at")?,
        })
    }

    fn is_uploaded(&self) -> bool {
        self.version == self.uploaded_version
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub id: String,
    pub kind: FileKind,
    pub blob_key: String,
    pub filename: Option<String>,
    pub mime_type: String,
    pub size: i64,
}

/// What the user starts to write with, instead of nothing.
#[derive(Clone, Debug, Default)]
pub struct Import {
    pub content: Content,
    pub message_id_header: String,
    /// If only the Message-ID is known, the message is looked up.
    pub origin: Option<Origin>,
    /// The message for [`Content::quote_intro`].
    pub quote_html: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_json: Option<String>,
    pub files: Vec<File>,
    /// In a message from the server, `None` if another program wrote it. Then the message goes to the trash when a later version
    /// replaces it, because that may lack something.
    pub revision: Option<String>,
}

pub fn get(tx: &Transaction<'_>, id: i64) -> Result<Option<Draft>> {
    let draft = tx
        .prepare_cached("SELECT * FROM drafts WHERE id = ?1")?
        .query_row([id], Draft::from_row);
    Ok(draft.optional()?)
}

/// Returns the draft that a message in a list stands for.
pub fn of_message(tx: &Transaction<'_>, message_id: i64) -> Result<Option<Draft>> {
    let draft = tx
        .prepare_cached("SELECT * FROM drafts WHERE message_id = ?1")?
        .query_row([message_id], Draft::from_row);
    Ok(draft.optional()?)
}

pub fn files(tx: &Transaction<'_>, draft_id: i64) -> Result<Vec<File>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM draft_files WHERE draft_id = ?1 ORDER BY rowid")?;
    let files = statement.query_map([draft_id], file_from_row)?;
    Ok(files.collect::<rusqlite::Result<_>>()?)
}

/// The message that a draft quotes, also if that was left out since the window was opened.
pub fn quote_html(tx: &Transaction<'_>, draft_id: i64) -> Result<Option<String>> {
    let query = "SELECT html FROM draft_quotes WHERE draft_id = ?1";
    let html = tx
        .prepare_cached(query)?
        .query_row([draft_id], |row| row.get(0));
    Ok(html.optional()?)
}

/// Everything that a message is made of.
#[derive(Clone, Debug)]
pub struct Whole {
    pub draft: Draft,
    pub files: Vec<File>,
    /// `None` also if it was left out.
    pub quote_html: Option<String>,
}

pub fn whole(tx: &Transaction<'_>, id: i64) -> Result<Option<Whole>> {
    let Some(draft) = get(tx, id)? else {
        return Ok(None);
    };
    let quote_html = match draft.content.quote_intro {
        Some(_) => quote_html(tx, id)?,
        None => None,
    };
    Ok(Some(Whole {
        files: files(tx, id)?,
        draft,
        quote_html,
    }))
}

pub fn file(tx: &Transaction<'_>, id: &str) -> Result<Option<File>> {
    let query = "SELECT * FROM draft_files WHERE id = ?1";
    Ok(tx.query_row(query, [id], file_from_row).optional()?)
}

fn file_from_row(row: &Row<'_>) -> rusqlite::Result<File> {
    Ok(File {
        id: row.get("id")?,
        kind: row.get("kind")?,
        blob_key: row.get("blob_key")?,
        filename: row.get("filename")?,
        mime_type: row.get("mime_type")?,
        size: row.get("size")?,
    })
}

/// Whether a window shows a draft of the account.
pub fn has_open(tx: &Transaction<'_>, account_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM drafts WHERE account_id = ?1 AND is_open = 1";
    Ok(tx.prepare_cached(query)?.exists([account_id])?)
}

/// Whether another program wrote the version that the server has.
pub fn is_foreign(tx: &Transaction<'_>, draft_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM draft_copies WHERE draft_id = ?1 AND revision IS NULL";
    Ok(tx.prepare_cached(query)?.exists([draft_id])?)
}

/// Drafts that are in no folder, because their account has none for them: the IDs of their messages
/// and accounts, and their subjects.
pub fn strays(tx: &Transaction<'_>) -> Result<Vec<(i64, i64, String)>> {
    let mut statement = tx.prepare_cached(
        "SELECT message_id, account_id, ifnull(subject, '') FROM drafts d
         WHERE message_id IS NOT NULL AND is_empty = 0
             AND NOT EXISTS (SELECT 1 FROM placements WHERE message_id = d.message_id)
         ORDER BY updated_at DESC",
    )?;
    let strays = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(strays.collect::<rusqlite::Result<_>>()?)
}

/// Starts a draft for a window. Nothing shows it until it is saved. Returns `None` if the account
/// does not exist.
pub fn create(
    tx: &Transaction<'_>,
    account_id: i64,
    message_id_header: &str,
    now: i64,
) -> Result<Option<i64>> {
    if provider(tx, account_id)?.is_none() {
        return Ok(None);
    }
    let id = tx
        .prepare_cached(
            "INSERT INTO drafts (account_id, message_id_header, is_open, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, ?3)",
        )?
        .insert(params![account_id, message_id_header, now])?;
    Ok(Some(id))
}

/// Starts a draft for a window that answers or forwards a message. Like after [`create`], nothing
/// shows it until it is saved. Returns `None` if the account does not exist.
pub fn answer(tx: &Transaction<'_>, start: &Import, now: i64) -> Result<Option<i64>> {
    let content = &start.content;
    let id = create(tx, content.account_id, &start.message_id_header, now)?;
    if let Some(id) = id {
        tx.execute(
            "UPDATE drafts SET subject = ?2, to_json = ?3, cc_json = ?4, bcc_json = ?5,
                 body_html = ?6, in_reply_to = ?7, references_json = ?8 WHERE id = ?1",
            params![
                id,
                content.subject,
                content.to_json,
                content.cc_json,
                content.bcc_json,
                content.body_html,
                start.in_reply_to,
                start.references_json
            ],
        )?;
        add_parts(tx, id, start)?;
    }
    Ok(id)
}

/// Adds what is not a part of the text to a new draft.
fn add_parts(tx: &Transaction<'_>, id: i64, start: &Import) -> Result<()> {
    if let Some(origin) = &start.origin {
        let message_id = match (origin.message_id, &origin.message_id_header) {
            (Some(message_id), _) => Some(message_id),
            (None, Some(header)) => tx
                .prepare_cached(
                    "SELECT id FROM messages WHERE message_id_header = ?2
                         AND account_id = (SELECT account_id FROM drafts WHERE id = ?1)
                     ORDER BY id LIMIT 1",
                )?
                .query_row(params![id, header], |row| row.get(0))
                .optional()?,
            (None, None) => None,
        };
        tx.execute(
            "UPDATE drafts SET origin_kind = ?2, origin_message_id = ?3,
                 origin_message_id_header = ?4 WHERE id = ?1",
            params![id, origin.kind, message_id, origin.message_id_header],
        )?;
    }
    if let Some(html) = &start.quote_html {
        let add = "INSERT INTO draft_quotes (draft_id, html) VALUES (?1, ?2)";
        tx.execute(add, params![id, html])?;
        let intro = start.content.quote_intro.as_deref().unwrap_or_default();
        let update = "UPDATE drafts SET quote_intro = ?2 WHERE id = ?1";
        tx.execute(update, params![id, intro])?;
    }
    for file in &start.files {
        add_file(tx, id, file)?;
    }
    Ok(())
}

pub(crate) fn provider(tx: &Transaction<'_>, account_id: i64) -> Result<Option<Provider>> {
    let query = "SELECT provider FROM accounts WHERE id = ?1";
    Ok(tx
        .query_row(query, [account_id], |row| row.get(0))
        .optional()?)
}

/// Adds a file to a draft. Returns `false` if there is no such draft.
pub fn add_file(tx: &Transaction<'_>, draft_id: i64, file: &File) -> Result<bool> {
    if get(tx, draft_id)?.is_none() {
        return Ok(false);
    }
    tx.prepare_cached(
        "INSERT INTO draft_files (id, draft_id, kind, blob_key, filename, mime_type, size)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        file.id,
        draft_id,
        file.kind,
        file.blob_key,
        file.filename,
        file.mime_type,
        file.size
    ])?;
    Ok(true)
}

/// Adds an attachment to a draft that a window shows. That is a change of the draft by itself, so
/// that the server gets the file even if nothing is saved after this. Only a draft that was not
/// saved yet, or whose text still has to be cleaned, needs that. Returns `false` if the draft does
/// not exist or is being sent.
pub fn attach(tx: &Transaction<'_>, draft_id: i64, file: &File, now: i64) -> Result<bool> {
    if outbox::is_locked(tx, draft_id)? || !add_file(tx, draft_id, file)? {
        return Ok(false);
    }
    let changed = tx.execute(
        "UPDATE drafts SET version = version + 1, is_empty = 0, updated_at = ?2,
             changed_at = iif(version = uploaded_version OR changed_at = 0, ?2, changed_at),
             attempts = 0, next_attempt_at = NULL, last_error = NULL
         WHERE id = ?1 AND version > 0 AND is_raw = 0",
        [draft_id, now],
    )?;
    if changed > 0 {
        tx.execute(
            "UPDATE messages SET has_attachments = 1
             WHERE id = (SELECT message_id FROM drafts WHERE id = ?1)",
            [draft_id],
        )?;
    }
    Ok(true)
}

/// Which files are in the message that a draft becomes. `f` is the file, `d` its draft, and `q`
/// what that quotes. The others can still come back, by undoing something.
const IS_USED: &str = "(f.kind = 'attachment' OR instr(d.body_html, f.id) > 0
    OR (d.quote_intro IS NOT NULL AND instr(q.html, f.id) > 0))";

/// What a message will consist of, in bytes before they are encoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    /// The text of the user, and the one that is quoted.
    pub text: i64,
    pub files: Vec<i64>,
}

pub fn sizes(tx: &Transaction<'_>, draft_id: i64) -> Result<Sizes> {
    let text = tx
        .prepare_cached(
            "SELECT ifnull(octet_length(d.body_html), 0)
                 + iif(d.quote_intro IS NULL, 0, ifnull(octet_length(q.html), 0))
             FROM drafts d LEFT JOIN draft_quotes q ON q.draft_id = d.id WHERE d.id = ?1",
        )?
        .query_row([draft_id], |row| row.get(0))
        .optional()?;
    let files = tx
        .prepare_cached(&format!(
            "SELECT f.size FROM draft_files f JOIN drafts d ON d.id = f.draft_id
                 LEFT JOIN draft_quotes q ON q.draft_id = d.id
             WHERE d.id = ?1 AND {IS_USED}"
        ))?
        .query_map([draft_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Sizes {
        text: text.unwrap_or_default(),
        files,
    })
}

/// Saves what the user has written. Returns the accounts that have something to send, or `None` if
/// the draft or the account does not exist, or the draft is being sent.
///
/// With another account, the draft moves there. The old account keeps its copy until the new one has
/// the draft, but does not show it anymore.
pub fn save(
    tx: &Transaction<'_>,
    id: i64,
    content: &Content,
    summary: &Summary,
    now: i64,
) -> Result<Option<Vec<i64>>> {
    let Some(old) = get(tx, id)? else {
        return Ok(None);
    };
    if provider(tx, content.account_id)?.is_none() || outbox::is_locked(tx, id)? {
        return Ok(None);
    }
    let mut accounts = vec![content.account_id];
    if old.content.account_id != content.account_id {
        accounts.push(old.content.account_id);
        if let Some(message_id) = old.message_id {
            leave_lists(tx, message_id)?;
        }
        tx.execute(
            "UPDATE drafts SET account_id = ?2, message_id = NULL, uploaded_version = 0,
                 is_detached = 0, changed_at = ?3 WHERE id = ?1",
            params![id, content.account_id, now],
        )?;
    }
    for file in &content.removed_files {
        let remove = "DELETE FROM draft_files WHERE id = ?1 AND draft_id = ?2 AND kind = ?3";
        tx.prepare_cached(remove)?
            .execute(params![file, id, FileKind::Attachment])?;
    }
    tx.prepare_cached(
        "UPDATE drafts SET subject = ?2, to_json = ?3, cc_json = ?4, bcc_json = ?5, body_html = ?6,
             quote_intro = ?9,
             is_empty = ?7 AND NOT EXISTS (
                 SELECT 1 FROM draft_files WHERE draft_id = ?1 AND kind = 'attachment'),
             is_raw = 0, version = version + 1, updated_at = ?8,
             changed_at = iif(version = uploaded_version OR changed_at = 0, ?8, changed_at),
             -- What was refused may be accepted now.
             attempts = 0, next_attempt_at = NULL, last_error = NULL
         WHERE id = ?1",
    )?
    .execute(params![
        id,
        content.subject,
        content.to_json,
        content.cc_json,
        content.bcc_json,
        content.body_html,
        summary.is_empty,
        now,
        content.quote_intro
    ])?;
    let message_id = show(tx, id, summary, now)?;
    let is_placed = tx
        .prepare_cached("SELECT 1 FROM placements WHERE message_id = ?1")?
        .exists([message_id])?;
    if !is_placed {
        settle(tx, id, now)?;
    }
    Ok(Some(accounts))
}

/// Updates the message that shows a draft in lists, and adds it if necessary. Returns its ID.
fn show(tx: &Transaction<'_>, id: i64, summary: &Summary, now: i64) -> Result<i64> {
    let message_id: Option<i64> =
        tx.query_row("SELECT message_id FROM drafts WHERE id = ?1", [id], |row| {
            row.get(0)
        })?;
    let message_id = match message_id {
        Some(message_id) => message_id,
        None => {
            tx.execute(
                "INSERT INTO messages (account_id, message_id_header, in_reply_to,
                     references_json, received_at, size)
                 SELECT account_id, message_id_header, in_reply_to, references_json, ?2, 0
                 FROM drafts WHERE id = ?1",
                params![id, now],
            )?;
            let message_id = tx.last_insert_rowid();
            threads::assign(tx, message_id)?;
            let link = "UPDATE drafts SET message_id = ?2 WHERE id = ?1";
            tx.execute(link, [id, message_id])?;
            message_id
        }
    };
    // There is nothing to download: until the server has this version, only the draft has it.
    tx.prepare_cached(
        "UPDATE messages SET subject = (SELECT nullif(subject, '') FROM drafts WHERE id = ?2),
             from_json = ?3, to_json = ?4, cc_json = ?5, preview = ?6,
             has_attachments = EXISTS (SELECT 1 FROM draft_files
                 WHERE draft_id = ?2 AND kind = 'attachment'),
             body_state = 'downloaded', blob_key = NULL, blob_size = NULL, blob_used_at = NULL,
             body_indexed = 1
         WHERE id = ?1",
    )?
    .execute(params![
        message_id,
        id,
        summary.from_json,
        summary.to_json,
        summary.cc_json,
        summary.preview,
    ])?;
    search::index(tx, message_id, Some(&summary.words))?;
    Ok(message_id)
}

/// The folder for something, if there is one that messages can be in.
fn folder(tx: &Transaction<'_>, account_id: i64, role: FolderRole) -> Result<Option<Folder>> {
    let folder = tx
        .prepare_cached(
            "SELECT * FROM folders WHERE account_id = ?1 AND role = ?2 AND selectable = 1
             ORDER BY id LIMIT 1",
        )?
        .query_row(params![account_id, role], Folder::from_row)
        .optional()?;
    match folder {
        Some(folder) if !folder_changes::is_deleted(tx, folder.id)? => Ok(Some(folder)),
        _ => Ok(None),
    }
}

/// Like [`folder`], but creates one with this name in an account that has none. If that has failed
/// before, the user has to choose one. At Gmail, the user has hidden it, and another label could not
/// replace it.
pub(crate) fn provide_folder(
    tx: &Transaction<'_>,
    account_id: i64,
    role: FolderRole,
    name: &str,
    now: i64,
) -> Result<Option<Folder>> {
    if let Some(folder) = folder(tx, account_id, role)? {
        return Ok(Some(folder));
    }
    if provider(tx, account_id)? == Some(Provider::Gmail) {
        return Ok(None);
    }
    // The failure itself disappears when the user has seen it.
    let mark = format!("no_{}_folder:{account_id}", role.as_str());
    let has_failed = tx
        .prepare_cached(
            "SELECT 1 FROM operations
             WHERE account_id = ?1 AND kind = 'create_folder' AND state = 'failed'",
        )?
        .exists([account_id])?;
    if has_failed {
        let remember = "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, '')";
        tx.execute(remember, [&mark])?;
    }
    let is_remembered = "SELECT 1 FROM settings WHERE key = ?1";
    if tx.prepare_cached(is_remembered)?.exists([&mark])? {
        return Ok(None);
    }
    // This does nothing before the first sync, when no folder is known.
    if let Ok(id) = folder_changes::create(tx, account_id, None, name, now)? {
        // Until the server lists it, nothing else says what it is for.
        let _ = folder_roles::choose(tx, account_id, role, Some(id))?;
    }
    folder(tx, account_id, role)
}

/// Takes the message of a draft out of all folders. Without the draft, it is deleted later.
fn leave_lists(tx: &Transaction<'_>, message_id: i64) -> Result<()> {
    tx.execute(
        "UPDATE messages SET maybe_orphaned = 1 WHERE id = ?1",
        [message_id],
    )?;
    let delete = "DELETE FROM placements WHERE message_id = ?1";
    tx.prepare_cached(delete)?.execute([message_id])?;
    Ok(())
}

/// Puts the message of a draft into a folder, and nowhere else.
fn place(
    tx: &Transaction<'_>,
    message_id: i64,
    folder_id: i64,
    uid: Option<u32>,
    received_at: i64,
) -> Result<()> {
    let is_flagged: bool = tx
        .prepare_cached("SELECT ifnull(max(flagged), 0) FROM placements WHERE message_id = ?1")?
        .query_row([message_id], |row| row.get(0))?;
    leave_lists(tx, message_id)?;
    tx.prepare_cached("UPDATE messages SET received_at = ?2 WHERE id = ?1")?
        .execute([message_id, received_at])?;
    let thread_id = threads::assign(tx, message_id)?;
    let id = tx
        .prepare_cached(
            "INSERT INTO placements
                 (folder_id, message_id, uid, received_at, seen, flagged, draft, thread_id)
             VALUES (?1, ?2, ifnull(?3, 0), ?4, 1, ?5, 1, ?6)",
        )?
        .insert(params![
            folder_id,
            message_id,
            uid,
            received_at,
            is_flagged,
            thread_id
        ])?;
    if uid.is_none() {
        tx.prepare_cached("UPDATE placements SET uid = -id WHERE id = ?1")?
            .execute([id])?;
    }
    threads::placed(tx, id, thread_id, folder_id, received_at)
}

/// Makes sure that a draft is shown, although the server may not have it anymore. One that is the
/// same as it was on the server disappears together with that, unless a window shows it.
fn settle(tx: &Transaction<'_>, id: i64, now: i64) -> Result<()> {
    let Some(draft) = get(tx, id)?.filter(|draft| draft.version > 0) else {
        return Ok(());
    };
    let is_shown = tx
        .prepare_cached(
            "SELECT 1 FROM placements p WHERE message_id = ?2 AND (uid < 0 OR EXISTS (
                 SELECT 1 FROM draft_copies
                 WHERE draft_id = ?1 AND folder_id = p.folder_id AND uid = p.uid))",
        )?
        .exists(params![id, draft.message_id])?;
    if is_shown {
        return Ok(());
    }
    let may_turn_up = tx
        .prepare_cached(
            "SELECT 1 FROM draft_copies
             WHERE draft_id = ?1 AND account_id = ?2 AND uid IS NULL AND is_lost = 0",
        )?
        .exists([id, draft.content.account_id])?;
    if !may_turn_up && draft.uploaded_version > 0 {
        // One in the outbox is still needed, also after sending it has failed.
        if draft.is_uploaded() && !draft.is_open && outbox::of_draft(tx, id)?.is_none() {
            discard(tx, id)?;
            return Ok(());
        }
        tx.execute("UPDATE drafts SET is_detached = 1 WHERE id = ?1", [id])?;
    }
    let message_id = match draft.message_id {
        Some(message_id) => message_id,
        // This does not happen, but the text matters more than that.
        None => show(tx, id, &Summary::default(), draft.updated_at)?,
    };
    tx.execute(
        "UPDATE messages SET gm_msgid = NULL WHERE id = ?1",
        [message_id],
    )?;
    let account_id = draft.content.account_id;
    match provide_folder(tx, account_id, FolderRole::Drafts, FOLDER_NAME, now)? {
        Some(folder) => place(tx, message_id, folder.id, None, draft.updated_at),
        None => leave_lists(tx, message_id),
    }
}

/// Deletes a draft for good, here and on the server. Returns the accounts that have something to
/// send.
pub fn discard(tx: &Transaction<'_>, id: i64) -> Result<Vec<i64>> {
    let Some(draft) = get(tx, id)? else {
        return Ok(Vec::new());
    };
    let accounts = tx
        .prepare_cached("SELECT DISTINCT account_id FROM draft_copies WHERE draft_id = ?1")?
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let give_up = "UPDATE draft_copies SET draft_id = NULL WHERE draft_id = ?1";
    tx.execute(give_up, [id])?;
    if let Some(message_id) = draft.message_id {
        leave_lists(tx, message_id)?;
    }
    tx.execute("DELETE FROM drafts WHERE id = ?1", [id])?;
    Ok(accounts)
}

/// Makes an ordinary message of a draft that the server has.
fn release(tx: &Transaction<'_>, draft: &Draft) -> Result<()> {
    tx.execute(
        "DELETE FROM draft_copies WHERE draft_id = ?1 AND EXISTS (SELECT 1 FROM placements p
             WHERE p.folder_id = draft_copies.folder_id AND p.uid = draft_copies.uid)",
        [draft.id],
    )?;
    let give_up = "UPDATE draft_copies SET draft_id = NULL WHERE draft_id = ?1";
    tx.execute(give_up, [draft.id])?;
    tx.execute(
        "UPDATE messages SET body_state = 'missing' WHERE id = ?1 AND blob_key IS NULL",
        [draft.message_id],
    )?;
    tx.execute("DELETE FROM drafts WHERE id = ?1", [draft.id])?;
    Ok(())
}

/// Whether a message can be moved or deleted like others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mobility {
    Free,
    /// A window shows it.
    Open(i64),
    /// The server does not have the latest version.
    Unsent(i64),
    /// It is on its way, or may be.
    Sending,
}

pub(crate) fn mobility(tx: &Transaction<'_>, message_id: i64) -> Result<Mobility> {
    let Some(draft) = of_message(tx, message_id)? else {
        return Ok(Mobility::Free);
    };
    if draft.is_open {
        return Ok(Mobility::Open(draft.id));
    }
    if outbox::is_locked(tx, draft.id)? {
        return Ok(Mobility::Sending);
    }
    let is_there = tx
        .prepare_cached("SELECT 1 FROM placements WHERE message_id = ?1 AND uid > 0")?
        .exists([message_id])?;
    Ok(if is_there && draft.is_uploaded() {
        Mobility::Free
    } else {
        Mobility::Unsent(draft.id)
    })
}

/// Call this before a message is moved that is [free](Mobility::Free).
pub(crate) fn let_go(tx: &Transaction<'_>, message_id: i64) -> Result<()> {
    match of_message(tx, message_id)? {
        Some(draft) => release(tx, &draft),
        None => Ok(()),
    }
}

/// Continues to write a draft in a window. If sending it has failed, it leaves the outbox. Returns
/// `false` if it does not exist, or is being sent.
pub fn open(tx: &Transaction<'_>, id: i64) -> Result<bool> {
    if outbox::is_locked(tx, id)? {
        return Ok(false);
    }
    tx.execute("DELETE FROM outbox WHERE draft_id = ?1", [id])?;
    let open = "UPDATE drafts SET is_open = 1 WHERE id = ?1";
    Ok(tx.execute(open, [id])? > 0)
}

/// Call this when the window of a draft is closed. Nothing stays of a draft without content.
/// Returns the accounts that have something to send.
pub fn close(tx: &Transaction<'_>, id: i64) -> Result<Vec<i64>> {
    tx.execute("UPDATE drafts SET is_open = 0 WHERE id = ?1", [id])?;
    let Some(draft) = get(tx, id)? else {
        return Ok(Vec::new());
    };
    if draft.version == 0 || draft.is_empty || (draft.is_uploaded() && draft.is_detached) {
        return discard(tx, id);
    }
    if draft.is_uploaded() && draft.is_raw {
        release(tx, &draft)?;
        return Ok(Vec::new());
    }
    let account_id = draft.content.account_id;
    drop_unused(tx, &draft)?;
    Ok(vec![account_id])
}

/// Deletes the files that a draft does not show anymore. As long as a window shows it, undoing could
/// bring them back.
pub(crate) fn drop_unused(tx: &Transaction<'_>, draft: &Draft) -> Result<()> {
    let id = draft.id;
    tx.execute(
        "DELETE FROM draft_files WHERE draft_id = ?1 AND instr(?2, id) = 0
             AND (kind = ?3 OR (kind = ?4 AND ?5))",
        params![
            id,
            draft.content.body_html,
            FileKind::Picture,
            FileKind::QuotedPicture,
            draft.content.quote_intro.is_none()
        ],
    )?;
    if draft.content.quote_intro.is_none() {
        tx.execute("DELETE FROM draft_quotes WHERE draft_id = ?1", [id])?;
    }
    Ok(())
}

/// Closes the drafts whose windows are gone because the application has ended. Call this at the
/// start.
pub fn close_all(tx: &Transaction<'_>) -> Result<()> {
    let open = tx
        .prepare("SELECT id FROM drafts WHERE is_open = 1")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in open {
        // Nobody has closed it knowing that it is not on the server anymore, and the last words may
        // be missing. So it stays.
        tx.execute(
            "UPDATE drafts SET uploaded_version = 0
             WHERE id = ?1 AND is_detached = 1 AND version = uploaded_version",
            [id],
        )?;
        close(tx, id)?;
    }
    Ok(())
}

/// Where the draft in a message is on the server. `None` if it is not a draft that can be edited:
/// it is in another folder, or it is being moved.
fn place_of(tx: &Transaction<'_>, message_id: i64) -> Result<Option<(i64, u32)>> {
    let place = tx
        .prepare_cached(
            "SELECT folder_id, uid FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = ?1 AND f.role = ?2 AND p.uid > 0
                 AND NOT EXISTS (SELECT 1 FROM departures WHERE message_id = ?1)
             LIMIT 1",
        )?
        .query_row(params![message_id, FolderRole::Drafts], |row| {
            Ok((row.get(0)?, row.get(1)?))
        });
    Ok(place.optional()?)
}

/// Which of these messages are drafts that can be edited.
pub fn editable(tx: &Transaction<'_>, messages: &[i64]) -> Result<BTreeSet<i64>> {
    let mut editable = BTreeSet::new();
    for &id in messages {
        if of_message(tx, id)?.is_some() || is_importable(tx, id)? {
            editable.insert(id);
        }
    }
    Ok(editable)
}

/// Whether [`import`] would take the message.
pub fn is_importable(tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
    Ok(place_of(tx, message_id)?.is_some())
}

/// Makes a draft of a message in the folder for drafts, for a window. Returns its ID, or `None` if
/// that is not possible.
pub fn import(
    tx: &Transaction<'_>,
    message_id: i64,
    import: &Import,
    now: i64,
) -> Result<Option<i64>> {
    let Some((folder_id, uid)) = place_of(tx, message_id)? else {
        return Ok(None);
    };
    let content = &import.content;
    let id = tx
        .prepare_cached(
            "INSERT INTO drafts (account_id, message_id, message_id_header, subject, to_json,
                 cc_json, bcc_json, body_html, in_reply_to, references_json, version,
                 uploaded_version, is_open, is_raw, created_at, updated_at)
             SELECT account_id, id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, 1, 1, 1, ?10, ?10
             FROM messages WHERE id = ?1",
        )?
        .insert(params![
            message_id,
            import.message_id_header,
            content.subject,
            content.to_json,
            content.cc_json,
            content.bcc_json,
            content.body_html,
            import.in_reply_to,
            import.references_json,
            now
        ])?;
    add_parts(tx, id, import)?;
    tx.execute(
        "INSERT INTO draft_copies
             (draft_id, account_id, folder_id, revision, version, uid, gm_msgid, created_at)
         SELECT ?1, account_id, ?3, iif(EXISTS (SELECT 1 FROM draft_copies WHERE revision = ?4),
                 NULL, ?4), 1, ?5, gm_msgid, ?6
         FROM messages WHERE id = ?2",
        params![id, message_id, folder_id, import.revision, uid, now],
    )?;
    Ok(Some(id))
}

/// Which copies are not shown, because the draft is newer or gone. `c` is the copy.
pub(crate) const IS_HIDDEN: &str = "c.uid IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM placements p WHERE p.folder_id = c.folder_id AND p.uid = c.uid)";

/// Looks at a message that sync has found in a folder. Returns whether it is a copy of a draft and
/// nothing else has to be done.
pub(crate) fn recognize(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: i64,
    message: &NewMessage,
) -> Result<bool> {
    let is_hidden = tx
        .prepare_cached(&format!(
            "SELECT 1 FROM draft_copies c
             WHERE account_id = ?1 AND ((folder_id = ?2 AND uid = ?3) OR gm_msgid = ?4)
                 AND {IS_HIDDEN}"
        ))?
        .exists(params![
            account_id,
            folder_id,
            message.uid,
            message.gm_msgid.map(u64::cast_signed)
        ])?;
    if is_hidden {
        return Ok(true);
    }
    let copy: Option<(i64, Option<i64>, i64, i64)> = tx
        .prepare_cached(
            "SELECT id, draft_id, folder_id, version FROM draft_copies
             WHERE account_id = ?1 AND uid IS NULL
                 AND (revision = ?2 OR (folder_id = ?3 AND expected_uid = ?4))
             ORDER BY id LIMIT 1",
        )?
        .query_row(
            params![account_id, message.draft_revision, folder_id, message.uid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((copy_id, draft_id, expected_folder, version)) = copy else {
        return Ok(false);
    };
    if expected_folder != folder_id {
        // At Gmail, all mail has it as well, which is found again when the number of messages there
        // is compared.
        return Ok(message.gm_msgid.is_some());
    }
    let gm_msgid = message.gm_msgid.map(u64::cast_signed);
    tx.prepare_cached("UPDATE draft_copies SET uid = ?2, gm_msgid = ?3 WHERE id = ?1")?
        .execute(params![copy_id, message.uid, gm_msgid])?;
    let Some(draft) = draft_id.map(|id| get(tx, id)).transpose()?.flatten() else {
        return Ok(true);
    };
    let is_outdated = tx
        .prepare_cached(
            "SELECT 1 FROM draft_copies WHERE draft_id = ?1 AND id > ?2 AND uid IS NOT NULL",
        )?
        .exists([draft.id, copy_id])?;
    let Some(message_id) = draft.message_id else {
        return Ok(true);
    };
    if is_outdated || draft.content.account_id != account_id {
        return Ok(true);
    }

    tx.prepare_cached("DELETE FROM messages WHERE account_id = ?1 AND gm_msgid = ?2 AND id <> ?3")?
        .execute(params![account_id, gm_msgid, message_id])?;
    tx.prepare_cached("UPDATE messages SET gm_msgid = ?2, size = ?3 WHERE id = ?1")?
        .execute(params![message_id, gm_msgid, message.size])?;
    place(
        tx,
        message_id,
        folder_id,
        Some(message.uid),
        message.received_at,
    )?;
    tx.prepare_cached(
        "UPDATE placements SET seen = ?2, flagged = ?3, answered = ?4, draft = ?5
         WHERE message_id = ?1",
    )?
    .execute(params![
        message_id,
        message.flags.seen,
        message.flags.flagged,
        message.flags.answered,
        message.flags.draft
    ])?;
    operations::apply_to_new(tx, message_id)?;
    tx.prepare_cached(
        "UPDATE drafts SET uploaded_version = ?2, is_detached = 0, attempts = 0,
             next_attempt_at = NULL, last_error = NULL,
             changed_at = iif(version = ?2, changed_at, updated_at)
         WHERE id = ?1",
    )?
    .execute([draft.id, version])?;
    Ok(true)
}

/// Records that the server does not have a message in a folder anymore.
pub(crate) fn is_gone(tx: &Transaction<'_>, folder_id: i64, uid: u32) -> Result<()> {
    let draft_id: Option<Option<i64>> = tx
        .prepare_cached("SELECT draft_id FROM draft_copies WHERE folder_id = ?1 AND uid = ?2")?
        .query_row(params![folder_id, uid], |row| row.get(0))
        .optional()?;
    let Some(draft_id) = draft_id else {
        return Ok(());
    };
    tx.prepare_cached("DELETE FROM draft_copies WHERE folder_id = ?1 AND uid = ?2")?
        .execute(params![folder_id, uid])?;
    match draft_id {
        // The time is only used if a folder has to be created.
        Some(id) => settle(tx, id, 0),
        None => Ok(()),
    }
}

/// Records that sync has looked at a folder, so that copies which it did not find are probably not
/// there. Call this in the transaction after that.
pub fn sought(tx: &Transaction<'_>, folder_id: i64, now: i64) -> Result<()> {
    let missing = "folder_id = ?1 AND uid IS NULL AND is_lost = 0
        AND (appended_at IS NULL OR abs(?2 - appended_at) > ?3)";
    tx.execute(
        &format!(
            "UPDATE drafts SET uploaded_version = 0 WHERE uploaded_version > 0 AND EXISTS (
                 SELECT 1 FROM draft_copies WHERE draft_id = drafts.id
                     AND version = drafts.uploaded_version AND {missing})"
        ),
        params![folder_id, now, APPEND_DELAY],
    )?;
    tx.execute(
        &format!(
            "UPDATE drafts SET last_error = 'draft_not_found' WHERE EXISTS (
                 SELECT 1 FROM draft_copies WHERE draft_id = drafts.id
                     AND version = drafts.version AND appended_at IS NOT NULL AND {missing})"
        ),
        params![folder_id, now, APPEND_DELAY],
    )?;
    tx.execute(
        &format!("UPDATE draft_copies SET is_lost = 1 WHERE {missing}"),
        params![folder_id, now, APPEND_DELAY],
    )?;
    Ok(())
}

/// Whether copies in a folder still have to be [`sought`].
pub fn is_seeking(tx: &Transaction<'_>, folder_id: i64) -> Result<bool> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM draft_copies WHERE folder_id = ?1 AND uid IS NULL AND is_lost = 0",
    )?;
    Ok(statement.exists([folder_id])?)
}

/// When a draft is uploaded, in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// After the last change, while a window shows the draft.
    pub quiet: i64,
    /// After the first change, if the user does not stop writing.
    pub longest: i64,
    /// The longest time that is ever passed as a pause.
    pub max_pause: i64,
    /// Drafts whose files have more bytes than this wait until their window is closed. Every version
    /// is uploaded as a whole, and everything else of the account waits for that.
    pub large: i64,
}

impl Pace {
    /// Whether a draft with these files is only uploaded after its window was closed.
    pub fn is_large(&self, sizes: &Sizes) -> bool {
        sizes.files.iter().sum::<i64>() > self.large
    }
}

/// What to do next about the drafts of an account.
#[derive(Clone, Debug)]
pub enum Next {
    Nothing,
    /// Not before this time, in Unix seconds.
    Later(i64),
    /// Check whether an upload whose answer was lost has arrived in this folder. Call
    /// [`begin_search`] first.
    Seek {
        draft_id: i64,
        folder: Folder,
    },
    /// Call [`begin_upload`] with this folder open.
    Upload {
        draft_id: i64,
        folder: Folder,
        /// How often it was tried without success.
        attempts: u32,
    },
    /// Call [`begin_removal`] with the folder of the copy open.
    Remove {
        copy: Copy,
        folder: Folder,
    },
}

/// A message on the server that is not needed anymore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copy {
    pub id: i64,
    pub uid: u32,
    /// Another program wrote it, so it should be moved to the trash instead.
    pub is_foreign: bool,
    /// The trash has it already.
    pub is_copied: bool,
    /// How often it was tried without success.
    pub attempts: u32,
}

/// Whether there is anything about drafts of the account that [`next`] should look at.
pub fn is_waiting(tx: &Transaction<'_>, account_id: i64) -> Result<bool> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM drafts WHERE account_id = ?1
         UNION ALL SELECT 1 FROM draft_copies WHERE account_id = ?1",
    )?;
    Ok(statement.exists([account_id])?)
}

/// How many drafts each account has that no window shows, and whose latest version the server does not
/// have yet. Those that it has refused are left out.
pub fn waiting_for_upload(tx: &Transaction<'_>) -> Result<Vec<(i64, u32)>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT account_id, count(*) FROM drafts
         WHERE version > uploaded_version AND is_open = 0 AND is_empty = 0 AND last_error IS NULL
             AND NOT {}
         GROUP BY account_id",
        outbox::IS_LOCKED
    ))?;
    let counts = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(counts.collect::<rusqlite::Result<_>>()?)
}

pub fn next(tx: &Transaction<'_>, account_id: i64, now: i64, pace: Pace) -> Result<Next> {
    let forget = "DELETE FROM draft_copies WHERE account_id = ?1 AND uid IS NULL
        AND is_lost = 1 AND created_at < ?2";
    tx.prepare_cached(forget)?
        .execute([account_id, now - LOST_AGE])?;
    let ids = tx
        .prepare_cached("SELECT id FROM drafts WHERE account_id = ?1 AND version > 0 ORDER BY id")?
        .query_map([account_id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    for id in ids {
        settle(tx, id, now)?;
    }

    let mut later: Option<i64> = None;
    // Returns whether it is time. If something should wait longer than possible, the clock was set
    // back.
    let mut is_due = |time: i64, longest: i64| {
        let is_due = time <= now || time - now > longest;
        if !is_due {
            later = Some(later.map_or(time, |other| other.min(time)));
        }
        is_due
    };
    let waiting = tx
        .prepare_cached(&format!(
            "SELECT id, is_open, updated_at, changed_at, next_attempt_at,
                 (SELECT folder_id FROM draft_copies WHERE draft_id = drafts.id
                     AND account_id = ?1 AND uid IS NULL AND is_lost = 0 LIMIT 1), attempts
             FROM drafts WHERE account_id = ?1 AND version > uploaded_version AND is_empty = 0
                 -- The server has this version but does not show it in a way that is recognized.
                 -- Sending it again could go on forever.
                 AND NOT EXISTS (SELECT 1 FROM draft_copies WHERE draft_id = drafts.id
                     AND version = drafts.version AND is_lost = 1 AND appended_at IS NOT NULL)
                 AND NOT {}
             ORDER BY id",
            outbox::IS_LOCKED
        ))?
        .query_map([account_id], |row| {
            let id: i64 = row.get(0)?;
            let is_open: bool = row.get(1)?;
            let (updated_at, changed_at): (i64, i64) = (row.get(2)?, row.get(3)?);
            let pause: Option<i64> = row.get(4)?;
            let sought: Option<i64> = row.get(5)?;
            let calm = (updated_at + pace.quiet).min(changed_at + pace.longest);
            let calm = is_open.then_some(calm);
            Ok((id, calm, pause, sought, row.get::<_, u32>(6)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (draft_id, calm, pause, sought, attempts) in waiting {
        if !is_due(pause.unwrap_or(0), pace.max_pause) {
            continue;
        }
        let sought = sought.map(|id| moves::find_folder(tx, id)).transpose()?;
        if let Some(folder) = sought.flatten().filter(|folder| folder.selectable) {
            return Ok(Next::Seek { draft_id, folder });
        }
        if let Some(calm) = calm {
            if !is_due(calm, pace.quiet.max(pace.longest)) {
                continue;
            }
            if pace.is_large(&sizes(tx, draft_id)?) {
                // Closing the window says when to look again.
                continue;
            }
        }
        if let Some(folder) = folder(tx, account_id, FolderRole::Drafts)?
            && !folder_changes::is_new(tx, folder.id)?
        {
            return Ok(Next::Upload {
                draft_id,
                folder,
                attempts,
            });
        }
    }

    let copies = tx
        .prepare_cached(&format!(
            "SELECT id, uid, revision IS NULL, attempts, folder_id, next_attempt_at, is_copied
             FROM draft_copies c WHERE account_id = ?1 AND {IS_HIDDEN} AND (
                 draft_id IS NULL OR EXISTS (SELECT 1 FROM draft_copies newer
                     WHERE newer.draft_id = c.draft_id AND newer.id > c.id
                         AND newer.uid IS NOT NULL))
             ORDER BY id"
        ))?
        .query_map([account_id], |row| {
            let copy = Copy {
                id: row.get(0)?,
                uid: row.get(1)?,
                is_foreign: row.get(2)?,
                attempts: row.get(3)?,
                is_copied: row.get(6)?,
            };
            Ok((copy, row.get(4)?, row.get::<_, Option<i64>>(5)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (copy, folder_id, pause) in copies {
        if !is_due(pause.unwrap_or(0), pace.max_pause) {
            continue;
        }
        let folder = moves::find_folder(tx, folder_id)?;
        if let Some(folder) = folder.filter(|f| f.selectable && f.uid_validity.is_some()) {
            return Ok(Next::Remove { copy, folder });
        }
    }
    Ok(later.map_or(Next::Nothing, Next::Later))
}

/// The accounts that have an old copy of a draft that has moved to another account and arrived
/// there.
pub fn left_behind(tx: &Transaction<'_>) -> Result<Vec<i64>> {
    let mut statement = tx.prepare_cached(
        "SELECT DISTINCT c.account_id FROM draft_copies c JOIN draft_copies newer
             ON newer.draft_id = c.draft_id AND newer.id > c.id AND newer.account_id <> c.account_id
         WHERE c.uid IS NOT NULL AND newer.uid IS NOT NULL",
    )?;
    let accounts = statement.query_map([], |row| row.get(0))?;
    Ok(accounts.collect::<rusqlite::Result<_>>()?)
}

/// Records an attempt to find a copy. Unless it is found, the next one is not before
/// `next_attempt_at`.
pub fn begin_search(tx: &Transaction<'_>, draft_id: i64, next_attempt_at: i64) -> Result<()> {
    let update = "UPDATE drafts SET next_attempt_at = ?2 WHERE id = ?1";
    tx.execute(update, [draft_id, next_attempt_at])?;
    Ok(())
}

/// Records that the latest version is about to be sent with a revision, and returns it. After a
/// failure, the next attempt is not before `next_attempt_at`. Returns `None` if there is nothing to
/// upload anymore.
pub fn begin_upload(
    tx: &Transaction<'_>,
    draft_id: i64,
    folder_id: i64,
    revision: &str,
    now: i64,
    next_attempt_at: i64,
) -> Result<Option<Whole>> {
    let Some(draft) = get(tx, draft_id)?.filter(|draft| !draft.is_uploaded() && !draft.is_empty)
    else {
        return Ok(None);
    };
    if outbox::is_locked(tx, draft_id)? {
        return Ok(None);
    }
    let inserted = tx.execute(
        "INSERT INTO draft_copies (draft_id, account_id, folder_id, revision, version, created_at)
         SELECT ?1, account_id, id, ?3, ?4, ?5 FROM folders WHERE id = ?2 AND account_id = ?6",
        params![
            draft_id,
            folder_id,
            revision,
            draft.version,
            now,
            draft.content.account_id
        ],
    )?;
    if inserted == 0 {
        return Ok(None);
    }
    tx.execute(
        "UPDATE drafts SET attempts = attempts + 1, next_attempt_at = ?2 WHERE id = ?1",
        [draft_id, next_attempt_at],
    )?;
    whole(tx, draft_id)
}

/// Records that the server has accepted an upload. Sync has to find it now.
/// `uid` is what it has said about where, unless the folder has another UIDVALIDITY since then.
pub fn appended(tx: &Transaction<'_>, revision: &str, uid: Option<u32>, now: i64) -> Result<()> {
    let update = "UPDATE draft_copies SET appended_at = ?2, expected_uid = ?3 WHERE revision = ?1";
    tx.execute(update, params![revision, now, uid])?;
    // The next change starts to wait anew.
    tx.execute(
        "UPDATE drafts SET next_attempt_at = NULL
         WHERE id = (SELECT draft_id FROM draft_copies WHERE revision = ?1)",
        [revision],
    )?;
    Ok(())
}

/// Records that the server has certainly not taken an upload, and why. The next attempt is not
/// before `next_attempt_at`, or when the draft has changed.
pub fn refused(
    tx: &Transaction<'_>,
    revision: &str,
    error: &str,
    next_attempt_at: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE drafts SET last_error = ?2, next_attempt_at = ?3 WHERE id = (
             SELECT draft_id FROM draft_copies WHERE revision = ?1 AND version = drafts.version)",
        params![revision, error, next_attempt_at],
    )?;
    let forget = "DELETE FROM draft_copies WHERE revision = ?1 AND uid IS NULL";
    tx.execute(forget, [revision])?;
    Ok(())
}

/// Records an attempt to delete a copy. Returns `false` if that is not needed anymore.
pub fn begin_removal(tx: &Transaction<'_>, copy_id: i64, next_attempt_at: i64) -> Result<bool> {
    let updated = tx.execute(
        "UPDATE draft_copies SET attempts = attempts + 1, next_attempt_at = ?2
         WHERE id = ?1 AND uid IS NOT NULL",
        [copy_id, next_attempt_at],
    )?;
    Ok(updated > 0)
}

/// Records that the trash has a copy now, while its folder still has it as well.
pub fn copied(tx: &Transaction<'_>, copy_id: i64) -> Result<()> {
    let update = "UPDATE draft_copies SET is_copied = 1 WHERE id = ?1";
    tx.execute(update, [copy_id])?;
    Ok(())
}

/// Forgets a copy, because the server does not have it in its folder anymore. If the server refuses
/// to delete it, sync shows it as an ordinary message from now on.
pub fn forget_copy(tx: &Transaction<'_>, copy_id: i64) -> Result<()> {
    tx.execute("DELETE FROM draft_copies WHERE id = ?1", [copy_id])?;
    Ok(())
}
