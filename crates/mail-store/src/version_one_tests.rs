//! All of this happens in temporary directories, with a keyring that only exists here.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use super::*;

const SYSTEMS: [System; 3] = [System::Windows, System::Macos, System::Linux];
const DRAFT: &str = "CANARY-DRAFT";
const CACHED: &str = "CANARY-CACHED-MAIL";

#[derive(Default)]
struct FakeSecrets {
    entries: Mutex<BTreeSet<(String, String)>>,
    /// Fails after so many calls.
    calls_left: Mutex<Option<usize>>,
}

impl FakeSecrets {
    fn put(&self, service: &str, names: &[&str]) {
        let mut entries = self.entries.lock().unwrap();
        entries.extend(names.iter().map(|name| (service.into(), (*name).into())));
    }

    fn left(&self) -> Vec<(String, String)> {
        self.entries.lock().unwrap().iter().cloned().collect()
    }
}

impl OldSecrets for Arc<FakeSecrets> {
    fn remove(&self, service: &str, name: &str) -> std::result::Result<bool, SecretError> {
        if let Some(left) = &mut *self.calls_left.lock().unwrap() {
            if *left == 0 {
                return Err(SecretError::Unavailable("injected".to_owned()));
            }
            *left -= 1;
        }
        let mut entries = self.entries.lock().unwrap();
        Ok(entries.remove(&(service.to_owned(), name.to_owned())))
    }
}

/// A computer on which version 1 was used.
struct Computer {
    dir: tempfile::TempDir,
    /// The same directory, by the name that the system has for it.
    home: PathBuf,
    system: System,
    secrets: Arc<FakeSecrets>,
}

