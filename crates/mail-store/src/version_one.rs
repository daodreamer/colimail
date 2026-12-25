//! What version 1 has left on the computer (DESIGN.md section 9). The release removes it, because
//! cached mail, logs with subjects and passwords in the keyring are of no use to anybody anymore.
//!
//! The only thing that exists nowhere else are drafts: version 1 never uploaded them. They are the
//! only thing to ask the user about. The keys of wallets were never stored, only which one was
//! connected.
//!
//! Everything here is about exact names. Below the directories of the system, links are never
//! followed. Each step can be interrupted at any point and then starts over, and what is in use waits
//! until the next time.

use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, ErrorCode, OpenFlags, params_from_iter};

use crate::{Error, Result, SecretError, secret::SystemEntries};

const DATABASE: &str = "colimail.db";
/// What SQLite puts next to a database.
const COMPANIONS: [&str; 3] = ["-wal", "-shm", "-journal"];
/// The name that the database gets if the user wants to keep it. Nothing here touches it then.
const KEPT: &str = "colimail-1-drafts";
/// Version 1 was installed under this identifier.
const IDENTIFIER: &str = "com.jiong.colimail";
const LOGS: &str = "logs";

/// The services in the keyring.
const ACCOUNTS: &str = "com.colimail.app";
const LOGIN: &str = "com.colimail.app.auth";
const WALLET: &str = "com.colimail.app.wallet";
/// Every account has these in the keyring, and what does not fit into one entry is split.
const SPLIT: [&str; 3] = ["pwd", "at", "rt"];
const SINGLE: [&str; 2] = ["exp", "email"];
/// Version 1 could leave parts behind when a token became shorter, and this may have been
/// interrupted before. So it does not stop at the first one that is missing.
const USUAL_PARTS: usize = 16;

/// Removes entries of the keyring by service and name. Those that do not exist are no error.
pub trait OldSecrets: Send + Sync {
    /// Returns whether it was there.
    fn remove(&self, service: &str, name: &str) -> std::result::Result<bool, SecretError>;
}

/// The keyring of the operating system.
pub struct SystemSecrets;

impl OldSecrets for SystemSecrets {
    fn remove(&self, service: &str, name: &str) -> std::result::Result<bool, SecretError> {
        SystemEntries::remove(service, name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Windows,
    Macos,
    Linux,
}

impl System {
    pub const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Macos
    } else {
        Self::Linux
    };
}

/// The directories of the system in which applications have their own ones.
#[derive(Clone, Debug)]
pub struct Directories {
    pub home: PathBuf,
    /// Roaming on Windows.
    pub data: PathBuf,
    pub local_data: PathBuf,
}

/// Something in a directory of the system. Only what is below that belongs to version 1.
#[derive(Clone, Debug)]
struct Place {
    base: PathBuf,
    names: Vec<&'static str>,
}

impl Place {
    fn new(base: &Path, names: &[&'static str]) -> Self {
        Self {
            base: base.to_owned(),
            names: names.to_vec(),
        }
    }

    fn path(&self) -> PathBuf {
        let mut path = self.base.clone();
        path.extend(&self.names);
        path
    }

    /// The path for SQLite, which refuses links in all of it with `SQLITE_OPEN_NOFOLLOW`. The
    /// directory of the system may well be behind one, such as a home on another disk. Only what is
    /// below it must not be. SQLite does not look for links on Windows, where the resolved path would
    /// have a form that not everything understands.
    fn path_for_sqlite(&self) -> io::Result<PathBuf> {
        if cfg!(windows) {
            return Ok(self.path());
        }
        let mut path = self.base.canonicalize()?;
        path.extend(&self.names);
        Ok(path)
    }

    /// Whether everything on the way to it is a real directory. A link could lead anywhere.
    fn is_reached_directly(&self) -> bool {
        let mut path = self.base.clone();
        let (_, parents) = self.names.split_last().unwrap_or((&"", &[]));
        parents.iter().all(|name| {
            path.push(name);
            is_directory(&path)
        })
    }

    /// Whether it is a directory itself, and reached without a link.
    fn is_open(&self) -> bool {
        self.is_reached_directly() && is_directory(&self.path())
    }

    /// Removes the directories that are empty now, up to the one of the system.
    fn tidy(&self) {
        let mut path = self.path();
        for _ in &self.names {
            // Fails if there is something in it.
            if !is_directory(&path) || fs::remove_dir(&path).is_err() {
                break;
            }
            path.pop();
        }
    }
}

fn is_directory(path: &Path) -> bool {
    // Junctions of Windows count as links here.
    path.symlink_metadata().is_ok_and(|data| data.is_dir())
}

fn is_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|data| data.is_file())
}

