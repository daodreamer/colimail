//! Texts that the user puts into messages. All accounts share them.

use rusqlite::{Transaction, params};

use crate::Result;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub id: i64,
    /// Several can have the same.
    pub name: String,
    pub html: String,
}

/// In the order in which they were added.
pub fn list(tx: &Transaction<'_>) -> Result<Vec<Template>> {
    let mut statement = tx.prepare_cached("SELECT id, name, html FROM templates ORDER BY id")?;
    let list = statement.query_map([], |row| {
        Ok(Template {
            id: row.get(0)?,
            name: row.get(1)?,
            html: row.get(2)?,
        })
    })?;
    Ok(list.collect::<rusqlite::Result<_>>()?)
}

/// Returns its ID.
pub fn add(tx: &Transaction<'_>, name: &str, html: &str, now: i64) -> Result<i64> {
    tx.execute(
        "INSERT INTO templates (name, html, updated_at) VALUES (?1, ?2, ?3)",
        params![name, html, now],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Returns whether it still exists.
pub fn change(tx: &Transaction<'_>, template: &Template, now: i64) -> Result<bool> {
    let changed = tx.execute(
        "UPDATE templates SET name = ?2, html = ?3, updated_at = ?4 WHERE id = ?1",
        params![template.id, template.name, template.html, now],
    )?;
    Ok(changed > 0)
}

pub fn delete(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM templates WHERE id = ?1", [id])?;
    Ok(())
}
