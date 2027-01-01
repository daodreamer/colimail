use std::{
    cell::Cell,
    collections::BTreeSet,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
};

use tempfile::TempDir;
use tokio::runtime::Runtime;

use super::*;
use crate::{MemorySecretStore, settings};

const OLD: &str = "the old one";
const NEW: &str = "the new one";
const LOGIN: &[u8] = br#"{"password":"hunter2"}"#;
const NAMES: [&str; 2] = ["account-1", "account-2"];

thread_local! {
    /// How many more steps this thread may do until it is "killed".
    static STEPS: Cell<Option<usize>> = const { Cell::new(None) };
}

pub fn checkpoint() {
    match STEPS.get() {
        // Unlike a panic, this prints nothing.
        Some(0) => resume_unwind(Box::new("killed")),
        steps => STEPS.set(steps.map(|steps| steps - 1)),
    }
}

/// Runs `work` as in a process that is killed after some steps. Returns `None` if it was.
fn killed_after<T>(steps: usize, work: impl FnOnce() -> T) -> Option<T> {
    STEPS.set(Some(steps));
    let result = catch_unwind(AssertUnwindSafe(work)).ok();
    STEPS.set(None);
    result
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    /// It does nothing and says so.
    Refuses,
    /// It does what it should, but reports an error.
    Lies,
    /// It refuses everything from then on.
    Dies,
}

/// A keyring that can fail, and that the process can be killed around.
#[derive(Default)]
struct Keyring {
    entries: MemorySecretStore,
    /// Which call goes wrong and how.
    fault: Mutex<Option<(usize, Fault)>>,
}

impl Keyring {
    fn call<T>(&self, work: impl Fn() -> SecretResult<T>) -> SecretResult<T> {
        let mut fault = lock(&self.fault);
        let failed = || Err(SecretError::Failed("injected".to_owned()));
        match &mut *fault {
            Some((0, Fault::Dies)) => return failed(),
            Some((0, kind)) => {
                if matches!(kind, Fault::Lies) {
                    work()?;
                }
                *fault = None;
                return failed();
            }
            Some((calls, _)) => *calls -= 1,
            None => {}
        }
        drop(fault);
        checkpoint();
        let result = work();
        checkpoint();
        result
    }

    fn has_key(&self) -> bool {
        self.entries.get(DataKey::NAME).unwrap().is_some()
    }

    fn is_sealed(&self, name: &str) -> bool {
        let value = self.entries.get(name).unwrap().unwrap();
        let is_readable = value.expose().windows(7).any(|part| part == b"hunter2");
        assert_ne!(is_readable, value.expose().starts_with(SEALED));
        !is_readable
    }
}

impl SecretStore for Keyring {
    fn get(&self, name: &str) -> SecretResult<Option<Secret>> {
        self.call(|| self.entries.get(name))
    }

    fn set(&self, name: &str, value: &[u8]) -> SecretResult<()> {
        self.call(|| self.entries.set(name, value))
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        self.call(|| self.entries.delete(name))
    }
}

struct Data {
    dir: TempDir,
    keyring: Arc<Keyring>,
    blob: String,
    runtime: Runtime,
}

