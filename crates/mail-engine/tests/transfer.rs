//! Copying all data to the released application.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use mail_engine::{
    Accounts, Credentials, Error, MemorySecretStore, OAuthClients, PasswordAccount, Provider,
    SecretStore, Store,
    gate::{self, Gate},
    preset,
    secrecy::ExposeSecret,
    transfer,
};
use mail_store::{Secret, SecretError, USER_SESSION};
use tempfile::TempDir;

const PASSWORD: &str = "a master password";
/// Of the user of Colimail itself.
const SESSION: &[u8] = b"the session";

struct Place {
    root: TempDir,
    old: Arc<MemorySecretStore>,
}

async fn open(dir: &Path, secrets: &Arc<MemorySecretStore>, password: Option<&str>) -> Opened {
    let secrets = Arc::clone(secrets) as Arc<dyn SecretStore>;
    let gate = Gate::new(dir.to_owned(), secrets).await.unwrap();
    if let Some(password) = password {
        gate.unlock(password.into(), async |_| Ok(()))
            .await
            .unwrap();
    }
    let vault = gate.vault().unwrap();
    gate::open(vault, OAuthClients::default()).await.unwrap()
}

type Opened = (Arc<Store>, Accounts);

/// Data with two accounts, one of which was removed again, and a file in a directory.
async fn place(password: Option<&str>) -> Place {
    let place = Place {
        root: tempfile::tempdir().unwrap(),
        old: Arc::default(),
    };
    let from = place.root.path().join("from");
    let secrets = Arc::clone(&place.old) as Arc<dyn SecretStore>;
    let gate = Gate::new(from.clone(), secrets).await.unwrap();
    let vault = gate.vault().unwrap();
    let (store, accounts) = gate::open(vault, OAuthClients::default()).await.unwrap();
    let (imap, smtp) = preset(Provider::Gmx).unwrap();
    for number in 1..=2 {
        let email = format!("{number}@gmx.net");
        let (imap, smtp) = (imap.clone(), smtp.clone());
        let account = PasswordAccount::new(Provider::Gmx, &email, None, None, imap, smtp);
        let login = format!("login {number}").into();
        accounts
            .add_password(account.unwrap(), &login)
            .await
            .unwrap();
    }
    accounts.remove(1).await.unwrap();
    gate.vault().unwrap().set(USER_SESSION, SESSION).unwrap();
    if let Some(password) = password {
        gate.set_password(&accounts, password.into()).await.unwrap();
    }
    store.close();
    for (file, text) in [
        ("blobs/aa/one", "blob"),
        ("language", "zh"),
        ("new-file", "x"),
        ("profile-id", "id"),
    ] {
        let file = from.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    for left_out in [
        "logs/a.log",
        "opened/2/a.pdf",
        "saving/0123456789abcdef",
        "instance.address",
        "instance.lock",
    ] {
        let file = from.join(left_out);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "private").unwrap();
    }
    place
}

/// All files with their content.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_dir() {
            let inner = files(&entry.path()).into_iter();
            found.extend(inner.map(|(file, content)| (format!("{name}/{file}"), content)));
        } else {
            found.insert(name, fs::read(entry.path()).unwrap());
        }
    }
    found
}

async fn copy(
    place: &Place,
    new: Arc<dyn SecretStore>,
    password: Option<&str>,
) -> Result<(), Error> {
    let from = place.root.path().join("from");
    let to = place.root.path().join("a/to");
    let old = Arc::clone(&place.old) as Arc<dyn SecretStore>;
    transfer::copy(from, to, old, new, async |gate| match password {
        Some(password) => gate.unlock(password.into(), async |_| Ok(())).await,
        None => Ok(()),
    })
    .await
}

async fn read_session(
    dir: &Path,
    secrets: &Arc<MemorySecretStore>,
    password: Option<&str>,
) -> Vec<u8> {
    let secrets = Arc::clone(secrets) as Arc<dyn SecretStore>;
    let gate = Gate::new(dir.to_owned(), secrets).await.unwrap();
    if let Some(password) = password {
        let unlock = gate.unlock(password.into(), async |_| Ok(()));
        unlock.await.unwrap();
    }
    let session = gate.vault().unwrap().get(USER_SESSION).unwrap().unwrap();
    session.expose().to_vec()
}

async fn check_login(accounts: &Accounts) {
    let list = accounts.list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].email, "2@gmx.net");
    let credentials = accounts.credentials(list[0].id).await.unwrap();
    let Credentials::Password(password) = credentials else {
        panic!("another kind of login");
    };
    assert_eq!(password.expose_secret(), "login 2");
}