impl Computer {
    fn new(system: System) -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            home: dir.path().to_owned(),
            dir,
            system,
            secrets: Arc::default(),
        }
    }

    fn directories(&self) -> Directories {
        let home = self.home.clone();
        let (data, local_data) = match self.system {
            System::Windows => (home.join("Roaming"), home.join("Local")),
            System::Macos => {
                let data = home.join("Library/Application Support");
                (data.clone(), data)
            }
            System::Linux => (home.join(".local/share"), home.join(".local/share")),
        };
        Directories {
            home,
            data,
            local_data,
        }
    }

    fn leftovers(&self) -> Leftovers {
        let secrets = Box::new(Arc::clone(&self.secrets));
        Leftovers::new(self.system, &self.directories(), secrets)
    }

    /// Where version 1 had its database, according to its library.
    fn data(&self) -> PathBuf {
        let data = self.directories().data;
        match self.system {
            System::Windows => data.join("Colimail").join("Colimail").join("data"),
            System::Macos => data.join("com.Colimail.Colimail"),
            System::Linux => data.join("colimail"),
        }
    }

    fn logs(&self) -> PathBuf {
        let data = self.directories().data;
        match self.system {
            System::Windows => data.join("Colimail").join("data"),
            System::Macos => data.join("Colimail"),
            System::Linux => data.join("colimail"),
        }
    }

    fn put(&self, path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    /// The tables that matter, as version 1 creates them.
    fn database(&self, drafts: usize) -> Connection {
        fs::create_dir_all(self.data()).unwrap();
        let database = Connection::open(self.data().join(DATABASE)).unwrap();
        database
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA foreign_keys = ON;
                 CREATE TABLE accounts (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE);
                 CREATE TABLE emails (
                     id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL, body TEXT,
                     FOREIGN KEY(account_id) REFERENCES accounts(id) ON DELETE CASCADE);
                 CREATE INDEX idx_emails ON emails(account_id);
                 CREATE TABLE attachments (
                     id INTEGER PRIMARY KEY, email_id INTEGER NOT NULL, data BLOB NOT NULL,
                     FOREIGN KEY(email_id) REFERENCES emails(id) ON DELETE CASCADE);
                 CREATE TABLE drafts (
                     id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL, body TEXT NOT NULL,
                     FOREIGN KEY(account_id) REFERENCES accounts(id) ON DELETE CASCADE);
                 CREATE TABLE cmvh_verification_cache (
                     id INTEGER PRIMARY KEY AUTOINCREMENT, signature TEXT NOT NULL);
                 INSERT INTO cmvh_verification_cache (signature) VALUES ('x');
                 INSERT INTO accounts VALUES (1, 'user@example.com'), (2, 'other@example.org');",
            )
            .unwrap();
        let body = CACHED.repeat(500);
        for id in 1..=20 {
            let query = "INSERT INTO emails VALUES (?1, 1, ?2)";
            database.execute(query, (id, &body)).unwrap();
            let query = "INSERT INTO attachments VALUES (?1, ?1, ?2)";
            database.execute(query, (id, body.as_bytes())).unwrap();
        }
        for _ in 0..drafts {
            let query = "INSERT INTO drafts (account_id, body) VALUES (1, ?1)";
            database.execute(query, [DRAFT]).unwrap();
        }
        database
    }

    fn secrets(&self) {
        self.secrets.put(
            "com.colimail.app",
            &[
                "84e0d9c2:pwd",
                "84e0d9c2:exp",
                "84e0d9c2:email",
                "b0bc5a07:email",
                "b0bc5a07:rt",
                // It once had three parts, and then two.
                "b0bc5a07:at:count",
                "b0bc5a07:at:chunk0",
                "b0bc5a07:at:chunk1",
                "b0bc5a07:at:chunk2",
            ],
        );
        self.secrets
            .put("com.colimail.app.auth", &["cmvh_config", "somebody else"]);
        self.secrets
            .put("com.colimail.app.wallet", &["active_session"]);
        self.secrets
            .put("com.colimail.desktop", &["1234.data-key", "84e0d9c2:pwd"]);
        self.secrets.put("other", &["84e0d9c2:pwd"]);
    }

    /// Everything that version 1 leaves behind.
    fn used(system: System, drafts: usize) -> Self {
        let computer = Self::new(system);
        drop(computer.database(drafts));
        computer.secrets();
        computer.put(&computer.logs().join("logs/colimail.2026-12-24.log"));
        computer.put(&computer.logs().join("colimail_logs_20261224_120000.zip"));
        for path in computer.only_version_one() {
            computer.put(&path);
        }
        computer
    }

    fn only_version_one(&self) -> Vec<PathBuf> {
        let Directories {
            home,
            data,
            local_data,
        } = self.directories();
        let id = "com.jiong.colimail";
        match self.system {
            System::Windows => vec![local_data.join(id).join("EBWebView/Default/History")],
            System::Macos => {
                let library = home.join("Library");
                vec![
                    library.join("WebKit").join(id).join("WebsiteData/a"),
                    library.join("Caches").join(id).join("a/b"),
                    library.join("Preferences").join(format!("{id}.plist")),
                ]
            }
            System::Linux => vec![
                data.join(id).join("localstorage/a"),
                data.join("applications/colimail-handler.desktop"),
            ],
        }
    }

    /// Things with similar names that belong to somebody else.
    fn neighbours(&self) -> Vec<PathBuf> {
        let Directories {
            home,
            data,
            local_data,
        } = self.directories();
        let mut paths = vec![
            data.join("com.colimail.desktop/mail.db"),
            data.join("com.jiong.colimail.v2dev/mail.db"),
            local_data.join("com.colimail.desktop/EBWebView/Default/History"),
            local_data.join("com.jiong.colimail.v2dev/EBWebView/Default/History"),
            home.join("Documents/colimail.db"),
            self.data().join("mine.txt"),
            self.logs().join("colimail_logs.txt"),
            self.logs().join("logs/other.log"),
        ];
        if self.system == System::Linux {
            paths.push(data.join("applications/colimail.desktop"));
        }
        for path in &paths {
            self.put(path);
        }
        paths
    }

    fn files(&self) -> Vec<PathBuf> {
        fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if is_directory(&path) {
                    collect(&path, files);
                } else {
                    files.push(path);
                }
            }
        }
        let mut files = Vec::new();
        collect(self.dir.path(), &mut files);
        files.sort();
        files
    }

    fn contains(&self, text: &str) -> bool {
        self.files().iter().any(|path| {
            let content = fs::read(path).unwrap();
            content.windows(text.len()).any(|at| at == text.as_bytes())
        })
    }
}