impl Data {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let keyring = Arc::<Keyring>::default();
        let runtime = Runtime::new().unwrap();
        let mut data = Self {
            dir,
            keyring,
            blob: String::new(),
            runtime,
        };
        let vault = data.open();
        for name in NAMES {
            vault.set(name, LOGIN).unwrap();
        }
        let store = vault.open_store().unwrap();
        data.blob = store.blobs().write(b"text").unwrap();
        let write = store.write(|tx| settings::set(tx, "a", "1"));
        data.runtime.block_on(write).unwrap();
        store.close();
        data
    }

    /// With the password [`OLD`].
    fn locked() -> Self {
        let data = Self::new();
        set_password(&data.open(), OLD).unwrap();
        data
    }

    fn access(&self) -> Access {
        Access::new(self.dir.path(), self.keyring.clone()).unwrap()
    }

    fn open(&self) -> Vault {
        match self.access() {
            Access::Open(vault) => vault,
            Access::Locked(_) => panic!("it is locked"),
        }
    }

    fn lock(&self) -> Lock {
        match self.access() {
            Access::Locked(lock) => lock,
            Access::Open(_) => panic!("it is not locked"),
        }
    }

    /// Opens the data as the next process would. Fails if none of the passwords works. Returns the
    /// one that did, or `None` if it needs none.
    fn check(&self, passwords: &[&'static str]) -> (Vault, Option<&'static str>) {
        let (vault, password) = match self.access() {
            Access::Open(vault) => (vault, None),
            Access::Locked(lock) => {
                let mut fitting = passwords.iter().filter_map(|&password| {
                    let vault = lock.unlock(password).ok()?;
                    Some((vault, Some(password)))
                });
                let found = fitting.next().expect("no password works");
                assert!(!self.keyring.has_key());
                found
            }
        };
        assert_eq!(vault.has_password().unwrap(), password.is_some());
        assert!(!unfinished(self.dir.path()).exists());
        for name in NAMES {
            assert_eq!(vault.get(name).unwrap().unwrap().expose(), LOGIN);
            assert!(password.is_none() || self.keyring.is_sealed(name));
        }
        let store = vault.open_store().unwrap();
        let read = store.read(|tx| settings::get(tx, "a"));
        assert_eq!(self.runtime.block_on(read).unwrap().unwrap(), "1");
        assert_eq!(store.blobs().read(&self.blob).unwrap(), b"text");
        store.close();
        (vault, password)
    }
}

fn set_password(vault: &Vault, password: &str) -> Result<()> {
    vault.set_password(password, || Ok(NAMES.map(str::to_owned).to_vec()))
}

/// One of the three changes, with the states before and after it.
struct Case {
    create: fn() -> Data,
    before: Option<&'static str>,
    after: Option<&'static str>,
    change: fn(&Vault) -> Result<()>,
}

const CASES: [Case; 3] = [
    Case {
        create: Data::new,
        before: None,
        after: Some(OLD),
        change: |vault| set_password(vault, OLD),
    },
    Case {
        create: Data::locked,
        before: Some(OLD),
        after: Some(NEW),
        change: |vault| vault.change_password(OLD, NEW),
    },
    Case {
        create: Data::locked,
        before: Some(OLD),
        after: None,
        change: |vault| vault.remove_password(OLD),
    },
];

#[test]
fn being_killed_at_any_step_loses_nothing() {
    for (index, case) in CASES.iter().enumerate() {
        let mut found = BTreeSet::new();
        for steps in 0.. {
            assert!(steps < 100, "it never ends");
            let data = (case.create)();
            let (vault, _) = data.check(&[OLD]);
            let result = killed_after(steps, || (case.change)(&vault));
            drop(vault);
            let (vault, password) = data.check(&[OLD, NEW]);
            assert!(
                [case.before, case.after].contains(&password),
                "case {index}"
            );
            found.insert(password);
            if let Some(result) = result {
                result.unwrap();
                assert_eq!(password, case.after);
                assert!(steps > 2, "case {index} was only interrupted {steps} times");
                break;
            }
            if password == case.before {
                (case.change)(&vault).unwrap();
            }
            drop(vault);
            assert_eq!(data.check(&[OLD, NEW]).1, case.after);
        }
        assert_eq!(found.len(), 2, "case {index}");
    }
}

#[test]
fn being_killed_while_finishing_loses_nothing() {
    // The key is in both places, as after an interruption.
    let create = || {
        let data = Data::locked();
        let (vault, _) = data.check(&[OLD]);
        vault.keep_key().unwrap();
        fs::write(unfinished(data.dir.path()), "half").unwrap();
        data
    };
    for steps in 0.. {
        let data = create();
        let lock = data.lock();
        let result = killed_after(steps, || lock.unlock(OLD).map(drop));
        assert_eq!(data.check(&[OLD]).1, Some(OLD));
        if let Some(result) = result {
            result.unwrap();
            assert!(steps > 2);
            break;
        }
    }
}

