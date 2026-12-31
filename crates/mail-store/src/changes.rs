//! Which rows a write changed, so that the interface can read them again.
//!
//! Temporary triggers on the writer connection record them. Changes become visible to subscribers
//! once they are committed.

use std::{
    collections::BTreeSet,
    mem,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use rusqlite::{Connection, Transaction};
use tokio::sync::Notify;

use crate::Result;

/// The visible parts of accounts, folders and messages. Changes of the cache and most of those of
/// sync cursors are left out.
const TRIGGERS: &str = "
    CREATE TEMP TABLE changed (kind INTEGER NOT NULL, id INTEGER NOT NULL, PRIMARY KEY (kind, id))
        WITHOUT ROWID;

    CREATE TEMP TRIGGER accounts_inserted AFTER INSERT ON main.accounts BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, new.id);
    END;
    CREATE TEMP TRIGGER accounts_updated
    AFTER UPDATE OF email, display_name, state ON main.accounts BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, new.id);
    END;
    CREATE TEMP TRIGGER accounts_deleted AFTER DELETE ON main.accounts BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, old.id);
    END;

    CREATE TEMP TRIGGER folders_inserted AFTER INSERT ON main.folders BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.id);
    END;
    CREATE TEMP TRIGGER folders_updated
    AFTER UPDATE OF display_name, role, delimiter, selectable ON main.folders BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.id);
    END;
    -- Until its history is complete, a message that is not there may only not be there yet
    -- (`messages::missing`).
    CREATE TEMP TRIGGER folders_completed AFTER UPDATE OF backfill_uid_low ON main.folders
    WHEN new.backfill_uid_low = 1 AND old.backfill_uid_low IS NOT 1 BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.id);
    END;
    CREATE TEMP TRIGGER folders_deleted AFTER DELETE ON main.folders BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, old.id);
    END;

    -- What the user has changed about them, see `folder_changes`.
    CREATE TEMP TRIGGER folder_change_added AFTER INSERT ON main.operations
    WHEN new.folder_id IS NOT NULL BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.folder_id);
    END;
    CREATE TEMP TRIGGER folder_change_updated AFTER UPDATE OF payload_json ON main.operations
    WHEN new.folder_id IS NOT NULL BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.folder_id);
    END;
    CREATE TEMP TRIGGER folder_change_removed AFTER DELETE ON main.operations
    WHEN old.folder_id IS NOT NULL BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, old.folder_id);
    END;

    CREATE TEMP TRIGGER placements_inserted AFTER INSERT ON main.placements BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.folder_id), (2, new.message_id);
    END;
    CREATE TEMP TRIGGER placements_updated
    AFTER UPDATE OF folder_id, message_id, seen, flagged, answered, draft, thread_id, is_latest,
        is_promotion
    ON main.placements BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, new.folder_id), (2, new.message_id);
    END;
    CREATE TEMP TRIGGER placements_deleted AFTER DELETE ON main.placements BEGIN
        INSERT OR IGNORE INTO changed VALUES (1, old.folder_id), (2, old.message_id);
    END;

    -- Changes that failed are shown with their account.
    CREATE TEMP TRIGGER failure_added AFTER INSERT ON main.operation_targets
    WHEN EXISTS (SELECT 1 FROM main.operations WHERE id = new.operation_id AND state = 'failed')
    BEGIN
        INSERT OR IGNORE INTO changed
            SELECT 0, account_id FROM main.operations WHERE id = new.operation_id;
    END;
    CREATE TEMP TRIGGER folder_failure_added AFTER INSERT ON main.operations
    WHEN new.state = 'failed' BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, new.account_id);
    END;
    CREATE TEMP TRIGGER failure_reduced AFTER DELETE ON main.operation_targets
    WHEN EXISTS (SELECT 1 FROM main.operations WHERE id = old.operation_id AND state = 'failed')
    BEGIN
        INSERT OR IGNORE INTO changed
            SELECT 0, account_id FROM main.operations WHERE id = old.operation_id;
    END;
    CREATE TEMP TRIGGER failure_removed AFTER DELETE ON main.operations
    WHEN old.state = 'failed' BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, old.account_id);
    END;

    -- The outbox as well.
    CREATE TEMP TRIGGER outbox_inserted AFTER INSERT ON main.outbox BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, new.account_id);
    END;
    CREATE TEMP TRIGGER outbox_updated AFTER UPDATE OF
        state, last_error, error_text, rejected_json, next_attempt_at, checks ON main.outbox BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, new.account_id);
    END;
    CREATE TEMP TRIGGER outbox_deleted AFTER DELETE ON main.outbox BEGIN
        INSERT OR IGNORE INTO changed VALUES (0, old.account_id);
    END;

    -- The lists of its folders show it.
    CREATE TEMP TRIGGER messages_updated
    AFTER UPDATE OF subject, from_json, to_json, cc_json, preview, has_attachments, body_state
    ON main.messages BEGIN
        INSERT OR IGNORE INTO changed VALUES (2, new.id);
        INSERT OR IGNORE INTO changed
            SELECT 1, folder_id FROM main.placements WHERE message_id = new.id;
    END;
    -- The same for how saving a draft goes.
    CREATE TEMP TRIGGER drafts_updated AFTER UPDATE OF
        message_id, version, uploaded_version, is_detached, last_error ON main.drafts
    WHEN new.message_id IS NOT NULL BEGIN
        INSERT OR IGNORE INTO changed VALUES (2, new.message_id);
    END;
    CREATE TEMP TRIGGER drafts_deleted AFTER DELETE ON main.drafts
    WHEN old.message_id IS NOT NULL BEGIN
        INSERT OR IGNORE INTO changed VALUES (2, old.message_id);
    END;
    CREATE TEMP TRIGGER messages_deleted AFTER DELETE ON main.messages BEGIN
        INSERT OR IGNORE INTO changed VALUES (2, old.id);
    END;
