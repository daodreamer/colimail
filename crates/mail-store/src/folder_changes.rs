//! Creating, renaming and deleting folders before the server knows (DESIGN.md section 5).
//!
//! `folders` always describes what the server has, so that everything that talks to it can use the
//! names there. What the user has changed is only in the queue of [`crate::operations`], and
//! [`shown`] combines both. If a change fails, removing it from the queue is enough to undo it.
//!
//! A new folder needs a row at once, because messages can be moved to it. Until the server has the
//! folder, `remote_name` has a [placeholder](PLACEHOLDER) in it, and `display_name` is the name that
//! it will get. [`folders::list`] leaves it out.

use std::{
    collections::{BTreeMap, BTreeSet},
    result,
};

use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::{Value, json};

use crate::{
    Result,
    accounts::Provider,
    folder_roles,
    folders::{self, Folder, FolderRole, NewFolder},
    operations::State,
};

/// Starts the last level of the name of a folder that the server does not have. It cannot be sent,
/// and no server has it in a name.
const PLACEHOLDER: char = '\n';

const CREATE: &str = "create_folder";
const RENAME: &str = "rename_folder";
const DELETE: &str = "delete_folder";

/// What the user has done to a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderChange {
    Create {
        /// The folder that it is in, or `None` at the top.
        parent: Option<i64>,
        name: String,
    },
    Rename {
        /// The new last level of the name.
        name: String,
    },
    Delete {
        /// The user knows that the messages are gone then, because there is no trash.
        for_good: bool,
    },
}

impl FolderChange {
    /// The value of `operations.kind`.
    fn kind(&self) -> &'static str {
        match self {
            Self::Create { .. } => CREATE,
            Self::Rename { .. } => RENAME,
            Self::Delete { .. } => DELETE,
        }
    }

    /// The value of `operations.payload_json`.
    fn payload(&self) -> String {
        let payload = match self {
            Self::Create { parent, name } => json!({ "parent": parent, "name": name }),
            Self::Rename { name } => json!({ "name": name }),
            Self::Delete { for_good } => json!({ "for_good": for_good }),
        };
        payload.to_string()
    }

    /// Reads the kind from this column and the payload from the next one. Returns `None` for changes
    /// of messages.
    fn from_row(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<Self>> {
        let (kind, payload) = (row.get_ref(column)?, row.get_ref(column + 1)?);
        Ok(Self::parse(kind.as_str()?, payload.as_str()?))
    }

    pub(crate) fn parse(kind: &str, payload: &str) -> Option<Self> {
        let payload: Value = serde_json::from_str(payload).ok()?;
        let name = || Some(payload.get("name")?.as_str()?.to_owned());
        match kind {
            CREATE => Some(Self::Create {
                parent: payload.get("parent").and_then(Value::as_i64),
                name: name()?,
            }),
            RENAME => Some(Self::Rename { name: name()? }),
            DELETE => Some(Self::Delete {
                for_good: payload.get("for_good")?.as_bool()?,
            }),
            _ => None,
        }
    }
}

/// Why nothing was changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// It was deleted, here or on the server.
    NotFound,
    /// The user needs the folder as it is, for example the inbox, or something in it.
    Protected,
    /// There already is a folder with this name in the same place.
    Exists,
    InvalidName,
    /// The messages would be gone for good, and the user has not agreed to that.
    NotConfirmed,
}

type Outcome<T> = Result<result::Result<T, Problem>>;

/// Returns early if there is a problem. Nothing was written until then.
macro_rules! check {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(problem) => return Ok(Err(problem)),
        }
    };
}

/// A folder as the user sees it.
#[derive(Clone, Debug)]
pub struct Shown {
    /// What the server has.
    pub folder: Folder,
    /// The levels of the name, with all changes. There can be empty ones.
    pub levels: Vec<String>,
    /// Whether it can be renamed and deleted.
    pub can_change: bool,
    /// Whether folders can be created in it.
    pub can_contain: bool,
}

/// What happens to the messages of a folder that is deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The folder is a label, and the messages are still in the folder with all mail.
    Kept,
    Trash,
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deletion {
    /// How many folders in it are deleted as well.
    pub subfolders: u32,
    pub fate: Fate,
}

/// A change that was undone because the server did not accept it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderFailure {
    pub id: i64,
    pub account_id: i64,
    pub change: FolderChange,
    /// The last level of the name that the folder has now, or would have if it had been created.
    pub name: String,
    pub error: Option<String>,
}

/// A folder that has another name on the server now, in modified UTF-7.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renamed {
    /// `None` if the folder is new.
    pub from: Option<String>,
    pub to: String,
}

/// A folder that somebody else has renamed on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub folder_id: i64,
    /// The new name, as in [`NewFolder`].
    pub remote_name: String,
    pub display_name: String,
}

/// A change that the server does not have yet.
struct Waiting {
    id: i64,
    folder_id: i64,
    change: FolderChange,
    is_unsent: bool,
}