/// What the user has to decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldDrafts {
    /// Unknown if the database cannot be read.
    pub count: Option<u32>,
    /// Where they are.
    pub directory: PathBuf,
}

/// What has come of an attempt to remove everything.
#[derive(Debug, Default)]
pub struct Cleaned {
    /// To ask the user about.
    pub drafts: Option<OldDrafts>,
    /// Version 1 is still running, or something could not be removed. There is nothing that the
    /// user could do: the next start tries again.
    pub problem: Option<Error>,
}

impl Cleaned {
    fn failed(error: Error) -> Self {
        Self {
            drafts: None,
            problem: Some(error),
        }
    }
}

/// What is left of version 1.
pub struct Leftovers {
    /// The directory of the database, and that of the logs. Others may have files there: on Linux,
    /// it is named after the program, which has the same name now.
    data: Place,
    logs: Place,
    /// These only belong to version 1.
    whole: Vec<Place>,
    secrets: Box<dyn OldSecrets>,
}

impl Leftovers {
    pub fn new(system: System, system_dirs: &Directories, secrets: Box<dyn OldSecrets>) -> Self {
        let Directories {
            home,
            data,
            local_data,
        } = system_dirs;
        let (database, logs, whole) = match system {
            System::Windows => (
                Place::new(data, &["Colimail", "Colimail", "data"]),
                Place::new(data, &["Colimail", "data"]),
                vec![Place::new(local_data, &[IDENTIFIER])],
            ),
            System::Macos => {
                let library = |name, file| Place::new(home, &["Library", name, file]);
                (
                    Place::new(data, &["com.Colimail.Colimail"]),
                    Place::new(data, &["Colimail"]),
                    vec![
                        Place::new(data, &[IDENTIFIER]),
                        library("WebKit", IDENTIFIER),
                        library("Caches", IDENTIFIER),
                        library("HTTPStorages", IDENTIFIER),
                        library("HTTPStorages", "com.jiong.colimail.binarycookies"),
                        library("Preferences", "com.jiong.colimail.plist"),
                        library("Saved Application State", "com.jiong.colimail.savedState"),
                    ],
                )
            }
            System::Linux => (
                Place::new(data, &["colimail"]),
                Place::new(data, &["colimail"]),
                vec![
                    Place::new(data, &[IDENTIFIER]),
                    // For links that start with `colimail://`.
                    Place::new(data, &["applications", "colimail-handler.desktop"]),
                ],
            ),
        };
        Self {
            data: database,
            logs,
            whole,
            secrets,
        }
    }

    /// Removes everything but drafts, and says what there is to ask. Call this at every start: if
    /// nothing is left, it only looks at a few names.
    pub fn clean(&self) -> Cleaned {
        // First, because it is the only thing that shows whether version 1 is still running. Then
        // everything has to wait.
        let database = match self.open() {
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::ResourceBusy => {
                return Cleaned::failed(error.into());
            }
            database => database,
        };
        for place in &self.whole {
            if place.is_reached_directly() {
                remove(&place.path());
            }
        }
        self.remove_logs();
        match database {
            Ok(Database::Missing) => Cleaned {
                drafts: None,
                problem: self.remove_database().err(),
            },
            Ok(Database::Unreadable) => self.asking(None),
            Ok(Database::Open(database)) => self.reduce(database),
            Err(error) => Cleaned::failed(error),
        }
    }

