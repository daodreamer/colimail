//! Storage for passwords, tokens and keys.

use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use zeroize::Zeroizing;

use crate::data_dir;

/// The name of the secret that keeps the user signed in to Colimail itself. The logins of the mail
/// accounts have names of their own.
pub const USER_SESSION: &str = "user-session";

/// The Windows Credential Manager limit, which is the smallest of the supported systems.
const MAX_ENTRY_LEN: usize = 2560;
const INLINE: u8 = 0;
const CHUNKED: u8 = 1;
const GENERATION_LEN: usize = 8;

/// Secret bytes that are wiped when dropped and never printed.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Carries descriptions only, because some `keyring` errors contain the secret itself.
#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// There is no usable system keyring, for example no Secret Service on Linux, or it is locked.
    /// Callers must report this instead of storing secrets elsewhere.
    #[error("the system keyring is not available: {0}")]
    Unavailable(String),
    #[error("the system keyring failed: {0}")]
    Failed(String),
    #[error("the stored secret is incomplete or malformed")]
    Malformed,
}

/// Stores secrets by name. Calls can block for as long as the system waits for the user to unlock
/// the keyring, so async code must run them on a blocking thread.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError>;
    /// Creates or replaces a secret. If this fails, the previous value is kept.
    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError>;
    /// Deletes a secret. Deleting one that does not exist succeeds.
    fn delete(&self, name: &str) -> Result<(), SecretError>;
}

/// Keeps secrets in memory, for tests.
#[derive(Default)]
pub struct MemorySecretStore(Mutex<HashMap<String, Zeroizing<Vec<u8>>>>);

impl SecretStore for MemorySecretStore {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        Ok(lock(&self.0).get(name).cloned().map(Secret))
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        lock(&self.0).insert(name.to_owned(), Zeroizing::new(value.to_vec()));
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        lock(&self.0).remove(name);
        Ok(())
    }
}

/// Keeps secrets in the keyring of the operating system.
pub struct KeyringSecretStore(Chunked<SystemKeyring>);

impl KeyringSecretStore {
    /// `service` separates the secrets of different applications and builds. Each data directory
    /// has its own secrets as well, because account IDs are only unique within one. This creates
    /// the directory if needed.
    pub fn open(service: &str, data_dir: &Path) -> crate::Result<Self> {
        Ok(Self(Chunked(Mutex::new(SystemKeyring {
            service: service.to_owned(),
            prefix: data_dir::profile_id(data_dir)?,
        }))))
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        self.0.get(name)
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        self.0.set(name, value)
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.0.delete(name)
    }
}

/// Single entries of at most [`MAX_ENTRY_LEN`] bytes.
trait Entries: Send {
    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, SecretError>;
    fn write(&self, name: &str, value: &[u8]) -> Result<(), SecretError>;
    fn remove(&self, name: &str) -> Result<(), SecretError>;
}

struct SystemKeyring {
    service: String,
    prefix: String,
}

impl SystemKeyring {
    fn entry(&self, name: &str) -> Result<keyring::Entry, SecretError> {
        SystemEntries::entry(&self.service, &format!("{}.{name}", self.prefix))
    }
}

/// Held during each use of the keyring. On Windows, entries that were deleted can come back and new
/// ones can get lost if something else reads or writes an entry at the same moment.
static TURN: Mutex<()> = Mutex::new(());

/// The entries of all applications.
pub(crate) struct SystemEntries;

impl SystemEntries {
    fn entry(service: &str, name: &str) -> Result<keyring::Entry, SecretError> {
        if let Err(error) = keyring::Entry::store_status() {
            return Err(SecretError::Unavailable(describe(error)));
        }
        keyring::Entry::new(service, name).map_err(convert_error)
    }

    /// Returns whether it was there.
    pub fn remove(service: &str, name: &str) -> Result<bool, SecretError> {
        let entry = Self::entry(service, name)?;
        let _turn = lock(&TURN);
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(convert_error(error)),
        }
    }
}