/// The changes of an account that wait, the oldest first.
fn waiting(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Waiting>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, folder_id, kind, payload_json, state FROM operations
         WHERE account_id = ?1 AND state <> ?2 AND folder_id IS NOT NULL ORDER BY id",
    )?;
    let mut rows = statement.query(params![account_id, State::Failed])?;
    let mut waiting = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(change) = FolderChange::from_row(row, 2)? {
            waiting.push(Waiting {
                id: row.get(0)?,
                folder_id: row.get(1)?,
                change,
                is_unsent: row.get::<_, State>(4)? == State::Queued,
            });
        }
    }
    Ok(waiting)
}

fn all(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Folder>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM folders WHERE account_id = ?1 ORDER BY id")?;
    let folders = statement.query_map([account_id], Folder::from_row)?;
    Ok(folders.collect::<rusqlite::Result<_>>()?)
}

/// The names of all folders of an account on the server by their ID, including those that the
/// server does not have yet.
pub fn names(tx: &Transaction<'_>, account_id: i64) -> Result<BTreeMap<i64, String>> {
    let folders = all(tx, account_id)?.into_iter();
    Ok(folders.map(|f| (f.id, f.remote_name)).collect())
}

/// The account of a folder and the folder, unless it is gone.
fn find(tx: &Transaction<'_>, id: i64) -> Result<Option<(i64, Folder)>> {
    let found = tx
        .prepare_cached("SELECT * FROM folders WHERE id = ?1")?
        .query_row([id], |row| {
            Ok((row.get("account_id")?, Folder::from_row(row)?))
        })
        .optional()?;
    Ok(found)
}

fn delimiter(folder: &Folder) -> Option<&str> {
    folder.delimiter.as_deref().filter(|d| !d.is_empty())
}

fn levels<'a>(name: &'a str, folder: &Folder) -> Vec<&'a str> {
    match delimiter(folder) {
        Some(delimiter) => name.split(delimiter).collect(),
        None => vec![name],
    }
}

/// Replaces the last level of a name.
fn with_leaf(name: &str, folder: &Folder, leaf: &str) -> String {
    let start = delimiter(folder)
        .and_then(|delimiter| Some(name.rfind(delimiter)? + delimiter.len()))
        .unwrap_or(0);
    format!("{}{leaf}", &name[..start])
}

fn leaf(folder: &Folder) -> &str {
    levels(&folder.display_name, folder).pop().unwrap_or("")
}

/// Returns the rest of the name if `other` is the folder itself or inside of it.
fn within<'a>(folder: &Folder, other: &'a Folder) -> Option<&'a str> {
    let rest = other.remote_name.strip_prefix(&folder.remote_name)?;
    let is_inside = delimiter(folder).is_some_and(|delimiter| rest.starts_with(delimiter));
    (rest.is_empty() || is_inside).then_some(rest)
}

fn is_placeholder(folder: &Folder) -> bool {
    folder.remote_name.contains(PLACEHOLDER)
}

/// The folders of an account as the user sees them.
pub fn shown(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Shown>> {
    let folders = all(tx, account_id)?;
    let mut names = BTreeMap::new();
    let mut deleted = BTreeSet::new();
    for Waiting {
        folder_id, change, ..
    } in waiting(tx, account_id)?
    {
        match change {
            FolderChange::Create { .. } => {}
            // The latest one counts.
            FolderChange::Rename { name } => drop(names.insert(folder_id, name)),
            FolderChange::Delete { .. } => drop(deleted.insert(folder_id)),
        }
    }
    let renamed: Vec<_> = folders
        .iter()
        .filter_map(|folder| Some((folder, names.get(&folder.id)?)))
        .collect();
    let with_role: Vec<_> = folders.iter().filter(|f| f.role.is_some()).collect();
    let mut shown = Vec::new();
    for folder in &folders {
        if deleted.contains(&folder.id) {
            continue;
        }
        let mut path: Vec<_> = levels(&folder.display_name, folder)
            .into_iter()
            .map(str::to_owned)
            .collect();
        for (above, name) in &renamed {
            if within(above, folder).is_some() {
                let depth = levels(&above.display_name, above).len();
                if let Some(level) = path.get_mut(depth - 1) {
                    level.clone_from(name);
                }
            }
        }
        // Also those further down: renaming would change their names too.
        let is_needed = with_role.iter().any(|f| within(folder, f).is_some());
        let is_open_to_more = match folder.role {
            // Providers keep their own folders in ones that cannot be opened, like `[Gmail]`.
            None => folder.selectable || !is_needed,
            Some(role) => matches!(role, FolderRole::Inbox | FolderRole::Archive),
        };
        shown.push(Shown {
            folder: folder.clone(),
            levels: path,
            can_change: folder.selectable && !is_needed,
            can_contain: is_open_to_more && delimiter(folder).is_some(),
        });
    }
    Ok(shown)
}

/// Returns the name without spaces around it.
fn valid_name<'a>(name: &'a str, delimiter: Option<&str>) -> result::Result<&'a str, Problem> {
    let name = name.trim();
    let is_invalid = name.is_empty()
        // Wildcards have a meaning in the LIST command, and servers treat them differently.
        || name.contains(|c: char| c.is_control() || matches!(c, '*' | '%'))
        || delimiter.is_some_and(|delimiter| name.contains(delimiter));
    if is_invalid {
        Err(Problem::InvalidName)
    } else {
        Ok(name)
    }
}