";

/// IDs of rows that were added, changed or deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub accounts: BTreeSet<i64>,
    /// Also folders whose messages changed.
    pub folders: BTreeSet<i64>,
    pub messages: BTreeSet<i64>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty() && self.folders.is_empty() && self.messages.is_empty()
    }

    pub fn merge(&mut self, other: Self) {
        self.accounts.extend(other.accounts);
        self.folders.extend(other.folders);
        self.messages.extend(other.messages);
    }
}

pub(crate) fn install(connection: &Connection) -> Result<()> {
    connection.execute_batch(TRIGGERS)?;
    Ok(())
}

/// Reports all inboxes as changed, because a setting decides what they show.
pub fn touch_inboxes(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO temp.changed SELECT 1, id FROM main.folders WHERE role = 'inbox'",
        [],
    )?;
    Ok(())
}

/// Returns what the transaction has changed so far, and starts over.
pub(crate) fn take(tx: &Transaction<'_>) -> Result<Changes> {
    let mut changes = Changes::default();
    let mut statement = tx.prepare_cached("SELECT kind, id FROM temp.changed")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let set = match row.get::<_, i64>(0)? {
            0 => &mut changes.accounts,
            1 => &mut changes.folders,
            _ => &mut changes.messages,
        };
        set.insert(row.get(1)?);
    }
    if !changes.is_empty() {
        tx.execute("DELETE FROM temp.changed", [])?;
    }
    Ok(changes)
}

/// Passes committed changes on to every subscriber.
#[derive(Default)]
pub(crate) struct Feed(Mutex<Vec<Weak<Pending>>>);

#[derive(Default)]
struct Pending {
    changes: Mutex<Changes>,
    arrived: Notify,
}

impl Feed {
    pub(crate) fn subscribe(&self) -> Subscription {
        let pending = Arc::new(Pending::default());
        lock(&self.0).push(Arc::downgrade(&pending));
        Subscription(pending)
    }

    pub(crate) fn publish(&self, changes: &Changes) {
        if changes.is_empty() {
            return;
        }
        lock(&self.0).retain(|subscriber| {
            let Some(pending) = subscriber.upgrade() else {
                return false;
            };
            lock(&pending.changes).merge(changes.clone());
            pending.arrived.notify_one();
            true
        });
    }
}

/// Collects changes until they are taken. Changes are only lost when this is dropped.
pub struct Subscription(Arc<Pending>);

impl Subscription {
    /// Waits for changes, and returns all that were made since the last call.
    pub async fn next(&self) -> Changes {
        loop {
            let changes = mem::take(&mut *lock(&self.0.changes));
            if !changes.is_empty() {
                return changes;
            }
            self.0.arrived.notified().await;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