impl Entries for SystemKeyring {
    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, SecretError> {
        let entry = self.entry(name)?;
        let _turn = lock(&TURN);
        match entry.get_secret() {
            Ok(value) => Ok(Some(Zeroizing::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(convert_error(error)),
        }
    }

    fn write(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        let entry = self.entry(name)?;
        let _turn = lock(&TURN);
        entry.set_secret(value).map_err(convert_error)
    }

    fn remove(&self, name: &str) -> Result<(), SecretError> {
        let name = format!("{}.{name}", self.prefix);
        SystemEntries::remove(&self.service, &name).map(drop)
    }
}

fn convert_error(error: keyring::Error) -> SecretError {
    match error {
        keyring::Error::NoStorageAccess(_) | keyring::Error::NoDefaultStore => {
            SecretError::Unavailable(describe(&error))
        }
        _ => SecretError::Failed(describe(&error)),
    }
}

/// The text of these errors can quote names of entries and what other programs say.
fn describe(error: &keyring::Error) -> String {
    use keyring::Error;
    let (what, cause) = match error {
        Error::PlatformFailure(cause) => ("the system reports an error", Some(cause)),
        Error::NoStorageAccess(cause) => ("it cannot be accessed", Some(cause)),
        Error::NoEntry => ("the entry is missing", None),
        Error::BadEncoding(_) | Error::BadDataFormat(..) | Error::BadStoreFormat(_) => {
            ("the entry is malformed", None)
        }
        Error::TooLong(..) => ("the entry is too long", None),
        Error::Invalid(..) => ("the entry is not valid", None),
        Error::Ambiguous(_) => ("there are several entries", None),
        Error::NoDefaultStore => ("there is none", None),
        _ => ("the operation is not supported", None),
    };
    match cause {
        // Only a number or the name of a constant.
        Some(cause) if cfg!(windows) => format!("{what} ({cause})"),
        _ => what.to_owned(),
    }
}

/// Splits values that do not fit into one entry, such as long OAuth tokens. The entry called `name`
/// holds either the value or a reference to the entries holding its chunks. New chunks get new
/// names, so replacing that one entry switches to the new value atomically.
struct Chunked<E>(Mutex<E>);

struct Chunks {
    generation: [u8; GENERATION_LEN],
    count: u16,
}

impl Chunks {
    fn names(&self, name: &str) -> impl Iterator<Item = String> + use<> {
        let prefix = format!("{name}.{:016x}", u64::from_be_bytes(self.generation));
        (0..self.count).map(move |index| format!("{prefix}.{index}"))
    }

    fn encode(&self) -> Vec<u8> {
        let count = self.count.to_be_bytes();
        [&[CHUNKED][..], &self.generation, &count].concat()
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (generation, count) = bytes.split_first_chunk()?;
        Some(Self {
            generation: *generation,
            count: u16::from_be_bytes(count.try_into().ok()?),
        })
    }
}

impl<E: Entries> Chunked<E> {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        let entries = lock(&self.0);
        let Some(head) = entries.read(name)? else {
            return Ok(None);
        };
        match head.split_first() {
            Some((&INLINE, value)) => Ok(Some(Secret::new(value.to_vec()))),
            Some((&CHUNKED, reference)) => {
                let chunks = Chunks::decode(reference).ok_or(SecretError::Malformed)?;
                // Reserved up front, because growing would leave unwiped copies behind.
                let capacity = usize::from(chunks.count) * MAX_ENTRY_LEN;
                let mut value = Zeroizing::new(Vec::with_capacity(capacity));
                for chunk in chunks.names(name) {
                    let chunk = entries.read(&chunk)?.ok_or(SecretError::Malformed)?;
                    value.extend_from_slice(&chunk);
                }
                Ok(Some(Secret(value)))
            }
            _ => Err(SecretError::Malformed),
        }
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        let entries = lock(&self.0);
        let previous = stored_chunks(&*entries, name)?;
        if value.len() < MAX_ENTRY_LEN {
            let mut head = Zeroizing::new(Vec::with_capacity(value.len() + 1));
            head.push(INLINE);
            head.extend_from_slice(value);
            entries.write(name, &head)?;
        } else {
            let mut generation = [0; GENERATION_LEN];
            getrandom::fill(&mut generation)
                .map_err(|error| SecretError::Failed(error.to_string()))?;
            let count = u16::try_from(value.len().div_ceil(MAX_ENTRY_LEN))
                .map_err(|_| SecretError::Failed("the secret is too long".to_owned()))?;
            let chunks = Chunks { generation, count };
            let written = chunks
                .names(name)
                .zip(value.chunks(MAX_ENTRY_LEN))
                .try_for_each(|(chunk, bytes)| entries.write(&chunk, bytes))
                .and_then(|()| entries.write(name, &chunks.encode()));
            if let Err(error) = written {
                // Best effort: the write error matters more than leftover chunks.
                let _ = remove_chunks(&*entries, name, &chunks);
                return Err(error);
            }
        }
        // The new value is in place, so failing to clean up the old one is not a failed `set`.
        if let Some(chunks) = previous {
            let _ = remove_chunks(&*entries, name, &chunks);
        }
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        let entries = lock(&self.0);
        // Chunks go first. If this is interrupted, the reference is still there for a retry.
        if let Some(chunks) = stored_chunks(&*entries, name)? {
            remove_chunks(&*entries, name, &chunks)?;
        }
        entries.remove(name)
    }
}

/// Returns the chunks that the current value consists of, if it is split.
fn stored_chunks(entries: &impl Entries, name: &str) -> Result<Option<Chunks>, SecretError> {
    let head = entries.read(name)?;
    Ok(head.and_then(|head| match head.split_first() {
        Some((&CHUNKED, reference)) => Chunks::decode(reference),
        _ => None,
    }))
}

fn remove_chunks(entries: &impl Entries, name: &str, chunks: &Chunks) -> Result<(), SecretError> {
    let mut names = chunks.names(name);
    names.try_for_each(|chunk| entries.remove(&chunk))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// Enforces the size limit and can fail after a number of writes.
    #[derive(Default)]
    struct FakeEntries {
        values: RefCell<HashMap<String, Vec<u8>>>,
        writes_left: Cell<Option<usize>>,
    }

    impl Entries for FakeEntries {
        fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, SecretError> {
            Ok(self.values.borrow().get(name).cloned().map(Zeroizing::new))
        }

        fn write(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
            assert!(value.len() <= MAX_ENTRY_LEN);
            match self.writes_left.get() {
                Some(0) => return Err(SecretError::Failed("injected".to_owned())),
                Some(left) => self.writes_left.set(Some(left - 1)),
                None => {}
            }
            let mut values = self.values.borrow_mut();
            values.insert(name.to_owned(), value.to_vec());
            Ok(())
        }

        fn remove(&self, name: &str) -> Result<(), SecretError> {
            self.values.borrow_mut().remove(name);
            Ok(())
        }
    }

    fn store() -> Chunked<FakeEntries> {
        Chunked(Mutex::default())
    }

    fn entry_count(store: &Chunked<FakeEntries>) -> usize {
        lock(&store.0).values.borrow().len()
    }

    fn value(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    #[test]
    fn values_of_any_length_round_trip_and_leave_nothing_behind() {
        let store = store();
        for (len, entries) in [
            (0, 1),
            (1, 1),
            (2559, 1),
            (2560, 2),
            (2561, 3),
            (5120, 3),
            (5121, 4),
            (20_000, 9),
            (3000, 3),
            (10, 1),
        ] {
            store.set("token", &value(len)).unwrap();
            let read = store.get("token").unwrap().unwrap();
            assert_eq!(read.expose(), value(len), "length {len}");
            assert_eq!(entry_count(&store), entries, "length {len}");
        }

        store.set("token", &value(9000)).unwrap();
        store.delete("token").unwrap();
        assert!(store.get("token").unwrap().is_none());
        assert_eq!(entry_count(&store), 0);
        store.delete("token").unwrap();
    }

    #[test]
    fn failed_replacement_keeps_the_previous_value() {
        for old_len in [10, 6000] {
            // Three chunks and the reference to them: fail at each step.
            for successful_writes in 0..4 {
                let store = store();
                store.set("token", &value(old_len)).unwrap();
                let entries_before = entry_count(&store);

                lock(&store.0).writes_left.set(Some(successful_writes));
                store.set("token", &value(7000)).unwrap_err();

                let read = store.get("token").unwrap().unwrap();
                assert_eq!(read.expose(), value(old_len));
                assert_eq!(entry_count(&store), entries_before);
            }
        }
    }

    #[test]
    fn missing_chunk_is_reported_and_can_be_replaced() {
        let store = store();
        store.set("token", &value(6000)).unwrap();
        lock(&store.0)
            .values
            .borrow_mut()
            .retain(|name, _| !name.ends_with(".1"));
        assert!(matches!(store.get("token"), Err(SecretError::Malformed)));

        store.set("token", b"new").unwrap();
        assert_eq!(store.get("token").unwrap().unwrap().expose(), b"new");
        assert_eq!(entry_count(&store), 1);
    }

    #[test]
    fn debug_output_hides_secrets() {
        let secret = Secret::new(b"hunter2".to_vec());
        assert_eq!(format!("{secret:?}"), "Secret(..)");

        let error = keyring::Error::BadEncoding(b"hunter2".to_vec());
        let leaked = format!("{:?}", b"hunter2");
        assert!(format!("{error:?}").contains(&leaked));
        assert!(!format!("{:?}", convert_error(error)).contains(&leaked));

        let platform = |text: &str| -> Box<dyn std::error::Error + Send + Sync> { text.into() };
        for error in [
            keyring::Error::BadStoreFormat("marker".to_owned()),
            keyring::Error::BadDataFormat(Vec::new(), platform("marker")),
            keyring::Error::TooLong("marker".to_owned(), 1),
            keyring::Error::Invalid("marker".to_owned(), "marker".to_owned()),
            keyring::Error::NotSupportedByStore("marker".to_owned()),
        ] {
            let text = convert_error(error).to_string();
            assert!(!text.contains("marker"), "{text}");
        }
    }

    /// Run with `cargo test -p mail-store -- --ignored`.
    #[test]
    #[ignore = "writes to the keyring of the operating system"]
    fn system_keyring_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let open = |name| {
            KeyringSecretStore::open("com.colimail.v2dev.test", &dir.path().join(name)).unwrap()
        };
        let store = open("a");
        for len in [32, 2560, 6000] {
            store.set("round-trip", &value(len)).unwrap();
            let read = store.get("round-trip").unwrap().unwrap();
            assert_eq!(read.expose(), value(len), "length {len}");
        }
        assert!(open("a").get("round-trip").unwrap().is_some());
        assert!(open("b").get("round-trip").unwrap().is_none());
        store.delete("round-trip").unwrap();
        assert!(store.get("round-trip").unwrap().is_none());
    }

    /// Run with `cargo test -p mail-store -- --ignored`.
    #[test]
    #[ignore = "writes to the keyring of the operating system"]
    fn entries_of_the_system_stay_as_they_were_left() {
        let dir = tempfile::tempdir().unwrap();
        // Each store has a lock of its own, and cleaning up after version 1 has none.
        let wrong = |number: usize| {
            let dir = dir.path().join(number.to_string());
            let store = KeyringSecretStore::open("com.colimail.v2dev.test", &dir).unwrap();
            let rounds = (0..40).filter(|_| {
                store.set("short", b"x").unwrap();
                let is_lost = store.get("short").unwrap().is_none();
                store.delete("short").unwrap();
                std::thread::sleep(std::time::Duration::from_millis(5));
                let is_back = store.get("short").unwrap().is_some();
                store.delete("short").unwrap();
                is_lost || is_back
            });
            rounds.count()
        };
        let total: usize = std::thread::scope(|scope| {
            let wrong = &wrong;
            let threads: Vec<_> = (0..4).map(|n| scope.spawn(move || wrong(n))).collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .sum()
        });
        assert_eq!(total, 0);
    }
}