/// Whether the user sees something with this name in the same place, also if it is only a level in
/// the names of other folders. `except` is the folder that is renamed.
fn is_taken(shown: &[Shown], above: &[String], name: &str, except: Option<&Folder>) -> bool {
    shown.iter().any(|other| {
        let is_same = |level: &String| {
            level == name || (above.is_empty() && is_inbox(level) && is_inbox(name))
        };
        !except.is_some_and(|folder| within(folder, &other.folder).is_some())
            && other.levels.starts_with(above)
            && other.levels.get(above.len()).is_some_and(is_same)
    })
}

/// IMAP does not distinguish the case of this name only.
fn is_inbox(name: &str) -> bool {
    name.eq_ignore_ascii_case("INBOX")
}

/// Some servers only allow folders inside of the inbox. There, all others already are.
fn place_for_new(shown: &[Shown]) -> Option<&Shown> {
    let inbox = shown
        .iter()
        .find(|item| item.folder.role == Some(FolderRole::Inbox))?;
    let mut others = shown
        .iter()
        .filter(|item| item.folder.id != inbox.folder.id);
    let is_inside = |item: &Shown| within(&inbox.folder, &item.folder).is_some();
    let all_inside = others.next().is_some_and(is_inside) && others.all(is_inside);
    all_inside.then_some(inbox)
}

fn queue(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: Option<i64>,
    change: &FolderChange,
    state: State,
    now: i64,
) -> Result<i64> {
    let id = tx
        .prepare_cached(
            "INSERT INTO operations (account_id, folder_id, kind, payload_json, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .insert(params![
            account_id,
            folder_id,
            change.kind(),
            change.payload(),
            state,
            now
        ])?;
    Ok(id)
}

fn update(tx: &Transaction<'_>, id: i64, change: &FolderChange) -> Result<()> {
    let update = "UPDATE operations SET payload_json = ?2 WHERE id = ?1";
    tx.execute(update, params![id, change.payload()])?;
    Ok(())
}

fn finish(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM operations WHERE id = ?1", [id])?;
    Ok(())
}

/// Forgets failures of this kind, because the user tries again.
fn forget_failed(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: Option<i64>,
    change: &FolderChange,
) -> Result<()> {
    // Without a folder, only the same change is meant.
    tx.execute(
        "DELETE FROM operations WHERE account_id = ?1 AND state = ?2 AND kind = ?3
             AND folder_id IS ?4 AND (folder_id IS NOT NULL OR payload_json = ?5)",
        params![
            account_id,
            State::Failed,
            change.kind(),
            folder_id,
            change.payload()
        ],
    )?;
    Ok(())
}

/// Creates a folder in another one, or at the top. Returns its ID.
pub fn create(
    tx: &Transaction<'_>,
    account_id: i64,
    parent: Option<i64>,
    name: &str,
    now: i64,
) -> Outcome<i64> {
    let shown = shown(tx, account_id)?;
    let above = match parent {
        Some(id) => {
            let parent = shown.iter().find(|item| item.folder.id == id);
            let Some(parent) = parent else {
                return Ok(Err(Problem::NotFound));
            };
            if !parent.can_contain {
                return Ok(Err(Problem::Protected));
            }
            Some(parent)
        }
        None => place_for_new(&shown),
    };
    let known = above.or(shown.first());
    let Some(delimiter) = known.map(|item| item.folder.delimiter.clone()) else {
        // Nothing is known about the server, or the account is gone.
        return Ok(Err(Problem::NotFound));
    };
    let separator = delimiter.as_deref().filter(|d| !d.is_empty());
    let name = check!(valid_name(name, separator));
    if is_taken(&shown, above.map_or(&[], |a| &a.levels), name, None) {
        return Ok(Err(Problem::Exists));
    }

    let change = FolderChange::Create {
        parent,
        name: name.to_owned(),
    };
    forget_failed(tx, account_id, None, &change)?;
    let prefix = |name: fn(&Folder) -> &str| match above {
        Some(above) => format!("{}{}", name(&above.folder), separator.unwrap_or("")),
        None => String::new(),
    };
    // IDs only grow, so this is different for every placeholder.
    let number: i64 = tx.query_row("SELECT ifnull(max(id), 0) + 1 FROM folders", [], |row| {
        row.get(0)
    })?;
    let id = tx
        .prepare_cached(
            "INSERT INTO folders (account_id, remote_name, display_name, delimiter)
             VALUES (?1, ?2, ?3, ?4)",
        )?
        .insert(params![
            account_id,
            format!("{}{PLACEHOLDER}{number}", prefix(|f| &f.remote_name)),
            format!("{}{name}", prefix(|f| &f.display_name)),
            delimiter,
        ])?;
    queue(tx, account_id, Some(id), &change, State::Queued, now)?;
    Ok(Ok(id))
}

