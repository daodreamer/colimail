//! Checks that the bundled SQLCipher build provides what the storage layer relies on:
//! whole-file encryption, rejection of wrong keys, and FTS5.

use std::{fs, path::Path};

use rusqlite::{Connection, ErrorCode, Result};
use tempfile::TempDir;

const KEY: [u8; 32] = [0x5a; 32];
const WRONG_KEY: [u8; 32] = [0xa5; 32];

const SUBJECT: &str = "zanzibarquarterly";
const CHINESE: &str = "中文邮件";
/// `CHINESE` split into bigrams, as described in section 6 of DESIGN.md.
const CHINESE_BIGRAMS: &str = "中文 文邮 邮件 件";

/// Opens a database, with a raw 256-bit key if one is given.
fn open(path: &Path, key: Option<[u8; 32]>) -> Result<Connection> {
    let db = Connection::open(path)?;
    if let Some(key) = key {
        let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        db.pragma_update(None, "key", format!("x'{hex}'"))?;
    }
    Ok(db)
}

/// Writes sample data in WAL mode and returns the open connection, so that the WAL still exists.
fn create(path: &Path, key: Option<[u8; 32]>) -> Result<Connection> {
    let db = open(path, key)?;
    db.pragma_update(None, "journal_mode", "wal")?;
    db.execute_batch(
        "CREATE TABLE messages (id INTEGER PRIMARY KEY, subject TEXT NOT NULL, body TEXT NOT NULL);
         CREATE VIRTUAL TABLE search_index USING fts5(subject, body);",
    )?;
    db.execute(
        "INSERT INTO messages (id, subject, body) VALUES (1, ?1, ?2)",
        [SUBJECT, CHINESE],
    )?;
    db.execute(
        "INSERT INTO search_index (rowid, subject, body) VALUES (1, ?1, ?2)",
        [SUBJECT, CHINESE_BIGRAMS],
    )?;
    Ok(db)
}

fn search(db: &Connection, query: &str) -> Result<Vec<i64>> {
    db.prepare("SELECT rowid FROM search_index WHERE search_index MATCH ?1")?
        .query_map([query], |row| row.get(0))?
        .collect()
}

/// Returns the known plaintexts found in the database file, its WAL, or its shared memory file.
fn plaintext_in_files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = fs::read(&path).unwrap();
        for text in ["SQLite format 3", "CREATE TABLE", SUBJECT, CHINESE, "文邮"] {
            if bytes.windows(text.len()).any(|w| w == text.as_bytes()) {
                found.push(format!("{text} in {:?}", path.file_name().unwrap()));
            }
        }
    }
    found
}

/// Otherwise several threads that are the first to open databases can find SQLCipher half initialized,
/// and `PRAGMA key` fails now and then (D-119). `.cargo/config.toml` sets this.
#[test]
fn sqlcipher_is_ready_before_any_thread_can_use_it() {
    let db = Connection::open_in_memory().unwrap();
    let query = "SELECT sqlite_compileoption_used('EXTRA_INIT_MUTEXED=sqlcipher_extra_init')";
    let is_used: bool = db.query_row(query, [], |row| row.get(0)).unwrap();
    assert!(is_used, "LIBSQLITE3_FLAGS was not set for the build");
}

#[test]
fn build_is_sqlcipher_and_keeps_temporary_data_in_memory() {
    let db = Connection::open_in_memory().unwrap();
    // Plain SQLite silently ignores `PRAGMA key`, so this is what proves encryption is available.
    let version: String = db
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .unwrap();
    assert!(!version.is_empty());

    // 2 = in memory by default, 3 = always in memory. Otherwise sorting can spill to disk.
    let temp_store: i64 = db
        .query_row(
            "SELECT CASE WHEN sqlite_compileoption_used('TEMP_STORE=2') THEN 2
                         WHEN sqlite_compileoption_used('TEMP_STORE=3') THEN 3 ELSE 0 END",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(temp_store >= 2, "temporary data may be written to disk");
}

#[test]
fn data_and_search_survive_reopening() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("mail.db");
    create(&path, Some(KEY)).unwrap().close().unwrap();

    let db = open(&path, Some(KEY)).unwrap();
    let row: (String, String) = db
        .query_row("SELECT subject, body FROM messages", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(row, (SUBJECT.to_owned(), CHINESE.to_owned()));

    assert_eq!(search(&db, SUBJECT).unwrap(), [1]);
    assert_eq!(search(&db, "zanzi*").unwrap(), [1], "prefix");
    assert_eq!(search(&db, "\"文邮 邮件\"").unwrap(), [1], "phrase");
    assert_eq!(search(&db, "件*").unwrap(), [1], "single character");
    assert!(search(&db, "\"邮件 文邮\"").unwrap().is_empty(), "order");
    assert!(search(&db, "absent").unwrap().is_empty());
}

#[test]
fn wrong_or_missing_key_is_rejected() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("mail.db");
    create(&path, Some(KEY)).unwrap().close().unwrap();

    for key in [Some(WRONG_KEY), None] {
        let error = open(&path, key)
            .and_then(|db| {
                db.query_row("SELECT count(*) FROM messages", [], |row| {
                    row.get::<_, i64>(0)
                })
            })
            .unwrap_err();
        assert_eq!(error.sqlite_error_code(), Some(ErrorCode::NotADatabase));
    }
}

#[test]
fn files_contain_no_plaintext() {
    // An unencrypted database shows that the scan finds plaintext when it is there.
    let plain = TempDir::new().unwrap();
    let db = create(&plain.path().join("mail.db"), None).unwrap();
    assert!(plaintext_in_files(plain.path()).len() >= 5);
    drop(db);

    let encrypted = TempDir::new().unwrap();
    let path = encrypted.path().join("mail.db");
    let db = create(&path, Some(KEY)).unwrap();
    assert!(fs::metadata(path.with_extension("db-wal")).unwrap().len() > 0);
    assert_eq!(plaintext_in_files(encrypted.path()), [""; 0], "with WAL");

    db.close().unwrap();
    assert_eq!(plaintext_in_files(encrypted.path()), [""; 0], "closed");
}