fn foreign_secrets() -> Vec<(String, String)> {
    [
        ("com.colimail.app.auth", "somebody else"),
        ("com.colimail.desktop", "1234.data-key"),
        ("com.colimail.desktop", "84e0d9c2:pwd"),
        ("other", "84e0d9c2:pwd"),
    ]
    .map(|(service, name)| (service.to_owned(), name.to_owned()))
    .to_vec()
}

#[test]
fn everything_of_version_one_is_removed_and_nothing_else() {
    for system in SYSTEMS {
        let computer = Computer::used(system, 0);
        let mut neighbours = computer.neighbours();
        neighbours.sort();
        for _ in 0..2 {
            let cleaned = computer.leftovers().clean();
            assert!(cleaned.problem.is_none(), "{system:?} {cleaned:?}");
            assert_eq!(cleaned.drafts, None, "{system:?}");
            assert_eq!(computer.files(), neighbours, "{system:?}");
            assert_eq!(computer.secrets.left(), foreign_secrets(), "{system:?}");
        }
    }
}

#[test]
fn no_empty_directories_are_left() {
    let computer = Computer::used(System::Windows, 0);
    computer.leftovers().clean();
    let data = computer.directories().data;
    assert_eq!(fs::read_dir(data).unwrap().count(), 0);
}

#[test]
fn a_computer_without_version_one_is_not_changed() {
    for system in SYSTEMS {
        let computer = Computer::new(system);
        let cleaned = computer.leftovers().clean();
        assert!(cleaned.problem.is_none() && cleaned.drafts.is_none());
        computer.leftovers().decide(true).unwrap();
        computer.leftovers().decide(false).unwrap();
        assert_eq!(fs::read_dir(computer.dir.path()).unwrap().count(), 0);
        // Not even the keyring is asked, which could show a question of the system.
        *computer.secrets.calls_left.lock().unwrap() = Some(0);
        assert!(computer.leftovers().clean().problem.is_none());
    }
}

#[test]
fn drafts_stay_until_the_user_decides() {
    for keeps in [true, false] {
        let computer = Computer::used(System::Windows, 3);
        assert!(computer.contains(CACHED));
        // The question comes again until there is an answer.
        for _ in 0..2 {
            let cleaned = computer.leftovers().clean();
            assert!(cleaned.problem.is_none(), "{cleaned:?}");
            let drafts = cleaned.drafts.unwrap();
            assert_eq!(drafts.count, Some(3));
            assert_eq!(drafts.directory, computer.data());
            // The rest is gone already.
            assert_eq!(computer.files(), [computer.data().join(DATABASE)]);
            assert!(!computer.contains(CACHED) && !computer.contains("user@example.com"));
            assert_eq!(computer.secrets.left(), foreign_secrets());
        }
        computer.leftovers().decide(keeps).unwrap();
        // It is not asked again.
        assert_eq!(computer.leftovers().clean().drafts, None);
        if keeps {
            let kept = computer.data().join("colimail-1-drafts.db");
            assert_eq!(computer.files(), [kept.as_path()]);
            let database = Connection::open(kept).unwrap();
            let query = "SELECT count(*) FROM drafts WHERE body = ?1 AND account_id = 1";
            let count: u32 = database
                .query_row(query, [DRAFT], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 3);
        } else {
            assert!(computer.files().is_empty());
        }
    }
}

#[test]
fn drafts_that_were_kept_are_never_replaced() {
    let computer = Computer::new(System::Linux);
    for (round, name) in ["colimail-1-drafts.db", "colimail-1-drafts-2.db"]
        .into_iter()
        .enumerate()
    {
        drop(computer.database(round + 1));
        computer.leftovers().clean();
        computer.leftovers().decide(true).unwrap();
        assert!(computer.data().join(name).exists());
    }
    assert_eq!(computer.files().len(), 2);
}