/// Finds a folder that the user sees and may change.
fn changeable(tx: &Transaction<'_>, id: i64) -> Outcome<(i64, Vec<Shown>, usize)> {
    let Some((account_id, _)) = find(tx, id)? else {
        return Ok(Err(Problem::NotFound));
    };
    let shown = shown(tx, account_id)?;
    Ok(match shown.iter().position(|item| item.folder.id == id) {
        Some(index) if shown[index].can_change => Ok((account_id, shown, index)),
        Some(_) => Err(Problem::Protected),
        None => Err(Problem::NotFound),
    })
}

/// Gives a folder another name in the same place. Returns its account.
pub fn rename(tx: &Transaction<'_>, id: i64, name: &str, now: i64) -> Outcome<i64> {
    let (account_id, shown, index) = check!(changeable(tx, id)?);
    let Shown { folder, levels, .. } = &shown[index];
    let name = check!(valid_name(name, delimiter(folder)));
    let (current, above) = levels.split_last().expect("names have a level");
    if current == name {
        return Ok(Ok(account_id));
    }
    if is_taken(&shown, above, name, Some(folder)) {
        return Ok(Err(Problem::Exists));
    }
    let change = FolderChange::Rename {
        name: name.to_owned(),
    };
    forget_failed(tx, account_id, Some(id), &change)?;

    let new_name = with_leaf(&folder.display_name, folder, name);
    let (mut earlier, others): (Vec<_>, Vec<_>) = waiting(tx, account_id)?
        .into_iter()
        .partition(|waiting| waiting.folder_id == id);
    let will_be_used = others.iter().any(|other| match &other.change {
        FolderChange::Create { name: other, .. } | FolderChange::Rename { name: other } => {
            other == name
        }
        FolderChange::Delete { .. } => false,
    });
    let is_used = all(tx, account_id)?
        .iter()
        .any(|other| other.id != id && !is_placeholder(other) && other.display_name == new_name);
    let is_free = !will_be_used && !is_used;
    let has_earlier = earlier.len() > 1;
    match earlier.pop() {
        // If another folder has the name on the server, now or for a while, the order matters.
        Some(last) if last.is_unsent && is_free => match last.change {
            FolderChange::Create { parent, .. } => {
                let name = name.to_owned();
                update(tx, last.id, &FolderChange::Create { parent, name })?;
                set_name(tx, account_id, folder, &folder.remote_name, &new_name)?;
            }
            // The server still has this name.
            _ if leaf(folder) == name && !has_earlier => finish(tx, last.id)?,
            _ => update(tx, last.id, &change)?,
        },
        _ => drop(queue(
            tx,
            account_id,
            Some(id),
            &change,
            State::Queued,
            now,
        )?),
    }
    Ok(Ok(account_id))
}

/// What [`delete`] would do.
pub fn deletion(tx: &Transaction<'_>, id: i64) -> Outcome<Deletion> {
    let (account_id, shown, index) = check!(changeable(tx, id)?);
    let folder = &shown[index].folder;
    let inside = shown.iter().filter(|item| {
        item.folder.id != id && item.folder.selectable && within(folder, &item.folder).is_some()
    });
    let provider: Provider = tx.query_row(
        "SELECT provider FROM accounts WHERE id = ?1",
        [account_id],
        |row| row.get(0),
    )?;
    let fate = if provider == Provider::Gmail {
        Fate::Kept
    } else if trash(tx, account_id)?.is_some() {
        Fate::Trash
    } else {
        Fate::Gone
    };
    Ok(Ok(Deletion {
        subfolders: u32::try_from(inside.count()).unwrap_or(u32::MAX),
        fate,
    }))
}

/// Where the messages of deleted folders go.
pub fn trash(tx: &Transaction<'_>, account_id: i64) -> Result<Option<Folder>> {
    let mut folders = folders::list(tx, account_id)?.into_iter();
    Ok(folders.find(|folder| folder.role == Some(FolderRole::Trash) && folder.selectable))
}