#[test]
fn a_failing_keyring_loses_nothing() {
    for (index, case) in CASES.iter().enumerate() {
        for fault in [Fault::Refuses, Fault::Lies, Fault::Dies] {
            for calls in 0.. {
                assert!(calls < 100, "it never ends");
                let data = (case.create)();
                let (vault, _) = data.check(&[OLD]);
                *lock(&data.keyring.fault) = Some((calls, fault));
                let result = (case.change)(&vault);
                let was_reached = !matches!(
                    lock(&data.keyring.fault).take(),
                    Some((left, _)) if left > 0 || !matches!(fault, Fault::Dies)
                );
                let is_protected = vault.has_password().unwrap();
                // Later changes fit to the state.
                vault.set(NAMES[0], LOGIN).unwrap();
                assert_eq!(data.keyring.is_sealed(NAMES[0]), is_protected);
                drop(vault);

                let (_, password) = data.check(&[OLD, NEW]);
                match &result {
                    Ok(()) => assert_eq!(password, case.after),
                    // Setting one can only leave it in place if the keyring has died in between.
                    Err(_) if password != case.before => {
                        assert!(index == 0 && matches!(fault, Fault::Dies));
                    }
                    Err(Error::Secret(_)) => {}
                    Err(error) => panic!("{error}"),
                }
                if !was_reached {
                    result.unwrap();
                    break;
                }
            }
        }
    }
}

#[test]
fn deleting_everything_can_be_interrupted() {
    for steps in 0.. {
        let data = Data::locked();
        // Left behind by a process that was killed.
        fs::write(data.dir.path().join("mail.db-wal"), "log").unwrap();
        data.keyring.entries.set(USER_SESSION, LOGIN).unwrap();
        let lock = data.lock();
        let result = killed_after(steps, || lock.delete_everything().map(drop));
        if result.is_none()
            && let Access::Locked(lock) = data.access()
        {
            // The password still works, for what is left.
            lock.unlock(OLD).unwrap().open_store().unwrap().close();
            lock.delete_everything().unwrap();
        }
        let vault = data.open();
        assert!(data.keyring.has_key());
        // Nothing would ever delete it later.
        assert!(data.keyring.entries.get(USER_SESSION).unwrap().is_none());
        let store = vault.open_store().unwrap();
        let read = store.read(|tx| settings::get(tx, "a"));
        assert_eq!(data.runtime.block_on(read).unwrap(), None);
        store.close();
        // Nobody can read the old logins, and the names can be used again.
        assert!(matches!(vault.get(NAMES[0]), Err(SecretError::Malformed)));
        vault.set(NAMES[0], LOGIN).unwrap();
        assert_eq!(vault.get(NAMES[0]).unwrap().unwrap().expose(), LOGIN);
        if let Some(result) = result {
            result.unwrap();
            assert!(steps > 2);
            return;
        }
    }
}

/// A keyring in which one secret has lost a part.
#[derive(Default)]
struct Incomplete(MemorySecretStore);

impl SecretStore for Incomplete {
    fn get(&self, name: &str) -> SecretResult<Option<Secret>> {
        let value = self.0.get(name)?;
        match value {
            Some(value) if value.expose() == b"incomplete" => Err(SecretError::Malformed),
            value => Ok(value),
        }
    }

    fn set(&self, name: &str, value: &[u8]) -> SecretResult<()> {
        self.0.set(name, value)
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        self.0.delete(name)
    }
}