#[test]
fn an_interruption_does_not_matter() {
    // The keyring can fail at any call, and the process can end there.
    for calls in (0..250).step_by(9) {
        let computer = Computer::used(System::Windows, 1);
        *computer.secrets.calls_left.lock().unwrap() = Some(calls);
        let cleaned = computer.leftovers().clean();
        if cleaned.problem.is_none() {
            assert!(calls > 100, "{calls}");
            return;
        }
        // Nobody is asked yet, because the answer could remove what is still needed.
        assert_eq!(cleaned.drafts, None);
        assert!(!computer.contains(CACHED) && computer.contains(DRAFT));

        *computer.secrets.calls_left.lock().unwrap() = None;
        let cleaned = computer.leftovers().clean();
        assert!(cleaned.problem.is_none(), "{cleaned:?}");
        assert_eq!(cleaned.drafts.unwrap().count, Some(1));
        assert_eq!(computer.secrets.left(), foreign_secrets());
        assert!(!computer.contains("user@example.com"));
    }
    panic!("it never worked");
}

#[test]
fn what_was_left_of_an_interrupted_removal_goes_as_well() {
    let computer = Computer::new(System::Windows);
    for companion in COMPANIONS {
        computer.put(&computer.data().join(format!("{DATABASE}{companion}")));
    }
    assert!(computer.leftovers().clean().problem.is_none());
    assert!(computer.files().is_empty());

    // The tables are gone, but the file still has their content.
    let database = computer.database(1);
    database
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE attachments; DROP TABLE emails;")
        .unwrap();
    drop(database);
    assert!(computer.contains(CACHED));
    assert_eq!(computer.leftovers().clean().drafts.unwrap().count, Some(1));
    assert!(!computer.contains(CACHED));
}

#[test]
fn nothing_happens_while_version_one_is_running() {
    let computer = Computer::used(System::Windows, 1);
    let running = Connection::open(computer.data().join(DATABASE)).unwrap();
    let count: u32 = running
        .query_row("SELECT count(*) FROM emails", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 20);
    let before = computer.files().len();
    let secrets = computer.secrets.left();
    let cleaned = computer.leftovers().clean();
    assert!(cleaned.problem.is_some() && cleaned.drafts.is_none());
    assert!(computer.files().len() >= before);
    assert_eq!(computer.secrets.left(), secrets);
    drop(running);
    assert_eq!(computer.leftovers().clean().drafts.unwrap().count, Some(1));
}

#[test]
fn a_database_that_cannot_be_read_is_asked_about() {
    for keeps in [true, false] {
        let computer = Computer::used(System::Windows, 1);
        let path = computer.data().join(DATABASE);
        fs::write(&path, "not a database".repeat(1000)).unwrap();
        let cleaned = computer.leftovers().clean();
        assert_eq!(cleaned.drafts.unwrap().count, None);
        assert_eq!(computer.files(), [path.as_path()]);
        computer.leftovers().decide(keeps).unwrap();
        assert_eq!(computer.files().len(), usize::from(keeps));
        assert_eq!(computer.leftovers().clean().drafts, None);
    }
}

#[test]
fn a_file_in_use_is_removed_later() {
    let computer = Computer::used(System::Windows, 0);
    let path = computer.only_version_one().remove(0);
    // Nothing keeps other systems from deleting a file that is open.
    #[cfg(windows)]
    let in_use = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = fs::File::options();
        options.read(true).share_mode(1).open(&path).unwrap()
    };
    computer.leftovers().clean();
    assert_eq!(path.exists(), cfg!(windows));
    #[cfg(windows)]
    drop(in_use);
    computer.leftovers().clean();
    assert!(computer.files().is_empty());
}