/// Deletes a folder with all folders in it. Returns its account.
///
/// If the messages would be gone for good, nothing happens unless `for_good` is set, which the user
/// must have confirmed.
pub fn delete(tx: &Transaction<'_>, id: i64, for_good: bool, now: i64) -> Outcome<i64> {
    let deletion = check!(deletion(tx, id)?);
    if deletion.fate == Fate::Gone && !for_good {
        return Ok(Err(Problem::NotConfirmed));
    }
    let (account_id, shown, index) = check!(changeable(tx, id)?);
    let folder = &shown[index].folder;
    let mut concerned: Vec<_> = shown
        .iter()
        .map(|item| &item.folder)
        .filter(|other| within(folder, other).is_some())
        .collect();
    // The innermost first, because servers keep a folder as long as others are in it.
    concerned.sort_by_key(|folder| {
        let depth = levels(&folder.display_name, folder).len();
        (std::cmp::Reverse(depth), folder.id)
    });
    let change = FolderChange::Delete { for_good };
    let waiting = waiting(tx, account_id)?;
    for folder in concerned {
        forget_failed(tx, account_id, Some(folder.id), &change)?;
        // A new name is not taken back, because something else may have got the old one since then.
        let is_unsent = |w: &Waiting| {
            w.folder_id == folder.id
                && w.is_unsent
                && matches!(w.change, FolderChange::Create { .. })
        };
        // Otherwise, nothing has happened that somebody could notice.
        let is_known = !waiting.iter().any(is_unsent);
        if is_known || is_used(tx, folder.id)? {
            queue(tx, account_id, Some(folder.id), &change, State::Queued, now)?;
        } else {
            folders::remove(tx, folder.id)?;
        }
    }
    Ok(Ok(account_id))
}

/// Whether messages were moved to a folder that is new, or out of it again.
fn is_used(tx: &Transaction<'_>, id: i64) -> Result<bool> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM placements WHERE folder_id = ?1
         UNION ALL SELECT 1 FROM departures WHERE folder_id = ?1 LIMIT 1",
    )?;
    Ok(statement.exists([id])?)
}

/// Whether a change of a folder can be sent now, or has to wait for something else.
pub(crate) fn is_ready(
    tx: &Transaction<'_>,
    account_id: i64,
    operation_id: i64,
    folder: &Folder,
    change: &FolderChange,
) -> Result<bool> {
    if is_placeholder(folder) && !matches!(change, FolderChange::Create { .. }) {
        return Ok(false);
    }
    let name = match change {
        FolderChange::Delete { .. } => {
            // Messages that the user has moved out of it, or into it, before that. The server would
            // take them to the trash instead.
            let mut statement = tx.prepare_cached(
                "SELECT 1 FROM departures d JOIN operations o ON o.id = d.operation_id
                 WHERE o.account_id = ?1 AND o.id < ?2
                     AND (d.folder_id = ?3 OR (o.kind = 'move'
                         AND json_extract(o.payload_json, '$.to') = ?3))
                 LIMIT 1",
            )?;
            return Ok(!statement.exists([account_id, operation_id, folder.id])?);
        }
        FolderChange::Create { name, .. } | FolderChange::Rename { name } => name,
    };
    // The folder that it is in has to exist first.
    if with_leaf(&folder.remote_name, folder, "").contains(PLACEHOLDER) {
        return Ok(false);
    }
    let name = with_leaf(&folder.display_name, folder, name);
    let holder = all(tx, account_id)?.into_iter().find(|other| {
        other.id != folder.id && !is_placeholder(other) && other.display_name == name
    });
    // Another folder still has this name, but an earlier change is about to take it away.
    Ok(!holder.is_some_and(|holder| {
        waiting(tx, account_id).is_ok_and(|all| {
            all.iter()
                .any(|w| w.folder_id == holder.id && w.id < operation_id)
        })
    }))
}

/// Whether the server does not have a folder yet.
pub(crate) fn is_new(tx: &Transaction<'_>, id: i64) -> Result<bool> {
    Ok(find(tx, id)?.is_some_and(|(_, folder)| is_placeholder(&folder)))
}

/// Whether the user has deleted a folder that the server still has.
pub(crate) fn is_deleted(tx: &Transaction<'_>, id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM operations WHERE folder_id = ?1 AND kind = ?2 AND state <> ?3";
    let mut statement = tx.prepare_cached(query)?;
    Ok(statement.exists(params![id, DELETE, State::Failed])?)
}

/// Records an attempt. Unless its result is reported, the next one is not before `next_attempt_at`.
/// Returns whether there was one before, or `None` if the change is not needed anymore.
pub fn begin(
    tx: &Transaction<'_>,
    operation_id: i64,
    next_attempt_at: i64,
) -> Result<Option<bool>> {
    let state: Option<State> = tx
        .query_row(
            "SELECT state FROM operations WHERE id = ?1",
            [operation_id],
            |row| row.get(0),
        )
        .optional()?;
    tx.execute(
        "UPDATE operations SET state = ?2, attempts = attempts + 1, next_attempt_at = ?3
         WHERE id = ?1",
        params![operation_id, State::Started, next_attempt_at],
    )?;
    Ok(state.map(|state| state == State::Started))
}

/// Whether a change still has to reach the server.
pub fn is_waiting(tx: &Transaction<'_>, operation_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM operations WHERE id = ?1 AND state <> ?2";
    let mut statement = tx.prepare_cached(query)?;
    Ok(statement.exists(params![operation_id, State::Failed])?)
}

