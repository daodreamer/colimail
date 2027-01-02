//! Creating, renaming, moving and deleting folders before the server knows.
//!
//! `folders` always describes what the server has. What the user has changed is only in the queue
//! of [`crate::operations`], and [`shown`] combines both. If a change fails, removing it from the
//! queue is enough to undo it.
//!
//! A new folder needs a row at once, because messages can be moved to it. Until the server has the
//! folder, `remote_name` has a [placeholder](PLACEHOLDER) in it, and `display_name` is the name
//! that it will get. [`folders::list`] leaves it out.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    result,
};

use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::{Map, Value, json};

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

/// Where a folder is after a change of its name. Servers use one command for both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In the folder where it is already.
    Same,
    /// In no other folder.
    Top,
    In(i64),
}

/// What the user has done to a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderChange {
    Create {
        /// The folder that it is in, or `None` at the top.
        parent: Option<i64>,
        name: String,
    },
    /// What is not mentioned stays as it is, also if somebody else has changed it in the meantime.
    Rename {
        place: Place,
        /// The new last level of the name.
        name: Option<String>,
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
            Self::Rename { place, name } => {
                let mut payload = Map::new();
                match place {
                    Place::Same => {}
                    Place::Top => drop(payload.insert("parent".to_owned(), Value::Null)),
                    Place::In(id) => drop(payload.insert("parent".to_owned(), json!(id))),
                }
                if let Some(name) = name {
                    payload.insert("name".to_owned(), json!(name));
                }
                Value::Object(payload)
            }
            Self::Delete { for_good } => json!({ "for_good": for_good }),
        };
        payload.to_string()
    }

    /// Reads the kind from this column and the payload from the next one. Returns `None` for
    /// changes of messages.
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
            RENAME => {
                let place = match payload.get("parent") {
                    None => Place::Same,
                    Some(Value::Null) => Place::Top,
                    Some(id) => Place::In(id.as_i64()?),
                };
                let name = name();
                (place != Place::Same || name.is_some()).then_some(Self::Rename { place, name })
            }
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
    /// Whether it can be renamed, moved and deleted.
    pub can_change: bool,
    /// Whether folders can be created in it and moved there.
    pub can_contain: bool,
    /// The folders that it is in, the closest first.
    above: Vec<i64>,
}

impl Shown {
    /// Whether this is the other folder or inside of it.
    fn is_within(&self, id: i64) -> bool {
        self.folder.id == id || self.above.contains(&id)
    }

    fn leaf(&self) -> &str {
        self.levels.last().map_or("", String::as_str)
    }
}

/// Where a folder can be moved to. It is in none of these already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destinations {
    /// Out of all others, or next to them if the server only allows folders in the inbox.
    pub top: bool,
    /// The inbox if the server only allows folders in there, which makes it the same place as the
    /// top.
    pub top_folder: Option<i64>,
    /// The folders that it can be put into.
    pub folders: Vec<i64>,
}

/// The name that the server has to use for a folder after a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub remote_name: String,
    pub display_name: String,
}

/// A change that is about to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Begun {
    /// It can have changed since it was chosen.
    pub change: FolderChange,
    /// Whether it may have been sent before.
    pub is_repeated: bool,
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
    /// The last level of the name that the folder has, or would have if it had been created.
    pub name: String,
    pub error: Option<String>,
}

/// The new name of a folder on the server, in modified UTF-7.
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

/// Splits a name to display into as many levels as the server has. The server writes a delimiter
/// inside of a level in another way.
fn display_levels<'a>(display_name: &'a str, remote_name: &str, folder: &Folder) -> Vec<&'a str> {
    let count = levels(remote_name, folder).len();
    match delimiter(folder) {
        Some(delimiter) => display_name.splitn(count, delimiter).collect(),
        None => vec![display_name],
    }
}

/// The last level of the name to display.
fn leaf(folder: &Folder) -> &str {
    let levels = display_levels(&folder.display_name, &folder.remote_name, folder);
    levels.last().copied().unwrap_or("")
}