#[tokio::test]
async fn the_copy_has_everything_and_the_original_stays() {
    for password in [None, Some(PASSWORD)] {
        let place = place(password).await;
        let (from, to) = (
            place.root.path().join("from"),
            place.root.path().join("a/to"),
        );
        // An empty directory is as good as none.
        fs::create_dir_all(&to).unwrap();
        let before = files(&from);
        let new = Arc::new(MemorySecretStore::default());
        copy(&place, Arc::clone(&new) as _, password).await.unwrap();

        assert_eq!(files(&from), before);
        let copied = files(&to);
        for file in ["blobs/aa/one", "language", "new-file", "profile-id"] {
            assert_eq!(copied[file], before[file], "{file}");
        }
        assert_eq!(copied.contains_key("master-key"), password.is_some());
        assert!(copied.values().all(|content| content != b"private"));
        assert!(!copied.contains_key("unfinished-copy"));
        assert_eq!(
            fs::read_dir(place.root.path().join("a")).unwrap().count(),
            1
        );
        // The login of the deleted account was not in the old keyring either.
        assert_eq!(new.get("data-key").unwrap().is_some(), password.is_none());

        // Also the session of the user, and it is as readable as before.
        let session = new.get(USER_SESSION).unwrap().unwrap();
        assert_eq!(session.expose() == SESSION, password.is_none());
        assert_eq!(read_session(&to, &new, password).await, SESSION);

        // From here on, the two do not depend on each other.
        let (store, accounts) = open(&to, &new, password).await;
        check_login(&accounts).await;
        let id = accounts.list().await.unwrap()[0].id;
        accounts.remove(id).await.unwrap();
        store.close();
        let (store, accounts) = open(&from, &place.old, password).await;
        check_login(&accounts).await;
        store.close();
    }
}

#[tokio::test]
async fn nothing_is_overwritten_or_copied_while_it_is_used() {
    let place = place(None).await;
    let new = || Arc::new(MemorySecretStore::default()) as Arc<dyn SecretStore>;
    let (from, to) = (
        place.root.path().join("from"),
        place.root.path().join("a/to"),
    );

    for name in ["instance.lock", "outbox.lock"] {
        let lock = File::create(from.join(name)).unwrap();
        lock.lock().unwrap();
        let error = copy(&place, new(), None).await.unwrap_err();
        assert!(matches!(error, Error::OtherInstance), "{error}");
        assert!(!to.exists());
    }

    let other = to.join("other");
    fs::create_dir_all(&to).unwrap();
    fs::write(&other, "other").unwrap();
    let error = copy(&place, new(), None).await.unwrap_err();
    assert!(matches!(error, Error::TransferTargetInUse), "{error}");
    assert_eq!(files(&to).len(), 1);
    fs::remove_file(&other).unwrap();

    // Something that looks like an unfinished copy, but is none.
    let unfinished = place.root.path().join("a/to.unfinished/mine");
    fs::create_dir_all(unfinished.parent().unwrap()).unwrap();
    fs::write(&unfinished, "mine").unwrap();
    let error = copy(&place, new(), None).await.unwrap_err();
    assert!(matches!(error, Error::TransferTargetInUse), "{error}");
    assert!(unfinished.exists());

    let old = Arc::clone(&place.old) as Arc<dyn SecretStore>;
    let into_itself = transfer::copy(from.clone(), from.join("to"), old, new(), async |_| Ok(()));
    let error = into_itself.await.unwrap_err();
    assert!(matches!(error, Error::TransferTargetInUse), "{error}");
}

/// Fails after a number of changes.
struct Unreliable {
    secrets: MemorySecretStore,
    left: AtomicUsize,
}

impl Unreliable {
    fn step(&self) -> Result<(), SecretError> {
        let step = |left: usize| left.checked_sub(1);
        let step = self
            .left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, step);
        step.map(drop)
            .map_err(|_| SecretError::Failed("a test".to_owned()))
    }
}

impl SecretStore for Unreliable {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        self.secrets.get(name)
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        self.step()?;
        self.secrets.set(name, value)
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.step()?;
        self.secrets.delete(name)
    }
}

#[tokio::test]
async fn an_interrupted_copy_never_looks_complete() {
    let place = place(None).await;
    let to = place.root.path().join("a/to");
    for steps in 0..3 {
        let new = Unreliable {
            secrets: MemorySecretStore::default(),
            left: AtomicUsize::new(steps),
        };
        copy(&place, Arc::new(new), None).await.unwrap_err();
        assert!(!to.exists(), "after {steps} steps");
    }
    // Nobody has entered the password.
    let new = Arc::new(MemorySecretStore::default());
    copy(&place, Arc::clone(&new) as _, None).await.unwrap();
    let (store, accounts) = open(&to, &new, None).await;
    check_login(&accounts).await;
    store.close();
}