#[test]
fn a_secret_that_lost_a_part_does_not_prevent_a_password() {
    let dir = TempDir::new().unwrap();
    let keyring = Arc::<Incomplete>::default();
    let access = Access::new(dir.path(), Arc::clone(&keyring) as _).unwrap();
    let Access::Open(vault) = access else {
        panic!("there is no password yet");
    };
    vault.set(NAMES[0], b"incomplete").unwrap();
    vault.set(NAMES[1], LOGIN).unwrap();
    // Without a password, it is left alone.
    vault.seal(NAMES[0]).unwrap();
    assert!(keyring.0.get(NAMES[0]).unwrap().is_some());

    set_password(&vault, OLD).unwrap();
    assert!(keyring.0.get(NAMES[0]).unwrap().is_none());
    let sealed = keyring.0.get(NAMES[1]).unwrap().unwrap();
    assert!(sealed.expose().starts_with(SEALED));
    assert_eq!(vault.get(NAMES[1]).unwrap().unwrap().expose(), LOGIN);
}

#[test]
fn data_that_is_not_locked_is_never_deleted() {
    let data = Data::locked();
    let lock = data.lock();
    data.check(&[OLD]).0.remove_password(OLD).unwrap();
    assert!(matches!(lock.delete_everything(), Err(Error::NotLocked)));
    assert_eq!(data.check(&[]).1, None);
}

#[test]
fn only_the_password_opens_locked_data() {
    let data = Data::locked();
    assert!(!data.keyring.has_key());
    let result = Store::open(data.dir.path(), &*data.keyring);
    assert!(matches!(result, Err(Error::Locked)));
    let lock = data.lock();
    for wrong in ["", "the old on", "THE OLD ONE", "the old one "] {
        assert!(matches!(lock.unlock(wrong), Err(Error::WrongPassword)));
    }
    let vault = lock.unlock(OLD).unwrap();

    assert!(matches!(
        set_password(&vault, NEW),
        Err(Error::PasswordExists)
    ));
    for result in [vault.change_password(NEW, NEW), vault.remove_password(NEW)] {
        assert!(matches!(result, Err(Error::WrongPassword)));
    }
    let short = vault.change_password(OLD, "1234567");
    assert!(matches!(short, Err(Error::PasswordTooShort)));
    assert_eq!(data.check(&[OLD]).1, Some(OLD));

    vault.remove_password(OLD).unwrap();
    assert!(matches!(vault.remove_password(OLD), Err(Error::NoPassword)));
    assert!(matches!(
        set_password(&vault, "1234567"),
        Err(Error::PasswordTooShort)
    ));
    assert_eq!(data.check(&[]).1, None);
}

#[test]
fn wrong_passwords_make_the_user_wait_even_after_a_restart() {
    let data = Data::locked();
    let locked = data.lock();
    for _ in 0..Attempts::FREE {
        assert_eq!(locked.wait(), Duration::ZERO);
        assert!(matches!(locked.unlock(NEW), Err(Error::WrongPassword)));
    }
    // Not even the right one is tried.
    assert!(matches!(locked.unlock(OLD), Err(Error::TooManyAttempts)));
    let again = data.lock();
    assert!(matches!(again.unlock(OLD), Err(Error::TooManyAttempts)));

    let pass_time = |attempts: &Attempts, time: Duration| {
        let mut failed = lock(&attempts.failed);
        failed.1 = failed.1.checked_sub(time).unwrap();
    };
    let waits = (0..40).map(|count| Attempts::wait_after(count).as_secs());
    let waits: Vec<_> = waits.collect();
    assert_eq!(
        waits[..13],
        [0, 0, 0, 0, 0, 5, 10, 20, 40, 80, 160, 300, 300]
    );
    assert_eq!(waits[39], 300);

    lock(&again.attempts.failed).0 = Attempts::FREE;
    pass_time(&again.attempts, Attempts::FIRST_WAIT);
    let vault = again.unlock(OLD).unwrap();
    assert_eq!(vault.wait(), Duration::ZERO);
    assert_eq!(data.lock().wait(), Duration::ZERO);

    // The same goes for changing the password.
    for _ in 0..Attempts::FREE {
        assert!(vault.change_password(NEW, NEW).is_err());
    }
    let result = vault.remove_password(OLD);
    assert!(matches!(result, Err(Error::TooManyAttempts)));
}