/// Creates a link to a directory as any user can.
fn link(target: &Path, path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, path).unwrap();
    #[cfg(windows)]
    {
        // This command takes a slash for an option.
        let [path, target] = [path, target].map(|path| path.components().collect::<PathBuf>());
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([path, target])
            .stdout(std::process::Stdio::null())
            .status();
        assert!(status.unwrap().success());
    }
}

#[test]
fn links_are_not_followed() {
    let elsewhere = tempfile::tempdir().unwrap();
    let files = [
        "colimail.db",
        "logs/colimail.1.log",
        "data/colimail.db",
        "a",
    ];
    for file in files {
        let path = elsewhere.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    let is_untouched = || {
        files
            .iter()
            .all(|file| fs::read(elsewhere.path().join(file)).is_ok_and(|text| text == b"x"))
    };

    // Inside of what is removed.
    let computer = Computer::used(System::Windows, 0);
    let inside = computer.directories().local_data.join(IDENTIFIER);
    link(elsewhere.path(), &inside.join("link"));
    let cleaned = computer.leftovers().clean();
    assert!(cleaned.problem.is_none());
    assert!(!inside.exists() && is_untouched());

    // On the way to it, and instead of it.
    let data = |computer: &Computer| computer.directories().data;
    for path in ["Colimail", "Colimail/Colimail", "Colimail/data"] {
        let computer = Computer::new(System::Windows);
        link(elsewhere.path(), &data(&computer).join(path));
        let cleaned = computer.leftovers().clean();
        assert_eq!(cleaned.drafts, None, "{path}");
        computer.leftovers().decide(false).unwrap();
        assert!(is_untouched(), "{path}");
        assert!(data(&computer).join(path).symlink_metadata().is_ok());
    }
    let computer = Computer::new(System::Windows);
    let logs = data(&computer).join("Colimail/data/logs");
    link(&elsewhere.path().join("logs"), &logs);
    computer.leftovers().clean();
    assert!(is_untouched());
}

/// Like `/home` on some distributions of Linux, or a home that was moved to another disk.
#[test]
fn a_home_behind_a_link_is_cleaned_as_well() {
    for system in SYSTEMS {
        let mut computer = Computer::used(system, 1);
        let elsewhere = tempfile::tempdir().unwrap();
        computer.home = elsewhere.path().join("home");
        link(computer.dir.path(), &computer.home);

        let cleaned = computer.leftovers().clean();
        assert!(cleaned.problem.is_none(), "{system:?} {cleaned:?}");
        let drafts = cleaned.drafts.unwrap();
        assert_eq!(drafts.count, Some(1), "{system:?}");
        // The name that the user knows.
        assert_eq!(drafts.directory, computer.data(), "{system:?}");
        assert!(!computer.contains(CACHED), "{system:?}");
        assert_eq!(computer.secrets.left(), foreign_secrets(), "{system:?}");
        computer.leftovers().decide(false).unwrap();
        assert!(computer.files().is_empty(), "{system:?}");
        assert!(is_directory(computer.dir.path()) && !is_directory(&computer.home));
    }
}

#[test]
fn accounts_have_the_names_that_version_one_gave_them() {
    // Computed with another implementation of SipHash-1-3.
    assert_eq!(account_name("user@example.com"), "84e0d9c2");
    assert_eq!(account_name("other@example.org"), "b0bc5a07");
}

/// Run with `cargo test -p mail-store -- --ignored`. The service is not one of version 1.
#[test]
#[ignore = "writes to the keyring of the operating system"]
fn entries_of_the_system_are_removed_by_name() {
    use crate::SecretStore as _;

    let service = "com.colimail.v2dev.test";
    let dir = tempfile::tempdir().unwrap();
    let store = crate::KeyringSecretStore::open(service, dir.path()).unwrap();
    store.set("old", b"x").unwrap();
    let name = format!("{}.old", crate::data_dir::profile_id(dir.path()).unwrap());
    assert!(SystemSecrets.remove(service, &name).unwrap());
    assert!(!SystemSecrets.remove(service, &name).unwrap());
    assert!(store.get("old").unwrap().is_none());
}
