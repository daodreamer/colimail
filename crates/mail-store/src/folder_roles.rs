//! What the folders of an account are for (DESIGN.md section 5).
//!
//! Sync finds out most of it, from the server or from the names, and the user can choose another
//! folder. That belongs to the folder: it stays if the folder gets another name, and is forgotten
//! when the folder is gone. Everything else only looks at `folders.role`, where [`apply`] combines
//! both.

use std::result;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    Result,
    accounts::Provider,
    folder_changes::{self, Problem},
    folders::FolderRole,
};

/// What the user can choose a folder for. The others are not ordinary folders.
pub const CHOOSABLE: [FolderRole; 5] = [
    FolderRole::Archive,
    FolderRole::Trash,
    FolderRole::Junk,
    FolderRole::Sent,
    FolderRole::Drafts,
];

/// Which folder is used for something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assignment {
    pub role: FolderRole,
    /// The folder that the user has chosen.
    pub chosen: Option<i64>,
    /// The folder that is used if the user chooses none.
    pub found: Option<i64>,
}

struct Known {
    id: i64,
    role: Option<FolderRole>,
    found: Option<FolderRole>,
    /// Only counts while the folder can have messages.
    chosen: Option<FolderRole>,
}

fn known(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Known>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, role, found_role, iif(selectable, chosen_role, NULL) FROM folders
         WHERE account_id = ?1 ORDER BY id",
    )?;
    let known = statement.query_map([account_id], |row| {
        Ok(Known {
            id: row.get(0)?,
            role: row.get(1)?,
            found: row.get(2)?,
            chosen: row.get(3)?,
        })
    })?;
    Ok(known.collect::<rusqlite::Result<_>>()?)
}

/// Brings `folders.role` up to date. Call this after folders were added, removed or listed.
pub(crate) fn apply(tx: &Transaction<'_>, account_id: i64) -> Result<()> {
    let folders = known(tx, account_id)?;
    let is_chosen = |role| folders.iter().any(|folder| folder.chosen == Some(role));
    for folder in &folders {
        // There is only one for each choice, also if the server has several.
        let found = folder.found.filter(|role| !is_chosen(*role));
        let role = folder.chosen.or(found);
        if role != folder.role {
            tx.prepare_cached("UPDATE folders SET role = ?2 WHERE id = ?1")?
                .execute(params![folder.id, role])?;
        }
    }
    Ok(())
}

/// The folders of Gmail are fixed. Messages in its trash leave all labels, and a label that is used
/// instead would not do that.
fn is_fixed(tx: &Transaction<'_>, account_id: i64) -> Result<Option<bool>> {
    let provider: Option<Provider> = tx
        .query_row(
            "SELECT provider FROM accounts WHERE id = ?1",
            [account_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(provider.map(|provider| provider == Provider::Gmail))
}

/// Everything that the user can choose a folder for. Empty if that is not possible.
pub fn assignments(tx: &Transaction<'_>, account_id: i64) -> Result<Vec<Assignment>> {
    if is_fixed(tx, account_id)? != Some(false) {
        return Ok(Vec::new());
    }
    let folders = known(tx, account_id)?;
    let assignment = |role| {
        // One that is chosen for something else is not available.
        let is_found = |folder: &&Known| {
            folder.found == Some(role) && folder.chosen.is_none_or(|chosen| chosen == role)
        };
        let is_chosen = |folder: &&Known| folder.chosen == Some(role);
        Assignment {
            role,
            chosen: folders.iter().find(is_chosen).map(|folder| folder.id),
            found: folders.iter().find(is_found).map(|folder| folder.id),
        }
    };
    Ok(CHOOSABLE.into_iter().map(assignment).collect())
}

/// Uses a folder for something from now on, or with `None` the one that is found. The messages stay
/// where they are, and the server is not told.
pub fn choose(
    tx: &Transaction<'_>,
    account_id: i64,
    role: FolderRole,
    folder_id: Option<i64>,
) -> Result<result::Result<(), Problem>> {
    match is_fixed(tx, account_id)? {
        None => return Ok(Err(Problem::NotFound)),
        Some(is_fixed) if is_fixed || !CHOOSABLE.contains(&role) => {
            return Ok(Err(Problem::Protected));
        }
        Some(_) => {}
    }
    if let Some(id) = folder_id {
        // Not one that the user has deleted.
        let shown = folder_changes::shown(tx, account_id)?;
        let Some(item) = shown.iter().find(|item| item.folder.id == id) else {
            return Ok(Err(Problem::NotFound));
        };
        // Taking it away from something else could leave the account without a trash.
        let is_used = item.folder.role.is_some_and(|other| other != role);
        if !item.folder.selectable || is_used {
            return Ok(Err(Problem::Protected));
        }
    }
    let forget = "UPDATE folders SET chosen_role = NULL WHERE account_id = ?1 AND chosen_role = ?2";
    tx.execute(forget, params![account_id, role])?;
    if let Some(id) = folder_id {
        let choose = "UPDATE folders SET chosen_role = ?2 WHERE id = ?1";
        tx.execute(choose, params![id, role])?;
    }
    apply(tx, account_id)?;
    Ok(Ok(()))
}