/// The last level of the name on the server.
fn remote_leaf(folder: &Folder) -> &str {
    levels(&folder.remote_name, folder).pop().unwrap_or("")
}

/// What comes before the last level of a name, with the delimiter. A target without a last level.
fn location(folder: &Folder) -> Target {
    let without = |name: &str, leaf: &str| name.strip_suffix(leaf).unwrap_or(name).to_owned();
    Target {
        remote_name: without(&folder.remote_name, remote_leaf(folder)),
        display_name: without(&folder.display_name, leaf(folder)),
    }
}

/// The same for what is in another folder.
fn location_in(folder: &Folder) -> Target {
    let delimiter = delimiter(folder).unwrap_or("");
    Target {
        remote_name: format!("{}{delimiter}", folder.remote_name),
        display_name: format!("{}{delimiter}", folder.display_name),
    }
}

/// The same for what is in the new place of a folder. Returns `None` if that is impossible at the
/// moment: the place is gone, or it is in the folder itself.
fn location_at(folders: &[Folder], folder: &Folder, place: Place) -> Option<Target> {
    Some(match place {
        Place::Same => location(folder),
        Place::Top => Target {
            remote_name: String::new(),
            display_name: String::new(),
        },
        Place::In(id) => {
            let above = folders.iter().find(|above| above.id == id)?;
            if within(folder, above).is_some() {
                return None;
            }
            location_in(above)
        }
    })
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

/// Which folders are in which others, while changes are applied one after the other.
struct Tree(BTreeMap<i64, Node>);

struct Node {
    parent: Option<i64>,
    /// The levels of the name below the parent. More than one if the server does not list what is
    /// in between.
    levels: Vec<String>,
}

impl Tree {
    fn new(folders: &[Folder]) -> Self {
        let by_name: HashMap<_, _> = folders
            .iter()
            .map(|folder| (folder.remote_name.as_str(), folder))
            .collect();
        let node = |folder: &Folder| {
            let mut above = folder.remote_name.as_str();
            let mut parent = None;
            while let Some(end) = delimiter(folder).and_then(|d| above.rfind(d)) {
                above = &above[..end];
                parent = by_name.get(above).filter(|f| within(f, folder).is_some());
                if parent.is_some() {
                    break;
                }
            }
            let all = display_levels(&folder.display_name, &folder.remote_name, folder);
            let own = parent.and_then(|parent| {
                let start = location_in(parent).display_name;
                let rest = folder.display_name.strip_prefix(&start)?;
                let remote_rest = &folder.remote_name[location_in(parent).remote_name.len()..];
                Some(display_levels(rest, remote_rest, folder))
            });
            let own = own.unwrap_or(all);
            let node = Node {
                parent: parent.map(|parent| parent.id),
                levels: own.into_iter().map(str::to_owned).collect(),
            };
            (folder.id, node)
        };
        Self(folders.iter().map(node).collect())
    }

    /// The folders that a folder is in, the closest first.
    fn above(&self, id: i64) -> Vec<i64> {
        let parent = |id: &i64| self.0.get(id)?.parent;
        std::iter::successors(parent(&id), parent).collect()
    }

    fn levels(&self, id: i64) -> Vec<String> {
        let mut path = self.above(id);
        path.reverse();
        path.push(id);
        let levels = path.iter().filter_map(|id| Some(&self.0.get(id)?.levels));
        levels.flatten().cloned().collect()
    }

    /// Leaves out what is impossible, because it will be undone.
    fn rename(&mut self, id: i64, place: Place, name: Option<&str>) {
        let parent = match place {
            Place::In(parent) => {
                let is_inside = parent == id || self.above(parent).contains(&id);
                if is_inside || !self.0.contains_key(&parent) {
                    return;
                }
                Some(parent)
            }
            Place::Same | Place::Top => None,
        };
        let Some(node) = self.0.get_mut(&id) else {
            return;
        };
        if place != Place::Same {
            node.parent = parent;
            node.levels.drain(..node.levels.len().saturating_sub(1));
        }
        if let (Some(level), Some(name)) = (node.levels.last_mut(), name) {
            name.clone_into(level);
        }
    }
}

/// The folders of an account as the user sees them.
pub fn shown(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Shown>> {
    let folders = all(tx, account_id)?;
    let mut tree = Tree::new(&folders);
    let mut deleted = BTreeSet::new();
    for waiting in waiting(tx, account_id)? {
        match waiting.change {
            FolderChange::Create { .. } => {}
            FolderChange::Rename { place, name } => {
                tree.rename(waiting.folder_id, place, name.as_deref());
            }
            FolderChange::Delete { .. } => drop(deleted.insert(waiting.folder_id)),
        }
    }
    // Also those with one of these further down: a new name would change theirs too.
    let mut needed = BTreeSet::new();
    for folder in folders.iter().filter(|folder| folder.role.is_some()) {
        needed.insert(folder.id);
        needed.extend(tree.above(folder.id));
    }
    let mut shown = Vec::new();
    for folder in folders {
        if deleted.contains(&folder.id) {
            continue;
        }
        let is_needed = needed.contains(&folder.id);
        let is_open_to_more = match folder.role {
            // Providers keep their own folders in ones that cannot be opened, like `[Gmail]`.
            None => folder.selectable || !is_needed,
            Some(role) => matches!(role, FolderRole::Inbox | FolderRole::Archive),
        };
        shown.push(Shown {
            levels: tree.levels(folder.id),
            can_change: folder.selectable && !is_needed,
            can_contain: is_open_to_more && delimiter(&folder).is_some(),
            above: tree.above(folder.id),
            folder,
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
/// the names of other folders. `except` is the folder that gets the name.
fn is_taken(shown: &[Shown], above: &[String], name: &str, except: Option<i64>) -> bool {
    shown.iter().any(|other| {
        let is_same = |level: &String| {
            level == name || (above.is_empty() && is_inbox(level) && is_inbox(name))
        };
        !except.is_some_and(|id| other.is_within(id))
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
    let is_inside = |item: &Shown| item.is_within(inbox.folder.id);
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
    change_name(tx, id, Place::Same, Some(name), now)
}

/// Moves a folder with everything in it into another one, or to the top. Returns its account.
pub fn relocate(tx: &Transaction<'_>, id: i64, parent: Option<i64>, now: i64) -> Outcome<i64> {
    change_name(tx, id, parent.map_or(Place::Top, Place::In), None, now)
}

/// Where [`relocate`] can move a folder.
pub fn destinations(tx: &Transaction<'_>, id: i64) -> Outcome<Destinations> {
    let (_, shown, index) = check!(changeable(tx, id)?);
    let item = &shown[index];
    let is_possible = |parent| {
        new_parent(&shown, item, parent).is_ok_and(|parent| {
            let above = parent.map_or(&[][..], |parent| &parent.levels);
            above != &item.levels[..item.levels.len() - 1]
                && !is_taken(&shown, above, item.leaf(), Some(id))
        })
    };
    let others = shown.iter().map(|other| other.folder.id);
    Ok(Ok(Destinations {
        top: is_possible(None),
        top_folder: place_for_new(&shown).map(|inbox| inbox.folder.id),
        folders: others.filter(|&other| is_possible(Some(other))).collect(),
    }))
}

/// The folder that another one would be in, which is not always `None` at the top.
fn new_parent<'a>(
    shown: &'a [Shown],
    item: &Shown,
    parent: Option<i64>,
) -> result::Result<Option<&'a Shown>, Problem> {
    let Some(parent) = parent else {
        return Ok(place_for_new(shown));
    };
    let parent = shown.iter().find(|other| other.folder.id == parent);
    let parent = parent.ok_or(Problem::NotFound)?;
    let is_possible = parent.can_contain
        && !parent.is_within(item.folder.id)
        && delimiter(&parent.folder) == delimiter(&item.folder);
    is_possible
        .then_some(Some(parent))
        .ok_or(Problem::Protected)
}

/// Gives a folder another name or puts it into another place, or both. Returns its account.
fn change_name(
    tx: &Transaction<'_>,
    id: i64,
    place: Place,
    name: Option<&str>,
    now: i64,
) -> Outcome<i64> {
    let (account_id, shown, index) = check!(changeable(tx, id)?);
    let item = &shown[index];
    let folder = &item.folder;
    let name = match name {
        Some(name) => Some(check!(valid_name(name, delimiter(folder)))),
        None => None,
    };
    let current_above = &item.levels[..item.levels.len() - 1];
    let parent = match place {
        Place::Same => None,
        Place::Top => check!(new_parent(&shown, item, None)),
        Place::In(parent) => check!(new_parent(&shown, item, Some(parent))),
    };
    let above = match place {
        Place::Same => current_above,
        _ => parent.map_or(&[][..], |parent| &parent.levels),
    };
    let place = match parent {
        _ if above == current_above => Place::Same,
        Some(parent) => Place::In(parent.folder.id),
        None => Place::Top,
    };
    let leaf = name.unwrap_or(item.leaf());
    if place == Place::Same && leaf == item.leaf() {
        return Ok(Ok(account_id));
    }
    if is_taken(&shown, above, leaf, Some(id)) {
        return Ok(Err(Problem::Exists));
    }
    let change = FolderChange::Rename {
        place,
        name: name.map(str::to_owned),
    };
    forget_failed(tx, account_id, Some(id), &change)?;
    if !combine(tx, account_id, folder, place, name, leaf)? {
        queue(tx, account_id, Some(id), &change, State::Queued, now)?;
    }
    Ok(Ok(account_id))
}

/// Adds a change of a name to the last one of the same folder, if that was not sent yet and the
/// order does not matter. Returns whether it did. `leaf` is the last level afterwards.
fn combine(
    tx: &Transaction<'_>,
    account_id: i64,
    folder: &Folder,
    place: Place,
    name: Option<&str>,
    leaf: &str,
) -> Result<bool> {
    let folders = all(tx, account_id)?;
    let (mut earlier, others): (Vec<_>, Vec<_>) = waiting(tx, account_id)?
        .into_iter()
        .partition(|waiting| waiting.folder_id == folder.id);
    let Some(last) = earlier.pop().filter(|last| last.is_unsent) else {
        return Ok(false);
    };
    // A new place can depend on everything that has happened before.
    if place != Place::Same && others.iter().any(|other| other.id > last.id) {
        return Ok(false);
    }
    let (new_place, new_name) = match &last.change {
        FolderChange::Create { name: old, .. } => (place, Some(name.unwrap_or(old))),
        FolderChange::Rename {
            place: old_place,
            name: old,
        } => {
            let place = if place == Place::Same {
                *old_place
            } else {
                place
            };
            (place, name.or(old.as_deref()))
        }
        FolderChange::Delete { .. } => return Ok(false),
    };
    let Some(location) = location_at(&folders, folder, new_place) else {
        return Ok(false);
    };
    // If another folder has the name on the server, even for a while, the order matters.
    let will_be_used = others.iter().any(|other| match &other.change {
        FolderChange::Create { name, .. }
        | FolderChange::Rename {
            name: Some(name), ..
        } => name == leaf,
        FolderChange::Rename { name: None, .. } => folders
            .iter()
            .any(|f| f.id == other.folder_id && self::leaf(f) == leaf),
        FolderChange::Delete { .. } => false,
    });
    let display_name = format!("{}{leaf}", location.display_name);
    if will_be_used || folders.iter().any(|f| occupies(f, folder, &display_name)) {
        return Ok(false);
    }

    if matches!(last.change, FolderChange::Create { .. }) {
        let parent = match &last.change {
            FolderChange::Create { parent, .. } if new_place == Place::Same => *parent,
            _ => match new_place {
                Place::In(parent) => Some(parent),
                Place::Same | Place::Top => None,
            },
        };
        let name = leaf.to_owned();
        update(tx, last.id, &FolderChange::Create { parent, name })?;
        let target = Target {
            remote_name: format!("{}{}", location.remote_name, remote_leaf(folder)),
            display_name,
        };
        set_name(tx, account_id, folder, &target)?;
        return Ok(true);
    }
    let is_back = earlier.is_empty() && location == self::location(folder);
    if is_back && self::leaf(folder) == leaf {
        // The server still has this name.
        finish(tx, last.id)?;
    } else {
        let change = FolderChange::Rename {
            place: if is_back { Place::Same } else { new_place },
            name: new_name.map(str::to_owned),
        };
        update(tx, last.id, &change)?;
    }
    Ok(true)
}

/// Whether the server has something in the way of a folder that gets this name.
fn occupies(other: &Folder, folder: &Folder, display_name: &str) -> bool {
    let has_name = |rest: &str| {
        let is_inside = delimiter(other).is_some_and(|delimiter| rest.starts_with(delimiter));
        rest.is_empty() || is_inside
    };
    within(folder, other).is_none()
        && !is_placeholder(other)
        && other
            .display_name
            .strip_prefix(display_name)
            .is_some_and(has_name)
}

/// What [`delete`] would do.
pub fn deletion(tx: &Transaction<'_>, id: i64) -> Outcome<Deletion> {
    let (account_id, shown, _) = check!(changeable(tx, id)?);
    let inside = shown
        .iter()
        .filter(|item| item.folder.id != id && item.folder.selectable && item.is_within(id));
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

/// Deletes a folder with all folders in it. Returns its account. If the messages would be gone for
/// good, nothing happens unless `for_good` is set, which the user must have confirmed.
pub fn delete(tx: &Transaction<'_>, id: i64, for_good: bool, now: i64) -> Outcome<i64> {
    let deletion = check!(deletion(tx, id)?);
    if deletion.fate == Fate::Gone && !for_good {
        return Ok(Err(Problem::NotConfirmed));
    }
    let (account_id, shown, _) = check!(changeable(tx, id)?);
    let mut concerned: Vec<_> = shown.iter().filter(|other| other.is_within(id)).collect();
    // The innermost first, because servers keep a folder as long as others are in it.
    concerned.sort_by_key(|item| (std::cmp::Reverse(item.levels.len()), item.folder.id));
    let change = FolderChange::Delete { for_good };
    for Shown { folder, .. } in concerned {
        forget_failed(tx, account_id, Some(folder.id), &change)?;
        let waiting = waiting(tx, account_id)?;
        // A new name is not taken back, because something else may have got the old one since then.
        let is_unsent = |w: &Waiting| {
            w.folder_id == folder.id
                && w.is_unsent
                && matches!(w.change, FolderChange::Create { .. })
        };
        // Otherwise, nothing has happened that somebody could notice.
        let is_known = !waiting.iter().any(is_unsent);
        if is_known || is_used(tx, account_id, folder, &waiting)? {
            queue(tx, account_id, Some(folder.id), &change, State::Queued, now)?;
        } else {
            folders::remove(tx, folder.id)?;
        }
    }
    Ok(Ok(account_id))
}

/// Whether messages or folders were moved to a folder that is new, or out of it again.
fn is_used(
    tx: &Transaction<'_>,
    account_id: i64,
    folder: &Folder,
    waiting: &[Waiting],
) -> Result<bool> {
    let is_place = |w: &Waiting| matches!(w.change, FolderChange::Rename { place, .. } if place == Place::In(folder.id));
    let is_inside = |other: &Folder| other.id != folder.id && within(folder, other).is_some();
    if waiting.iter().any(is_place) || all(tx, account_id)?.iter().any(is_inside) {
        return Ok(true);
    }
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM placements WHERE folder_id = ?1
         UNION ALL SELECT 1 FROM departures WHERE folder_id = ?1 LIMIT 1",
    )?;
    Ok(statement.exists([folder.id])?)
}

/// Whether a change of a folder can be sent, or has to wait for something else. What is impossible
/// does not have to wait.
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
    let folders = all(tx, account_id)?;
    let find = |id: i64| folders.iter().find(|folder| folder.id == id);
    let mut earlier = waiting(tx, account_id)?;
    earlier.retain(|waiting| waiting.id < operation_id);
    let (place, name) = match change {
        FolderChange::Delete { .. } => {
            // Folders that the user has moved out of it, or into it, before that.
            let is_inside = |id: i64| find(id).is_some_and(|inner| within(folder, inner).is_some());
            let is_moved = |w: &Waiting| match w.change {
                FolderChange::Rename {
                    place: Place::In(to),
                    ..
                } => is_inside(w.folder_id) || is_inside(to),
                FolderChange::Rename {
                    place: Place::Top, ..
                } => is_inside(w.folder_id),
                _ => false,
            };
            if earlier.iter().any(is_moved) {
                return Ok(false);
            }
            // The same with messages. The server would take them to the trash instead.
            let mut statement = tx.prepare_cached(
                "SELECT 1 FROM departures d JOIN operations o ON o.id = d.operation_id
                 WHERE o.account_id = ?1 AND o.id < ?2
                     AND (d.folder_id = ?3 OR (o.kind = 'move'
                         AND json_extract(o.payload_json, '$.to') = ?3))
                 LIMIT 1",
            )?;
            return Ok(!statement.exists([account_id, operation_id, folder.id])?);
        }
        FolderChange::Create { name, .. } => (Place::Same, name.as_str()),
        FolderChange::Rename { place, name } => (*place, name.as_deref().unwrap_or(leaf(folder))),
    };
    if earlier.iter().any(|w| w.folder_id == folder.id) {
        return Ok(false);
    }
    if let Place::In(to) = place
        && let Some(to) = find(to)
    {
        // The new place may still be in the folder itself, or on its way to somewhere else.
        let contains_it = |w: &Waiting| find(w.folder_id).is_some_and(|f| within(f, to).is_some());
        if earlier.iter().any(contains_it) {
            return Ok(false);
        }
    }
    let Some(location) = location_at(&folders, folder, place) else {
        return Ok(true);
    };
    // The folder that it is in has to exist first.
    if location.remote_name.contains(PLACEHOLDER) {
        return Ok(false);
    }
    // Another folder still has this name, but an earlier change is about to take it away.
    let name = format!("{}{name}", location.display_name);
    Ok(!folders.iter().any(|other| {
        occupies(other, folder, &name) && earlier.iter().any(|w| w.folder_id == other.id)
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
/// Returns `None` if the change is not needed, or has to wait for another one by now.
pub fn begin(
    tx: &Transaction<'_>,
    operation_id: i64,
    next_attempt_at: i64,
) -> Result<Option<Begun>> {
    let found = tx
        .query_row(
            "SELECT folder_id, state, kind, payload_json FROM operations
             WHERE id = ?1 AND state <> ?2",
            params![operation_id, State::Failed],
            |row| {
                let change = FolderChange::from_row(row, 2)?;
                Ok((row.get::<_, Option<i64>>(0)?, row.get(1)?, change))
            },
        )
        .optional()?;
    let Some((Some(folder_id), state, Some(change))) = found else {
        return Ok(None);
    };
    let state: State = state;
    let Some((account_id, folder)) = find(tx, folder_id)? else {
        return Ok(None);
    };
    if !is_ready(tx, account_id, operation_id, &folder, &change)? {
        return Ok(None);
    }
    tx.execute(
        "UPDATE operations SET state = ?2, attempts = attempts + 1, next_attempt_at = ?3
         WHERE id = ?1",
        params![operation_id, State::Started, next_attempt_at],
    )?;
    Ok(Some(Begun {
        change,
        is_repeated: state == State::Started,
    }))
}

/// Whether a change still has to reach the server.
pub fn is_waiting(tx: &Transaction<'_>, operation_id: i64) -> Result<bool> {
    let query = "SELECT 1 FROM operations WHERE id = ?1 AND state <> ?2";
    let mut statement = tx.prepare_cached(query)?;
    Ok(statement.exists(params![operation_id, State::Failed])?)
}

/// The name that a folder gets from a change. `encode` writes a level like the server. Returns
/// `None` if the change is impossible, because of what somebody else has done.
pub fn target(
    tx: &Transaction<'_>,
    folder_id: i64,
    change: &FolderChange,
    encode: impl Fn(&str) -> String,
) -> Result<Option<Target>> {
    let Some((account_id, folder)) = find(tx, folder_id)? else {
        return Ok(None);
    };
    let folders = all(tx, account_id)?;
    Ok(target_among(&folders, &folder, change, encode))
}

/// Whether the server has another folder with the name that one would get from a change.
pub fn is_in_the_way(
    tx: &Transaction<'_>,
    folder_id: i64,
    change: &FolderChange,
    encode: impl Fn(&str) -> String,
) -> Result<bool> {
    let Some((account_id, folder)) = find(tx, folder_id)? else {
        return Ok(false);
    };
    let folders = all(tx, account_id)?;
    let target = target_among(&folders, &folder, change, encode);
    Ok(target.is_some_and(|target| {
        let mut others = folders.iter().filter(|other| other.id != folder_id);
        others.any(|other| other.remote_name == target.remote_name)
    }))
}

fn target_among(
    folders: &[Folder],
    folder: &Folder,
    change: &FolderChange,
    encode: impl Fn(&str) -> String,
) -> Option<Target> {
    let (place, name) = match change {
        FolderChange::Create { name, .. } => (Place::Same, Some(name)),
        FolderChange::Rename { place, name } => (*place, name.as_ref()),
        FolderChange::Delete { .. } => return None,
    };
    let mut target = location_at(folders, folder, place)?;
    match name {
        Some(name) => {
            target.remote_name.push_str(&encode(name));
            target.display_name.push_str(name);
        }
        None => {
            target.remote_name.push_str(remote_leaf(folder));
            target.display_name.push_str(leaf(folder));
        }
    }
    Some(target)
}

/// Records that the server has created a folder or changed its name. Returns the new names of all
/// folders that this concerns.
pub fn named(
    tx: &Transaction<'_>,
    operation_id: i64,
    folder_id: i64,
    target: &Target,
) -> Result<Vec<Renamed>> {
    finish(tx, operation_id)?;
    let Some((account_id, folder)) = find(tx, folder_id)? else {
        return Ok(Vec::new());
    };
    set_name(tx, account_id, &folder, target)
}

/// Changes the names of a folder and of those in it.
fn set_name(
    tx: &Transaction<'_>,
    account_id: i64,
    folder: &Folder,
    target: &Target,
) -> Result<Vec<Renamed>> {
    let Target {
        remote_name,
        display_name,
    } = target;
    let mut folders = all(tx, account_id)?;
    // A folder can get the name that one around it has had until then.
    folders.sort_by_key(|folder| folder.remote_name.len());
    let mut renamed = Vec::new();
    for other in &folders {
        let Some(rest) = within(folder, other) else {
            continue;
        };
        let new = format!("{remote_name}{rest}");
        // It cannot still have the name, or the server would have refused.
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
/// is removed. `encode` is as in [`target`].
///
/// `moved` are known folders that have another name in the list. They stay the same folders, so
/// that nothing is lost that waits for them. The folders in them do not have to be mentioned.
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

/// Adds the folders that contain the moved ones and must have been renamed themselves: they are
/// gone, and the same is in a new folder. The outermost come first. This matters for folders that
/// cannot be compared, because they cannot be opened or were not yet.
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
        let mut display = display_levels(&moved.display_name, &moved.remote_name, folder);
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
        // Read every time, because the names depend on the changes before.
        let folders = all(tx, account_id)?;
        let Some(folder) = folders.iter().find(|folder| folder.id == folder_id) else {
            continue;
        };
        let Some(target) = target_among(&folders, folder, &change, &encode) else {
            continue;
        };
        let new = &target.remote_name;
        let is_other = |moved: &Moved| moved.remote_name == *new && moved.folder_id != folder_id;
        let is_done = names.get(new.as_str()) == Some(&true)
            && !moved.iter().any(is_other)
            && !names.contains_key(folder.remote_name.as_str())
            // Otherwise, it is the other folder that has this name.
            && !folders.iter().any(|other| other.remote_name == *new);
        if is_done {
            renamed.extend(named(tx, id, folder_id, &target)?);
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
        (FolderChange::Rename { place, name }, Some(folder_id)) => {
            change_name(tx, folder_id, place, name.as_deref(), now)?
        }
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