    fn asking(&self, count: Option<u32>) -> Cleaned {
        Cleaned {
            drafts: Some(OldDrafts {
                count,
                directory: self.data.path(),
            }),
            problem: None,
        }
    }

    /// Does what the user has decided about the drafts.
    pub fn decide(&self, keeps: bool) -> Result<()> {
        if !self.data.is_open() {
            return Ok(());
        }
        if keeps {
            self.keep()?;
        }
        self.remove_database()
    }

    /// Opens the database if nobody else has it.
    fn open(&self) -> Result<Database> {
        if !self.data.is_open() || !is_file(&self.data.path().join(DATABASE)) {
            return Ok(Database::Missing);
        }
        let path = self.data.path_for_sqlite()?.join(DATABASE);
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let database = Connection::open_with_flags(&path, flags)?;
        database.busy_timeout(Duration::from_secs(1))?;
        // This also moves everything out of the files next to it. It is refused as long as another
        // process has the database open, even if that one does nothing.
        let mode: rusqlite::Result<String> =
            database.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0));
        match mode {
            Ok(mode) if mode == "delete" => Ok(Database::Open(database)),
            Err(error) if is_damaged(&error) => Ok(Database::Unreadable),
            Err(error) if error.sqlite_error_code() != Some(ErrorCode::DatabaseBusy) => {
                Err(error.into())
            }
            _ => Err(io::Error::from(io::ErrorKind::ResourceBusy).into()),
        }
    }

    /// Takes everything out of the database that is not a draft. If there are none, it is removed.
    fn reduce(&self, database: Connection) -> Cleaned {
        let (count, addresses) = match look(&database) {
            Ok(found) => found,
            // Then nobody knows whether there are drafts.
            Err(error) if is_damaged(&error) => return self.asking(None),
            Err(error) => return Cleaned::failed(error.into()),
        };
        // Only the database knows what version 1 has in the keyring, so it is needed until that is
        // gone. Until then there is no question, whose answer could remove it.
        if let Err(error) = self.forget_secrets(&addresses) {
            let _ = keep_tables(&database, &["drafts", "accounts"]);
            return Cleaned::failed(error);
        }
        if count == 0 {
            drop(database);
            return Cleaned {
                drafts: None,
                problem: self.remove_database().err(),
            };
        }
        Cleaned {
            // The disk may be full. That must not keep the user from deleting the drafts.
            problem: keep_tables(&database, &["drafts"]).err().map(Error::from),
            ..self.asking(Some(count))
        }
    }

    fn forget_secrets(&self, addresses: &[String]) -> Result<()> {
        for address in addresses {
            let account = account_name(address);
            for kind in SPLIT {
                let name = format!("{account}:{kind}");
                for part in 0.. {
                    let part_name = format!("{name}:chunk{part}");
                    let was_there = self.secrets.remove(ACCOUNTS, &part_name)?;
                    if !was_there && part >= USUAL_PARTS {
                        break;
                    }
                }
                self.secrets.remove(ACCOUNTS, &format!("{name}:count"))?;
                self.secrets.remove(ACCOUNTS, &name)?;
            }
            for kind in SINGLE {
                let name = format!("{account}:{kind}");
                self.secrets.remove(ACCOUNTS, &name)?;
            }
        }
        self.secrets.remove(LOGIN, "cmvh_config")?;
        self.secrets.remove(WALLET, "active_session")?;
        Ok(())
    }

    fn remove_logs(&self) {
        if !self.logs.is_open() {
            return;
        }
        let directory = self.logs.path();
        // What the user has exported to send it to somebody.
        remove_files(&directory, |name| {
            name.starts_with("colimail_logs_") && name.ends_with(".zip")
        });
        let logs = directory.join(LOGS);
        if is_directory(&logs) {
            remove_files(&logs, |name| {
                name.starts_with("colimail.") && name.ends_with(".log")
            });
            let _ = fs::remove_dir(&logs);
        }
        self.logs.tidy();
    }

    /// Gives the database a name that nothing here touches.
    fn keep(&self) -> Result<()> {
        let directory = self.data.path();
        let path = directory.join(DATABASE);
        if !is_file(&path) {
            return Ok(());
        }
        let names = (1..).map(|number| match number {
            1 => format!("{KEPT}.db"),
            _ => format!("{KEPT}-{number}.db"),
        });
        for name in names {
            let target = directory.join(name);
            // There is one from before if the user has gone back to version 1 for a while.
            if target.symlink_metadata().is_err() {
                fs::rename(&path, target)?;
                break;
            }
        }
        Ok(())
    }

    /// Removes the database with what SQLite may have left next to it, which is no use without it.
    fn remove_database(&self) -> Result<()> {
        if !self.data.is_open() {
            return Ok(());
        }
        let path = self.data.path().join(DATABASE);
        for companion in [""].into_iter().chain(COMPANIONS) {
            let mut name = path.clone().into_os_string();
            name.push(companion);
            match fs::remove_file(name) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
        self.data.tidy();
        Ok(())
    }
}

