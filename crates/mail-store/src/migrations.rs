//! Schema migrations, tracked in `PRAGMA user_version`.

use rusqlite::{Connection, TransactionBehavior};

use crate::{Error, Result};

/// Migration `n` brings the schema from version `n` to `n + 1`. Only ever append to this list, and
/// never change the statements in it: existing databases have already run them.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_initial.sql"),
    include_str!("../migrations/0002_account_login.sql"),
    include_str!("../migrations/0003_orphans.sql"),
    include_str!("../migrations/0004_bodies.sql"),
    include_str!("../migrations/0005_search.sql"),
    include_str!("../migrations/0006_search_speed.sql"),
    include_str!("../migrations/0007_unread.sql"),
    include_str!("../migrations/0008_message_count.sql"),
    include_str!("../migrations/0009_threads.sql"),
    include_str!("../migrations/0010_missing_bodies.sql"),
    include_str!("../migrations/0011_operations.sql"),
    include_str!("../migrations/0012_moves.sql"),
    include_str!("../migrations/0013_folder_changes.sql"),
    include_str!("../migrations/0014_folder_roles.sql"),
    include_str!("../migrations/0015_drafts.sql"),
    include_str!("../migrations/0016_answers.sql"),
    include_str!("../migrations/0017_outbox.sql"),
    include_str!("../migrations/0018_earlier_attempts.sql"),
    include_str!("../migrations/0019_message_size.sql"),
    include_str!("../migrations/0020_arrivals.sql"),
    include_str!("../migrations/0021_trusted_senders.sql"),
    include_str!("../migrations/0022_undo.sql"),
    include_str!("../migrations/0023_addresses.sql"),
    include_str!("../migrations/0024_signatures.sql"),
    include_str!("../migrations/0025_unsubscriptions.sql"),
    include_str!("../migrations/0026_promotions.sql"),
    include_str!("../migrations/0027_habits.sql"),
    include_str!("../migrations/0028_scheduled_sending.sql"),
    include_str!("../migrations/0029_templates.sql"),
];

/// Brings the schema up to date. Does nothing if it already is.
pub(crate) fn migrate(connection: &mut Connection) -> Result<()> {
    apply(connection, MIGRATIONS)
}