#[test]
fn ending_the_process_does_not_give_another_attempt() {
    let data = Data::locked();
    let attempts = Attempts::load(data.dir.path());
    let check = || attempts.check(|| -> Result<()> { resume_unwind(Box::new("killed")) });
    catch_unwind(AssertUnwindSafe(check)).unwrap_err();
    assert_eq!(lock(&data.lock().attempts.failed).0, 1);
}

#[test]
fn damaged_files_are_reported_and_kept() {
    let data = Data::locked();
    let path = data.dir.path().join(KEY_FILE);
    let good = fs::read(&path).unwrap();
    let mut version = good.clone();
    version[0] = 9;
    let mut greedy = good.clone();
    greedy[1..5].copy_from_slice(&[0xff; 4]);
    let mut endless = good.clone();
    endless[5] = 1;
    for damaged in [&b""[..], &good[1..], &version, &greedy, &endless] {
        fs::write(&path, damaged).unwrap();
        let lock = data.lock();
        assert!(matches!(lock.unlock(OLD), Err(Error::MasterKeyDamaged)));
        // This is not the fault of the user.
        assert_eq!(super::lock(&lock.attempts.failed).0, 0);
        assert_eq!(fs::read(&path).unwrap(), damaged);
    }
    fs::write(&path, good).unwrap();
    assert_eq!(data.check(&[OLD]).1, Some(OLD));
}

#[test]
fn a_key_of_other_data_is_not_deleted() {
    let data = Data::locked();
    data.keyring.set(DataKey::NAME, &[1; KEY_LEN]).unwrap();
    data.lock().unlock(OLD).unwrap();
    assert!(data.keyring.has_key());
}

#[test]
fn secrets_cannot_be_swapped() {
    let data = Data::locked();
    let (vault, _) = data.check(&[OLD]);
    let first = data.keyring.entries.get(NAMES[0]).unwrap().unwrap();
    data.keyring.entries.set(NAMES[1], first.expose()).unwrap();
    assert!(matches!(vault.get(NAMES[1]), Err(SecretError::Malformed)));
    assert!(vault.get("unknown").unwrap().is_none());
    vault.seal("unknown").unwrap();
}

/// If this fails, existing data becomes unreadable. The values were computed separately with
/// libsodium, from the password in its other encoding.
#[test]
fn formats_are_stable() {
    let bytes = |hex: &str| -> Vec<u8> {
        let digits = hex.as_bytes().chunks(2);
        let byte = |pair| u8::from_str_radix(str::from_utf8(pair).unwrap(), 16).unwrap();
        digits.map(byte).collect()
    };
    let dir = TempDir::new().unwrap();
    let file = bytes(
        "01000000200000000100000001000102030405060708090a0b0c0d0e0f6465666768696a6b6c6d6e6f70717273\
         7475767778797a7bbcd3e0aa4c255e79c8b08fac702587d3c00ba6c2d83a09eb5acc318aadee4cb4012054f110\
         b26cdac3a2e7ce5ac331ac",
    );
    fs::write(dir.path().join(KEY_FILE), file).unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    let sealed = bytes(
        "00636f6c696d61696c207365616c65642031006465666768696a6b6c6d6e6f707172737475767778797a7b39a0\
         453af3c7a8705754333af8904ba92cad6adbe84c94",
    );
    secrets.set("account-1", &sealed).unwrap();
    let Access::Locked(lock) = Access::new(dir.path(), secrets).unwrap() else {
        panic!("it is not locked");
    };
    let vault = lock.unlock("Zu\u{308}rich 你好").unwrap();
    assert_eq!(vault.key.expose(), [7; KEY_LEN]);
    let secret = vault.get("account-1").unwrap().unwrap();
    assert_eq!(secret.expose(), br#"{"a":1}"#);
}