enum Database {
    Missing,
    Unreadable,
    Open(Connection),
}

fn is_damaged(error: &rusqlite::Error) -> bool {
    let code = error.sqlite_error_code();
    matches!(
        code,
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
    )
}

fn has_table(database: &Connection, name: &str) -> rusqlite::Result<bool> {
    let query = "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)";
    database.query_row(query, [name], |row| row.get(0))
}

/// Returns the number of drafts and the addresses of the accounts.
fn look(database: &Connection) -> rusqlite::Result<(u32, Vec<String>)> {
    let count = if has_table(database, "drafts")? {
        database.query_row("SELECT count(*) FROM drafts", [], |row| row.get(0))?
    } else {
        0
    };
    Ok((count, addresses(database)?))
}

fn addresses(database: &Connection) -> rusqlite::Result<Vec<String>> {
    if !has_table(database, "accounts")? {
        return Ok(Vec::new());
    }
    let mut query = database.prepare("SELECT email FROM accounts")?;
    let rows = query.query_map([], |row| row.get(0))?;
    rows.collect()
}

/// Removes all other tables, and what they had in the file.
fn keep_tables(database: &Connection, kept: &[&str]) -> rusqlite::Result<()> {
    // Otherwise a table with references could not be removed, or would take the drafts with it.
    database.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA temp_store = MEMORY;")?;
    let places = vec!["?"; kept.len()].join(", ");
    let query = format!(
        "SELECT name FROM sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT IN ({places})"
    );
    let others: Vec<String> = database
        .prepare(&query)?
        .query_map(params_from_iter(kept), |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let transaction = database.unchecked_transaction()?;
    for name in others {
        let name = name.replace('"', "\"\"");
        transaction.execute_batch(&format!("DROP TABLE \"{name}\""))?;
    }
    transaction.commit()?;
    // Also if the last attempt was interrupted right before this.
    let unused: i64 = database.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    if unused > 0 {
        database.execute_batch("VACUUM")?;
    }
    Ok(())
}

/// How version 1 named the entries of an account.
fn account_name(address: &str) -> String {
    let mut hasher = DefaultHasher::new();
    address.hash(&mut hasher);
    let hash = format!("{:x}", hasher.finish());
    hash.get(..8).unwrap_or(&hash).to_owned()
}

fn remove_files(directory: &Path, is_ours: impl Fn(&str) -> bool) {
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if is_file && entry.file_name().to_str().is_some_and(&is_ours) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Removes a file or a directory with everything in it, or as much of it as possible. Of a link,
/// only the link itself is removed.
fn remove(path: &Path) {
    if is_directory(path) {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            remove(&entry.path());
        }
        let _ = fs::remove_dir(path);
    } else if path.symlink_metadata().is_ok() {
        // Windows has links that are directories.
        let _ = fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
}

#[cfg(test)]
#[path = "version_one_tests.rs"]
mod tests;