/// The name that the server has to use for a folder. `encode` writes a level like the server.
pub fn server_name(folder: &Folder, name: &str, encode: impl Fn(&str) -> String) -> String {
    with_leaf(&folder.remote_name, folder, &encode(name))
}

/// Records that the server has created or renamed a folder. Returns the new names of all folders
/// that this concerns.
pub fn named(
    tx: &Transaction<'_>,
    operation_id: i64,
    folder_id: i64,
    remote_name: &str,
    name: &str,
) -> Result<Vec<Renamed>> {
    finish(tx, operation_id)?;
    let Some((account_id, folder)) = find(tx, folder_id)? else {
        return Ok(Vec::new());
    };
    let display_name = with_leaf(&folder.display_name, &folder, name);
    set_name(tx, account_id, &folder, remote_name, &display_name)
}

/// Changes the names of a folder and of those in it.
fn set_name(
    tx: &Transaction<'_>,
    account_id: i64,
    folder: &Folder,
    remote_name: &str,
    display_name: &str,
) -> Result<Vec<Renamed>> {
    let folders = all(tx, account_id)?;
    let mut renamed = Vec::new();
    for other in &folders {
        let Some(rest) = within(folder, other) else {
            continue;
        };
        let new = format!("{remote_name}{rest}");
        // It cannot have had the name anymore, or the server would have refused.
        let stale = folders
            .iter()
            .find(|f| f.remote_name == new && within(folder, f).is_none());
        if let Some(stale) = stale {
            folders::remove(tx, stale.id)?;
        }
        let rest = other.display_name.strip_prefix(&folder.display_name);
        tx.prepare_cached("UPDATE folders SET remote_name = ?2, display_name = ?3 WHERE id = ?1")?
            .execute(params![
                other.id,
                new,
                match rest {
                    Some(rest) => format!("{display_name}{rest}"),
                    None => other.display_name.clone(),
                }
            ])?;
        if new != other.remote_name && !new.contains(PLACEHOLDER) {
            renamed.push(Renamed {
                from: (!is_placeholder(other)).then(|| other.remote_name.clone()),
                to: new,
            });
        }
    }
    Ok(renamed)
}

/// Returns the listed folders that are not known, and the known ones that they can be under a new
/// name. A list of names does not tell whether a folder was renamed, so the caller has to compare
/// them, and pass the result to [`listed`].
pub fn strangers(
    tx: &Transaction<'_>,
    account_id: i64,
    found: &[NewFolder],
) -> Result<(Vec<NewFolder>, Vec<Folder>)> {
    let mut known = folders::list(tx, account_id)?;
    let is_new = |folder: &&NewFolder| {
        folder.selectable && known.iter().all(|k| k.remote_name != folder.remote_name)
    };
    let new = found.iter().filter(is_new).cloned().collect();
    // Renaming the inbox only moves its messages.
    known.retain(|folder| folder.uid_validity.is_some() && folder.role != Some(FolderRole::Inbox));
    Ok((new, known))
}

/// Makes `folders` contain exactly what the server has listed. If `is_complete` is not set, nothing
/// is removed. `encode` is as in [`server_name`].
///
/// `moved` are known folders that have another name in the list. They stay the same folders, so
/// that nothing is lost that waits for them. The folders in them do not have to be mentioned.
///
/// Waiting changes that the server has already made are recognized and finished. Returns the new
/// names that this concerns.
pub fn listed(
    tx: &Transaction<'_>,
    account_id: i64,
    found: &[NewFolder],
    is_complete: bool,
    moved: &[Moved],
    encode: impl Fn(&str) -> String,
) -> Result<Vec<Renamed>> {
    let names = found
        .iter()
        .map(|folder| (folder.remote_name.as_str(), folder.selectable))
        .collect();
    let mut renamed = Vec::new();
    if is_complete {
        let moved = with_parents(tx, account_id, &names, moved)?;
        // If an answer was lost, it was the user who has renamed the folder.
        renamed = recognize(tx, account_id, &names, &moved, &encode)?;
        for moved in &moved {
            follow(tx, account_id, &names, moved)?;
        }
        if !moved.is_empty() {
            renamed.extend(recognize(tx, account_id, &names, &moved, &encode)?);
        }
    }
    for folder in found {
        folders::store(tx, account_id, folder)?;
    }
    for folder in folders::list(tx, account_id)? {
        if is_complete && !names.contains_key(folder.remote_name.as_str()) {
            folders::remove(tx, folder.id)?;
        } else if !folder.selectable && folder.uid_validity.is_some() {
            // A deleted folder stays like this while there are others in it.
            folders::reset(tx, folder.id)?;
        }
        if !folder.selectable {
            // The same if the user has deleted it.
            tx.execute(
                "DELETE FROM operations WHERE folder_id = ?1 AND kind = ?2 AND state = ?3",
                params![folder.id, DELETE, State::Started],
            )?;
        }
    }
    folder_roles::apply(tx, account_id)?;
    Ok(renamed)
}