fn apply(connection: &mut Connection, migrations: &[&str]) -> Result<()> {
    loop {
        // The version is read inside the transaction that acts on it, and one transaction per
        // migration means that a failure keeps the steps before it.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let found = version as usize;
        if found > migrations.len() {
            return Err(Error::SchemaTooNew {
                found,
                supported: migrations.len(),
            });
        }
        let Some(migration) = migrations.get(found) else {
            return Ok(());
        };
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "user_version", version + 1)?;
        transaction.commit()?;
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::ErrorCode;

    use super::*;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db
    }

    fn version(db: &Connection) -> usize {
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        version as usize
    }

    fn strings(db: &Connection, query: &str, column: usize) -> Vec<String> {
        db.prepare(query)
            .unwrap()
            .query_map([], |row| row.get(column))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn schema(db: &Connection) -> Vec<String> {
        let query = "SELECT name || coalesce(sql, '') FROM sqlite_schema ORDER BY name";
        strings(db, query, 0)
    }

    fn count(db: &Connection, table: &str) -> i64 {
        let query = format!("SELECT count(*) FROM {table}");
        db.query_row(&query, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn migrating_is_repeatable() {
        let mut db = database();
        migrate(&mut db).unwrap();
        let first = schema(&db);
        assert!(!first.is_empty());
        assert_eq!(version(&db), MIGRATIONS.len());

        migrate(&mut db).unwrap();
        assert_eq!(schema(&db), first);
        assert_eq!(version(&db), MIGRATIONS.len());
    }

    #[test]
    fn only_missing_migrations_run() {
        let mut db = database();
        let steps = ["CREATE TABLE a (x)", "CREATE TABLE b (x)"];
        apply(&mut db, &steps[..1]).unwrap();
        db.execute("INSERT INTO a VALUES (1)", []).unwrap();
        apply(&mut db, &steps).unwrap();
        assert_eq!(version(&db), 2);
        assert_eq!(count(&db, "a"), 1);
        assert_eq!(count(&db, "b"), 0);
    }

    #[test]
    fn failed_migration_is_rolled_back_and_can_be_retried() {
        let mut db = database();
        let broken = ["CREATE TABLE a (x)", "CREATE TABLE b (x); nonsense;"];
        apply(&mut db, &broken).unwrap_err();
        assert_eq!(version(&db), 1);
        assert_eq!(schema(&db).len(), 1);

        apply(&mut db, &["CREATE TABLE a (x)", "CREATE TABLE b (x)"]).unwrap();
        assert_eq!(version(&db), 2);
    }

    #[test]
    fn newer_schema_is_refused() {
        let mut db = database();
        let newer = MIGRATIONS.len() as u32 + 1;
        db.pragma_update(None, "user_version", newer).unwrap();
        let error = migrate(&mut db).unwrap_err();
        assert!(matches!(error, Error::SchemaTooNew { .. }));
        assert!(schema(&db).is_empty());
    }

    /// Two accounts, each with one message in two folders and a row in every dependent table.
    fn populated() -> Connection {
        let mut db = database();
        migrate(&mut db).unwrap();
        for account in 1..=2 {
            db.execute_batch(&format!(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES ({account}, '{account}@example.com', 'other', 'password', 'imap.example.com', 993,
                     'tls', 'smtp.example.com', 465, 'tls', 'active', 0);
                 INSERT INTO folders (id, account_id, remote_name, display_name)
                 VALUES ({account}0, {account}, 'INBOX', 'Inbox'),
                        ({account}1, {account}, 'Work', 'Work');
                 INSERT INTO messages (id, account_id, gm_msgid, received_at, size)
                 VALUES ({account}, {account}, 77, 0, 1);
                 INSERT INTO placements (folder_id, message_id, uid, received_at)
                 VALUES ({account}0, {account}, 5, 0), ({account}1, {account}, 5, 0);
                 INSERT INTO attachments (message_id, part_path, mime_type)
                 VALUES ({account}, '2', 'image/png');
                 INSERT INTO operations (account_id, kind, payload_json, state, created_at)
                 VALUES ({account}, 'set_seen', '{{\"value\":true}}', 'queued', 0);
                 INSERT INTO operation_targets VALUES ({account}, {account});
                 INSERT INTO departures (operation_id, message_id, folder_id, uid, placement_id)
                 VALUES ({account}, {account}, {account}0, 5, 1);
                 INSERT INTO drafts (account_id, created_at, updated_at) VALUES ({account}, 0, 0);
                 INSERT INTO outbox (account_id, message_id_header, blob_key, state, created_at)
                 VALUES ({account}, '<{account}@example.com>', 'blob', 'queued', 0);
                 INSERT INTO arrivals (message_id) VALUES ({account});
                 INSERT INTO search_index (rowid, subject) VALUES ({account}, 'hello');"
            ))
            .unwrap();
        }
        db
    }

    #[test]
    fn duplicates_are_rejected() {
        let db = populated();
        for duplicate in [
            "INSERT INTO placements (folder_id, message_id, uid, received_at) VALUES (10, 1, 5, 0)",
            "INSERT INTO messages (account_id, gm_msgid, received_at, size) VALUES (1, 77, 0, 1)",
            "INSERT INTO folders (account_id, remote_name, display_name) VALUES (1, 'INBOX', 'x')",
            "UPDATE accounts SET email = '2@EXAMPLE.com' WHERE id = 1",
        ] {
            let error = db.execute(duplicate, []).unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(ErrorCode::ConstraintViolation)
            );
        }
    }

    #[test]
    fn deleting_a_folder_keeps_the_message() {
        let db = populated();
        db.execute("DELETE FROM folders WHERE id = 10", []).unwrap();
        assert_eq!(count(&db, "placements"), 3);
        assert_eq!(count(&db, "messages"), 2);
    }

    /// Databases from before the mark existed can already contain such messages.
    #[test]
    fn existing_orphans_are_marked() {
        let mut db = database();
        apply(&mut db, &MIGRATIONS[..2]).unwrap();
        db.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name)
             VALUES (1, 1, 'INBOX', 'Inbox');
             INSERT INTO messages (id, account_id, received_at, size)
             VALUES (1, 1, 0, 1), (2, 1, 0, 1);
             INSERT INTO placements (folder_id, message_id, uid, received_at) VALUES (1, 1, 1, 0);",
        )
        .unwrap();
        apply(&mut db, &MIGRATIONS[..3]).unwrap();
        let marked = "SELECT CAST(id AS TEXT) FROM messages WHERE maybe_orphaned";
        assert_eq!(strings(&db, marked, 0), ["2"]);
    }

    /// They were not indexed, so they are fetched again. Their files must not be forgotten.
    #[test]
    fn messages_from_before_the_search_are_fetched_again() {
        let mut db = database();
        apply(&mut db, &MIGRATIONS[..4]).unwrap();
        db.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, uidvalidity,
                 highest_modseq, synced_uid_high, backfill_uid_low, last_reconciled_at)
             VALUES (1, 1, 'INBOX', 'Inbox', 7, 8, 9, 1, 10);
             INSERT INTO messages (id, account_id, received_at, size, blob_key)
             VALUES (1, 1, 0, 1, 'file');
             INSERT INTO placements (folder_id, message_id, uid, received_at) VALUES (1, 1, 9, 0);",
        )
        .unwrap();
        migrate(&mut db).unwrap();
        assert_eq!((count(&db, "messages"), count(&db, "placements")), (0, 0));
        assert_eq!(strings(&db, "SELECT blob_key FROM dead_blobs", 0), ["file"]);
        let restarted = "folders WHERE uidvalidity IS NULL AND highest_modseq IS NULL
             AND synced_uid_high = 0 AND backfill_uid_low IS NULL AND last_reconciled_at IS NULL";
        assert_eq!(count(&db, restarted), 1);
    }

    /// Looking for them must not read all messages, because it happens in every sync.
    #[test]
    fn orphans_are_deleted_through_the_index() {
        let mut db = populated();
        let tx = db.transaction().unwrap();
        let remove = |limit| crate::messages::remove_orphans(&tx, 1, limit).unwrap();
        let marked = || -> i64 {
            let query = "SELECT count(*) FROM messages WHERE maybe_orphaned";
            tx.query_row(query, [], |row| row.get(0)).unwrap()
        };
        assert_eq!(remove(10), 0);

        // The message is also in the other folder of the account.
        crate::folders::remove(&tx, 10).unwrap();
        assert_eq!(marked(), 1);
        assert_eq!(remove(10), 0);
        assert_eq!((marked(), count(&tx, "messages")), (0, 2));

        tx.execute("DELETE FROM folders WHERE account_id = 1", [])
            .unwrap();
        assert_eq!(remove(1), 1);
        assert_eq!(remove(1), 0);
        assert_eq!(count(&tx, "messages"), 1);

        let query = "EXPLAIN QUERY PLAN SELECT id FROM messages
                     WHERE account_id = 1 AND maybe_orphaned = 1";
        let plan = strings(&tx, query, 3).join("\n");
        assert!(plan.contains("messages_maybe_orphaned"), "{plan}");
    }

    #[test]
    fn deleting_an_account_removes_only_its_data() {
        let db = populated();
        db.execute("DELETE FROM accounts WHERE id = 1", []).unwrap();
        for (table, left) in [
            ("folders", 2),
            ("messages", 1),
            ("placements", 2),
            ("attachments", 1),
            ("operations", 1),
            ("operation_targets", 1),
            ("departures", 1),
            ("drafts", 1),
            ("outbox", 1),
            ("arrivals", 1),
        ] {
            assert_eq!(count(&db, table), left, "{table}");
        }
        let query = "SELECT CAST(rowid AS TEXT) FROM search_index WHERE search_index MATCH 'hello'";
        assert_eq!(strings(&db, query, 0), ["2"]);
    }

    /// The interface and the keyring refer to rows by ID, so an old ID must never mean a new row.
    #[test]
    fn ids_are_not_reused() {
        let db = populated();
        db.execute("DELETE FROM messages WHERE id = 2", []).unwrap();
        db.execute(
            "INSERT INTO messages (account_id, received_at, size) VALUES (1, 0, 1)",
            [],
        )
        .unwrap();
        assert_eq!(db.last_insert_rowid(), 3);
    }

    /// Deleting a message that was never indexed must not fail or damage the index.
    #[test]
    fn unindexed_messages_can_be_deleted() {
        let db = populated();
        db.execute(
            "INSERT INTO messages (id, account_id, received_at, size) VALUES (9, 1, 0, 1)",
            [],
        )
        .unwrap();
        db.execute("DELETE FROM messages WHERE id = 9", []).unwrap();
        db.execute_batch("INSERT INTO search_index (search_index) VALUES ('integrity-check')")
            .unwrap();
        assert_eq!(count(&db, "messages"), 2);
    }

    /// The plan of a query with these parameters, which decide how it is made.
    fn plan(db: &Connection, query: &str, parameters: &[i64]) -> String {
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {query}")).unwrap();
        let steps = statement
            .query_map(rusqlite::params_from_iter(parameters), |row| row.get(3))
            .unwrap();
        let steps: Vec<String> = steps.collect::<rusqlite::Result<_>>().unwrap();
        steps.join("\n")
    }

    /// The positions are skipped in the index alone, without reading the table or sorting.
    #[test]
    fn message_list_pages_come_from_the_index() {
        use crate::messages::{Order, Rows, page};

        let db = populated();
        for (kind, index) in [
            (Rows::Messages, "placements_by_date"),
            (Rows::Conversations, "placements_latest"),
        ] {
            for (parts, order) in
                (1..=4).flat_map(|parts| [(parts, Order::NewestFirst), (parts, Order::OldestFirst)])
            {
                let query = page(parts, kind, order);
                let mut parameters: Vec<i64> = (0..parts as i64)
                    .flat_map(|part| [10 + part / 2, part % 2])
                    .collect();
                parameters.extend([50, 1000]);
                let plan = plan(&db, &query, &parameters);
                let expected = format!(
                    "SEARCH placements USING COVERING INDEX {index} (folder_id=? AND is_promotion=?)"
                );
                assert_eq!(plan.matches(&expected).count(), parts, "{plan}");
                assert_eq!(plan.matches("SEARCH").count(), parts, "{plan}");
                assert!(!plan.contains("TEMP B-TREE"), "{plan}");
                assert!(!plan.contains("SCAN"), "{plan}");
            }
        }
        for (condition, index) in [
            ("", "placements_unread (folder_id=?)"),
            (
                "AND is_promotion = 0",
                "placements_unread (folder_id=? AND is_promotion=?)",
            ),
        ] {
            let query = format!(
                "SELECT count(*) FROM placements WHERE folder_id = 10 AND seen = 0 {condition}"
            );
            let plan = plan(&db, &query, &[]);
            assert!(plan.contains(&format!("COVERING INDEX {index}")), "{plan}");
        }
        let query =
            "SELECT count(*) FROM folders CROSS JOIN placements ON folder_id = folders.id AND seen = 0
             AND is_promotion = 0 WHERE role = 'inbox'";
        let plan = self::plan(&db, query, &[]);
        let index = "COVERING INDEX placements_unread (folder_id=? AND is_promotion=?)";
        assert!(plan.contains(index), "{plan}");
        let query = "SELECT thread_id FROM messages
             WHERE sender_address = lower('A@x.example') AND kind = 'promotion' AND account_id = 1";
        let plan = self::plan(&db, query, &[]);
        assert!(plan.contains("INDEX messages_promoted_by_sender"), "{plan}");
        let query = "SELECT 1 FROM placements WHERE thread_id = 5 AND is_promotion = 1";
        let plan = self::plan(&db, query, &[]);
        assert!(plan.contains("INDEX placements_promoted"), "{plan}");
    }

    /// Folders that already have messages start with the right count.
    #[test]
    fn existing_messages_are_counted() {
        let mut db = database();
        apply(&mut db, &MIGRATIONS[..7]).unwrap();
        db.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name)
             VALUES (1, 1, 'INBOX', 'Inbox'), (2, 1, 'Empty', 'Empty');
             INSERT INTO messages (id, account_id, received_at, size)
             VALUES (1, 1, 0, 1), (2, 1, 0, 1);
             INSERT INTO placements (folder_id, message_id, uid, received_at)
             VALUES (1, 1, 1, 0), (1, 2, 2, 0);",
        )
        .unwrap();
        apply(&mut db, &MIGRATIONS[..8]).unwrap();
        let counts = "SELECT CAST(message_count AS TEXT) FROM folders ORDER BY id";
        assert_eq!(strings(&db, counts, 0), ["2", "0"]);

        // What was found out about folders before the user could choose is not forgotten.
        apply(&mut db, &MIGRATIONS[..13]).unwrap();
        db.execute("UPDATE folders SET role = 'inbox' WHERE id = 1", [])
            .unwrap();
        apply(&mut db, &MIGRATIONS[..14]).unwrap();
        let roles = "SELECT ifnull(found_role, '') FROM folders ORDER BY id";
        assert_eq!(strings(&db, roles, 0), ["inbox", ""]);

        // Existing messages are not announced as new. The date in the future does not count.
        db.execute_batch(
            "INSERT INTO messages (id, account_id, received_at, size)
             VALUES (11, 1, 5000, 1), (12, 1, 99999999999, 1);
             INSERT INTO placements (folder_id, message_id, uid, received_at)
             VALUES (1, 11, 11, 5000), (1, 12, 12, 99999999999);",
        )
        .unwrap();
        migrate(&mut db).unwrap();
        let until = "SELECT ifnull(CAST(arrived_until AS TEXT), '') FROM folders ORDER BY id";
        assert_eq!(strings(&db, until, 0), ["5000", ""]);
        assert_eq!(count(&db, "arrivals"), 0);
    }

    /// The version that was released before mailing lists could be left.
    #[test]
    fn unsubscriptions_are_added_to_a_database_with_mail() {
        let mut db = database();
        apply(&mut db, &MIGRATIONS[..24]).unwrap();
        db.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name)
             VALUES (1, 1, 'INBOX', 'Inbox');
             INSERT INTO messages (id, account_id, received_at, size, subject)
             VALUES (1, 1, 5, 1, 'kept');
             INSERT INTO placements (folder_id, message_id, uid, received_at) VALUES (1, 1, 1, 5);
             INSERT INTO signatures VALUES (1, '<p>kept</p>', 1, 0);
             INSERT INTO trusted_senders VALUES ('kept@x.example');",
        )
        .unwrap();
        let before = schema(&db);
        apply(&mut db, &MIGRATIONS[..25]).unwrap();
        assert_eq!(version(&db), 25);
        let after = schema(&db);
        assert!(before.iter().all(|entry| after.contains(entry)));
        assert_eq!(strings(&db, "SELECT subject FROM messages", 0), ["kept"]);
        assert_eq!(
            strings(&db, "SELECT html FROM signatures", 0),
            ["<p>kept</p>"]
        );
        for (table, rows) in [
            ("placements", 1),
            ("trusted_senders", 1),
            ("unsubscriptions", 0),
        ] {
            assert_eq!(count(&db, table), rows, "{table}");
        }
        let insert = "INSERT INTO unsubscriptions VALUES (1, 'a@x.example', '', 5, 5)";
        db.execute(insert, []).unwrap();
        db.execute("DELETE FROM accounts", []).unwrap();
        assert_eq!(count(&db, "unsubscriptions"), 0);
    }

    /// Mail as two versions that were released or used before promotions had saved it. Folder 1 is
    /// an inbox.
    fn before_promotions(migrations: usize) -> Connection {
        let mut db = database();
        apply(&mut db, &MIGRATIONS[..migrations]).unwrap();
        db.execute_batch(
            r#"INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, role)
             VALUES (1, 1, 'INBOX', 'Inbox', 'inbox'), (2, 1, 'Work', 'Work', NULL),
                    (3, 1, 'Empty', 'Empty', NULL);
             INSERT INTO messages (id, account_id, thread_id, received_at, size, subject, from_json)
             VALUES (1, 1, 1, 5, 1, 'one', '[{"name":"A","email":"Shop@Store.example"}]'),
                    (2, 1, 1, 6, 1, 'two', '[{"name":"A","email":"a@x.example"},{"name":"B","email":"b@x.example"}]'),
                    (3, 1, 3, 7, 1, 'three', NULL), (4, 1, 4, 8, 1, 'four', '[]'),
                    (5, 1, 5, 9, 1, 'five', 'damaged'), (6, 1, 6, 9, 1, 'six', '[{"name":"A"}]'),
                    (7, 1, 7, 9, 1, 'seven', '{"email":"a@x.example"}'), (8, 1, 8, 9, 1, 'eight', '""');
             INSERT INTO placements (folder_id, message_id, uid, received_at, seen, thread_id, is_latest)
             VALUES (1, 1, 1, 5, 0, 1, 0), (1, 2, 2, 6, 1, 1, 1), (1, 3, 3, 7, 0, 3, 1),
                    (2, 1, 1, 5, 1, 1, 1), (2, 4, 4, 8, 0, 4, 1);
             INSERT INTO arrivals VALUES (3, 0), (1, 1);
             INSERT INTO trusted_senders VALUES ('kept@x.example');"#,
        )
        .unwrap();
        if migrations >= 25 {
            let list = "INSERT INTO unsubscriptions VALUES (1, 'a@x.example', '', 5, 5)";
            db.execute(list, []).unwrap();
        }
        db
    }

    /// Every table with the columns that it has now, and all of its rows.
    fn contents(db: &Connection) -> Vec<(String, Vec<String>)> {
        let tables = strings(
            db,
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'search_index%'
             ORDER BY name",
            0,
        );
        let columns = |table: &str| {
            let names = format!("SELECT quote(name) FROM pragma_table_info('{table}')");
            strings(db, &names, 0).join(", ").replace('\'', "\"")
        };
        let queries = tables.iter().map(|table| {
            let columns: Vec<_> = columns(table)
                .split(", ")
                .map(|column| format!("quote({column})"))
                .collect();
            format!(
                "SELECT {} FROM {table} ORDER BY 1",
                columns.join(" || ',' || ")
            )
        });
        queries
            .map(|query| {
                let rows = strings(db, &query, 0);
                (query, rows)
            })
            .collect()
    }

    #[test]
    fn promotions_are_added_without_losing_anything() {
        for from in [24, 25] {
            let mut db = before_promotions(from);
            let before = contents(&db);
            migrate(&mut db).unwrap();
            for (query, rows) in before {
                assert_eq!(strings(&db, &query, 0), rows, "from {from}: {query}");
            }
            let check = strings(&db, "PRAGMA integrity_check", 0);
            assert_eq!(check, ["ok"], "from {from}");
            assert_eq!(count(&db, "pragma_foreign_key_check"), 0);

            // Everything is where it was, and nothing was sorted.
            assert_eq!(count(&db, "placements WHERE is_promotion <> 0"), 0);
            let unsorted = "messages WHERE kind IS NULL AND kind_rules IS NULL AND is_bulk IS NULL
                AND chosen_promotion IS NULL";
            assert_eq!(count(&db, unsorted), 8);
            assert_eq!(count(&db, "sorted_senders"), 0);
            let counts =
                "SELECT message_count || ' ' || thread_count || ' ' || promotion_count || ' '
                || promotion_thread_count FROM folders ORDER BY id";
            assert_eq!(strings(&db, counts, 0), ["3 2 0 0", "2 2 0 0", "0 0 0 0"]);
            let senders = "SELECT ifnull(sender_address, '') FROM messages ORDER BY id";
            let expected = ["shop@store.example", "", "", "", "", "", "", ""];
            assert_eq!(strings(&db, senders, 0), expected);
            // New messages get the same.
            for (id, address) in (1..).zip(expected) {
                let list = "SELECT from_json FROM messages WHERE id = ?1";
                let list: Option<String> = db.query_row(list, [id], |row| row.get(0)).unwrap();
                let sender = crate::sorting::sender_of(list.as_deref());
                assert_eq!(sender.unwrap_or_default(), address);
            }
            assert_eq!(count(&db, "arrivals WHERE saved_at = 0"), 2);

            // The counts still follow.
            db.execute_batch(
                "UPDATE placements SET is_promotion = 1 WHERE folder_id = 1 AND thread_id = 1;
                 DELETE FROM placements WHERE folder_id = 1 AND message_id = 2;",
            )
            .unwrap();
            assert_eq!(strings(&db, counts, 0)[0], "2 2 1 1", "from {from}");
        }
    }

    /// As if the power had failed at the end, when everything else was done.
    #[test]
    fn an_interrupted_migration_to_promotions_leaves_the_old_version() {
        for from in [24, 25] {
            let mut db = before_promotions(from);
            apply(&mut db, &MIGRATIONS[..25]).unwrap();
            let before = (schema(&db), contents(&db));
            let interrupted = format!("{} nonsense;", MIGRATIONS[25]);
            let mut broken = MIGRATIONS[..25].to_vec();
            broken.push(&interrupted);
            apply(&mut db, &broken).unwrap_err();
            assert_eq!(version(&db), 25);
            assert!((schema(&db), contents(&db)) == before);

            migrate(&mut db).unwrap();
            assert_eq!(version(&db), MIGRATIONS.len());
        }
    }

    #[test]
    fn messages_in_the_outbox_keep_waiting_after_times_are_added() {
        use crate::outbox::{self, Begin, Next, State};

        let mut db = before_promotions(25);
        apply(&mut db, &MIGRATIONS[..27]).unwrap();
        db.execute_batch(
            "INSERT INTO outbox (id, account_id, message_id_header, blob_key, state, subject,
                 attempts, next_attempt_at, may_have_arrived, created_at, changed_at)
             VALUES (1, 1, 'a@x', 'a', 'failed', 'a', 3, NULL, 0, 5, 6),
                    (2, 1, 'b@x', 'b', 'unknown', 'b', 0, NULL, 1, 5, 6),
                    (3, 1, 'c@x', 'c', 'queued', 'c', 2, 500, 0, 5, 6),
                    (4, 1, 'd@x', 'd', 'queued', 'd', 0, NULL, 1, 5, 6),
                    (5, 1, 'e@x', 'e', 'sent', 'e', 0, NULL, 0, 5, 6),
                    (6, 1, 'f@x', 'f', 'uncopied', 'f', 0, NULL, 0, 5, 6);",
        )
        .unwrap();
        let before = (schema(&db), contents(&db));
        let interrupted = format!("{} nonsense;", MIGRATIONS[27]);
        let mut broken = MIGRATIONS[..27].to_vec();
        broken.push(&interrupted);
        apply(&mut db, &broken).unwrap_err();
        assert_eq!(version(&db), 27);
        assert!((schema(&db), contents(&db)) == before);

        migrate(&mut db).unwrap();
        assert_eq!(version(&db), MIGRATIONS.len());
        for (query, rows) in before.1 {
            assert_eq!(strings(&db, &query, 0), rows, "{query}");
        }
        assert_eq!(strings(&db, "PRAGMA integrity_check", 0), ["ok"]);
        assert_eq!(
            count(&db, "outbox WHERE send_at IS NULL AND needs_date = 0"),
            6
        );

        // They were written long ago, which does not make them too late.
        let now = 100 * outbox::LATEST;
        let tx = db.transaction().unwrap();
        let next = |now| match outbox::next(&tx, 1, now, 1000).unwrap() {
            Next::Now(entry) => entry.id,
            other => panic!("{other:?}"),
        };
        assert_eq!((next(400), next(now)), (4, 3));
        outbox::recover(&tx, 1, now).unwrap();
        assert!(!outbox::set_date(&tx, 3, "c", "new", now).unwrap());
        assert_eq!(outbox::begin(&tx, 3, now).unwrap(), Begin::Go);
        assert_eq!(outbox::begin(&tx, 4, now).unwrap(), Begin::Go);
        outbox::retry(&tx, 1, now).unwrap();
        assert_eq!(outbox::begin(&tx, 1, now + now).unwrap(), Begin::Go);
        assert_eq!(outbox::get(&tx, 2).unwrap().unwrap().state, State::Unknown);
    }

    #[test]
    fn templates_are_added_without_losing_anything() {
        let mut db = before_promotions(25);
        apply(&mut db, &MIGRATIONS[..28]).unwrap();
        db.execute_batch(
            "INSERT INTO signatures VALUES (1, '<p>kept</p>', 1, 0);
             INSERT INTO outbox (id, account_id, message_id_header, blob_key, state, subject,
                 attempts, next_attempt_at, may_have_arrived, created_at, changed_at, send_at,
                 needs_date)
             VALUES (1, 1, 'a@x', 'a', 'queued', 'a', 0, NULL, 0, 5, 6, 700, 1);",
        )
        .unwrap();
        let before = (schema(&db), contents(&db));
        let interrupted = format!("{} nonsense;", MIGRATIONS[28]);
        let mut broken = MIGRATIONS[..28].to_vec();
        broken.push(&interrupted);
        apply(&mut db, &broken).unwrap_err();
        assert_eq!(version(&db), 28);
        assert!((schema(&db), contents(&db)) == before);

        migrate(&mut db).unwrap();
        assert_eq!(version(&db), MIGRATIONS.len());
        let after = schema(&db);
        assert!(before.0.iter().all(|entry| after.contains(entry)));
        for (query, rows) in before.1 {
            assert_eq!(strings(&db, &query, 0), rows, "{query}");
        }
        assert_eq!(strings(&db, "PRAGMA integrity_check", 0), ["ok"]);
        assert_eq!(count(&db, "templates"), 0);
        let insert = "INSERT INTO templates (name, html, updated_at) VALUES (?1, '', 0)";
        db.execute(insert, ["a"]).unwrap();
        db.execute("DELETE FROM templates", []).unwrap();
        db.execute(insert, ["a"]).unwrap();
        assert_eq!(
            strings(&db, "SELECT CAST(id AS TEXT) FROM templates", 0),
            ["2"]
        );
        db.execute(insert, [" "]).unwrap_err();
        // They belong to no account.
        db.execute("DELETE FROM accounts", []).unwrap();
        assert_eq!(count(&db, "templates"), 1);
    }

    #[test]
    fn learning_from_habits_is_added_without_losing_anything() {
        let mut db = before_promotions(25);
        apply(&mut db, &MIGRATIONS[..26]).unwrap();
        db.execute_batch(
            "UPDATE messages SET kind = 'other', kind_rules = 1, is_bulk = 1 WHERE id < 4;
             UPDATE messages SET chosen_promotion = 1 WHERE id = 1;
             INSERT INTO sorted_senders VALUES ('shop@store.example', 0);",
        )
        .unwrap();
        let before = (schema(&db), contents(&db));
        let interrupted = format!("{} nonsense;", MIGRATIONS[26]);
        let mut broken = MIGRATIONS[..26].to_vec();
        broken.push(&interrupted);
        apply(&mut db, &broken).unwrap_err();
        assert_eq!(version(&db), 26);
        assert!((schema(&db), contents(&db)) == before);

        migrate(&mut db).unwrap();
        assert_eq!(version(&db), MIGRATIONS.len());
        for (query, rows) in before.1 {
            assert_eq!(strings(&db, &query, 0), rows, "{query}");
        }
        assert_eq!(strings(&db, "PRAGMA integrity_check", 0), ["ok"]);
        for table in ["dealings", "learned_senders", "senders_to_learn"] {
            assert_eq!(count(&db, table), 0, "{table}");
        }
        db.execute(
            "INSERT INTO dealings (message_id, account_id, address, is_look, at)
             VALUES (1, 1, 'shop@store.example', 0, 5)",
            [],
        )
        .unwrap();
        db.execute("DELETE FROM accounts", []).unwrap();
        assert_eq!(count(&db, "dealings"), 0);
    }
}