/// Adds the folders that contain the moved ones and must have been renamed themselves: they are gone,
/// and the same is now in a folder that was not there before. The outermost come first.
///
/// This matters for folders that cannot be compared, because they cannot be opened or were not yet.
fn with_parents(
    tx: &Transaction<'_>,
    account_id: i64,
    names: &BTreeMap<&str, bool>,
    moved: &[Moved],
) -> Result<Vec<Moved>> {
    let folders = all(tx, account_id)?;
    let known = |name: &str| folders.iter().find(|folder| folder.remote_name == name);
    let mut result: Vec<(usize, Moved)> = Vec::new();
    for moved in moved {
        let Some(folder) = folders.iter().find(|folder| folder.id == moved.folder_id) else {
            continue;
        };
        let mut old = levels(&folder.remote_name, folder);
        let mut new = levels(&moved.remote_name, folder);
        let mut display = levels(&moved.display_name, folder);
        result.push((old.len(), moved.clone()));
        while old.pop() == new.pop() && !old.is_empty() && !new.is_empty() {
            display.pop();
            let delimiter = delimiter(folder).unwrap_or("");
            let (above, remote_name) = (old.join(delimiter), new.join(delimiter));
            if above == remote_name || names.contains_key(above.as_str()) {
                break;
            }
            let Some(above) = known(&above).filter(|_| known(&remote_name).is_none()) else {
                continue;
            };
            if result.iter().any(|(_, other)| other.folder_id == above.id) {
                break;
            }
            let moved = Moved {
                folder_id: above.id,
                remote_name,
                display_name: display.join(delimiter),
            };
            result.push((old.len(), moved));
        }
    }
    result.sort_by_key(|(depth, _)| *depth);
    Ok(result.into_iter().map(|(_, moved)| moved).collect())
}

/// Gives a folder the name that somebody else has chosen, and the same to what is in it.
fn follow(
    tx: &Transaction<'_>,
    account_id: i64,
    names: &BTreeMap<&str, bool>,
    moved: &Moved,
) -> Result<()> {
    let folders = all(tx, account_id)?;
    let Some(folder) = folders.iter().find(|folder| folder.id == moved.folder_id) else {
        return Ok(());
    };
    if folders.iter().any(|f| f.remote_name == moved.remote_name) {
        return Ok(());
    }
    let mut update =
        tx.prepare_cached("UPDATE folders SET remote_name = ?2, display_name = ?3 WHERE id = ?1")?;
    for other in &folders {
        let Some(rest) = within(folder, other) else {
            continue;
        };
        // There can be a new folder with the old name, and with others in it.
        let is_still_there = other.id != folder.id && names.contains_key(&*other.remote_name);
        let new = format!("{}{rest}", moved.remote_name);
        if is_still_there || folders.iter().any(|f| f.remote_name == new) {
            continue;
        }
        let display_name = match other.display_name.strip_prefix(&folder.display_name) {
            Some(rest) => format!("{}{rest}", moved.display_name),
            None => other.display_name.clone(),
        };
        update.execute(params![other.id, new, display_name])?;
    }
    Ok(())
}

/// Finds out which waiting changes the server has already made, because its answer was lost or
/// because somebody else has done the same. `names` are all names that the server has, with whether
/// the folder can be opened. A name of one of the `moved` folders says nothing about others.
fn recognize(
    tx: &Transaction<'_>,
    account_id: i64,
    names: &BTreeMap<&str, bool>,
    moved: &[Moved],
    encode: impl Fn(&str) -> String,
) -> Result<Vec<Renamed>> {
    let mut renamed = Vec::new();
    for Waiting {
        id,
        folder_id,
        change,
        ..
    } in waiting(tx, account_id)?
    {
        let (FolderChange::Create { name, .. } | FolderChange::Rename { name }) = change else {
            continue;
        };
        // Read every time, because the names depend on the changes before.
        let folders = all(tx, account_id)?;
        let Some(folder) = folders.iter().find(|folder| folder.id == folder_id) else {
            continue;
        };
        let target = server_name(folder, &name, &encode);
        let is_other = |moved: &Moved| moved.remote_name == target && moved.folder_id != folder_id;
        let is_done = names.get(target.as_str()) == Some(&true)
            && !moved.iter().any(is_other)
            && !names.contains_key(folder.remote_name.as_str())
            // Otherwise, it is the other folder that has this name.
            && !folders.iter().any(|other| other.remote_name == target);
        if is_done {
            renamed.extend(named(tx, id, folder_id, &target, &name)?);
        }
    }
    Ok(renamed)
}

/// Records that the server has deleted a folder.
pub fn deleted(tx: &Transaction<'_>, folder_id: i64) -> Result<()> {
    folders::remove(tx, folder_id)
}

/// Undoes a change that the server does not accept, and remembers that for the user. Changes that
/// were built on it are undone too. Returns the folders whose messages may have been moved, which
/// will be compared completely.
pub fn fail(tx: &Transaction<'_>, operation_id: i64, error: &str) -> Result<Vec<Folder>> {
    let found = tx
        .query_row(
            "SELECT kind, payload_json, folder_id, created_at FROM operations
             WHERE id = ?1 AND state <> ?2",
            params![operation_id, State::Failed],
            |row| {
                let change = FolderChange::from_row(row, 0)?;
                Ok((change, row.get::<_, Option<i64>>(2)?, row.get(3)?))
            },
        )
        .optional()?;
    let Some((Some(change), Some(folder_id), created_at)) = found else {
        return Ok(Vec::new());
    };
    let Some((account_id, folder)) = find(tx, folder_id)? else {
        return Ok(Vec::new());
    };
    finish(tx, operation_id)?;
    let mut remaining = Some(folder_id);
    let mut distrusted = Vec::new();
    match change {
        FolderChange::Create { .. } => {
            for other in all(tx, account_id)? {
                if within(&folder, &other).is_some() {
                    folders::remove(tx, other.id)?;
                }
            }
            // The user may have chosen it for something already.
            folder_roles::apply(tx, account_id)?;
            remaining = None;
        }
        FolderChange::Rename { .. } => {}
        FolderChange::Delete { .. } => {
            distrusted.push(folder);
            distrusted.extend(trash(tx, account_id)?.filter(|trash| trash.id != folder_id));
            for folder in &mut distrusted {
                let update = "UPDATE folders SET last_reconciled_at = NULL WHERE id = ?1";
                tx.execute(update, [folder.id])?;
                folder.last_reconciled_at = None;
            }
            distrusted.retain(|folder| folder.selectable);
        }
    }
    forget_failed(tx, account_id, remaining, &change)?;
    let id = queue(
        tx,
        account_id,
        remaining,
        &change,
        State::Failed,
        created_at,
    )?;
    crate::operations::set_error(tx, id, error)?;
    Ok(distrusted)
}

/// What was given up, until it is [dismissed](crate::operations::dismiss).
pub fn failures(tx: &Transaction<'_>) -> Result<Vec<FolderFailure>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, account_id, folder_id, kind, payload_json, last_error FROM operations
         WHERE state = ?1 AND kind IN (?2, ?3, ?4) ORDER BY id",
    )?;
    let mut rows = statement.query(params![State::Failed, CREATE, RENAME, DELETE])?;
    let mut failures = Vec::new();
    while let Some(row) = rows.next()? {
        let account_id = row.get(1)?;
        let change = FolderChange::from_row(row, 3)?;
        let Some(change) = change else {
            continue;
        };
        let name = match (&change, row.get::<_, Option<i64>>(2)?) {
            (FolderChange::Create { name, .. }, _) => name.clone(),
            (_, Some(folder_id)) => current_name(tx, account_id, folder_id)?,
            (_, None) => continue,
        };
        failures.push(FolderFailure {
            id: row.get(0)?,
            account_id,
            change,
            name,
            error: row.get(5)?,
        });
    }
    Ok(failures)
}

fn current_name(tx: &Transaction<'_>, account_id: i64, folder_id: i64) -> Result<String> {
    let shown = shown(tx, account_id)?;
    let shown = shown.into_iter().find(|item| item.folder.id == folder_id);
    if let Some(name) = shown.and_then(|mut item| item.levels.pop()) {
        return Ok(name);
    }
    let folder = find(tx, folder_id)?;
    Ok(folder.map_or_else(String::new, |(_, folder)| leaf(&folder).to_owned()))
}

/// Queues a change that failed once more, and forgets the failure. Returns the account that has
/// something to send, or `None` if the failure is not about a folder. If there is a problem, the
/// failure stays.
pub fn retry(
    tx: &Transaction<'_>,
    id: i64,
    now: i64,
) -> Result<Option<result::Result<i64, Problem>>> {
    let found = tx
        .query_row(
            "SELECT account_id, folder_id, kind, payload_json FROM operations
             WHERE id = ?1 AND state = ?2",
            params![id, State::Failed],
            |row| {
                let change = FolderChange::from_row(row, 2)?;
                Ok((row.get(0)?, row.get::<_, Option<i64>>(1)?, change))
            },
        )
        .optional()?;
    let Some((account_id, folder_id, Some(change))) = found else {
        return Ok(None);
    };
    let result = match (change, folder_id) {
        (FolderChange::Create { parent, name }, _) => {
            create(tx, account_id, parent, &name, now)?.map(|_| account_id)
        }
        (FolderChange::Rename { name }, Some(folder_id)) => rename(tx, folder_id, &name, now)?,
        (FolderChange::Delete { for_good }, Some(folder_id)) => {
            delete(tx, folder_id, for_good, now)?
        }
        (_, None) => return Ok(None),
    };
    if result.is_ok() {
        crate::operations::dismiss(tx, id)?;
    }
    Ok(Some(result))
}
