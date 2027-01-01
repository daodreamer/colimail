//! Who can get the data key: anybody who is logged in to the computer, or only those who also know
//! the master password.
//!
//! Without a master password, the data key is in the keyring. With one, it is only in a file in the
//! data directory, encrypted with a key that is derived from the password. **Whether that file
//! exists decides which of the two it is.** Creating, replacing and deleting it are atomic, and the
//! data key is always safe in the new place before it leaves the old one. If the key is in both
//! places, the file counts, and unlocking finishes what was interrupted.
//!
//! The keyring also has the logins of the accounts. With a master password they are encrypted with
//! a key derived from the data key. What is encrypted can be read in both states, so they need not
//! change together with the file.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::{
    Error, Result, Secret, SecretError, SecretStore, Store, data_dir,
    key::{DataKey, KEY_LEN, Purpose},
    secret::USER_SESSION,
};

type SecretResult<T> = std::result::Result<T, SecretError>;

const KEY_FILE: &str = "master-key";
const ATTEMPTS_FILE: &str = "master-key.attempts";
/// In characters.
const SHORTEST_PASSWORD: usize = 8;

/// The first byte of the file, in case the format ever changes.
const VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const COST_LEN: usize = 12;
const HEADER_LEN: usize = 1 + COST_LEN + SALT_LEN;
const FILE_LEN: usize = HEADER_LEN + NONCE_LEN + KEY_LEN + TAG_LEN;

/// In front of encrypted secrets. All others are JSON, which cannot start like this.
const SEALED: &[u8] = b"\0colimail sealed 1\0";

/// Tests end the work here, as if the process was killed.
fn checkpoint() {
    #[cfg(test)]
    tests::checkpoint();
}

/// How much work it is to try a password. The file has its own, so that new ones can cost more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cost {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

impl Cost {
    /// Twice the memory of the second recommendation in RFC 9106. More lanes would only help
    /// attackers, because the library uses a single thread.
    #[cfg(not(test))]
    const CURRENT: Self = Self {
        memory_kib: 128 << 10,
        passes: 3,
        lanes: 1,
    };
    #[cfg(test)]
    const CURRENT: Self = Self {
        memory_kib: 32,
        passes: 1,
        lanes: 1,
    };

    fn encode(self) -> [u8; COST_LEN] {
        let mut bytes = [0; COST_LEN];
        let numbers = [self.memory_kib, self.passes, self.lanes];
        for (bytes, number) in bytes.as_chunks_mut().0.iter_mut().zip(numbers) {
            *bytes = number.to_be_bytes();
        }
        bytes
    }

    fn decode(bytes: &[u8]) -> Self {
        let number = |index: usize| {
            let bytes = &bytes[4 * index..][..4];
            u32::from_be_bytes(bytes.try_into().expect("the length is right"))
        };
        Self {
            memory_kib: number(0),
            passes: number(1),
            lanes: number(2),
        }
    }

    /// A damaged file must not take all memory or run forever.
    fn is_sane(self) -> bool {
        self.memory_kib <= 1 << 20 && (1..=16).contains(&self.passes) && self.lanes <= 16
    }
}

/// The content of the file: the data key, encrypted with a password.
struct WrappedKey([u8; FILE_LEN]);

impl WrappedKey {
    fn new(key: &DataKey, password: &str) -> Result<Self> {
        let mut file = [0; FILE_LEN];
        file[0] = VERSION;
        file[1..=COST_LEN].copy_from_slice(&Cost::CURRENT.encode());
        getrandom::fill(&mut file[1 + COST_LEN..HEADER_LEN + NONCE_LEN])?;
        let mut wrapped = Self(file);
        let (header, nonce, _) = wrapped.parts();
        let payload = Payload {
            msg: key.expose(),
            aad: header,
        };
        let encrypted = wrapped
            .cipher(password)?
            .encrypt(&nonce, payload)
            .expect("a key is not too large");
        wrapped.0[HEADER_LEN + NONCE_LEN..].copy_from_slice(&encrypted);
        Ok(wrapped)
    }

    fn read(path: &Path) -> Result<Self> {
        let file = fs::read(path)?;
        let file = <[u8; FILE_LEN]>::try_from(file).map_err(|_| Error::MasterKeyDamaged)?;
        let cost = Cost::decode(&file[1..=COST_LEN]);
        if file[0] != VERSION || !cost.is_sane() {
            return Err(Error::MasterKeyDamaged);
        }
        Ok(Self(file))
    }

    /// Cannot tell a wrong password from a file that was changed.
    fn unwrap(&self, password: &str) -> Result<DataKey> {
        let (header, nonce, encrypted) = self.parts();
        let payload = Payload {
            msg: encrypted,
            aad: header,
        };
        let key = self.cipher(password)?.decrypt(&nonce, payload);
        let key = Zeroizing::new(key.map_err(|_| Error::WrongPassword)?);
        DataKey::from_bytes(&key)
    }

    /// The header, the nonce and the encrypted key.
    fn parts(&self) -> (&[u8], XNonce, &[u8]) {
        let (header, rest) = self.0.split_at(HEADER_LEN);
        let (nonce, encrypted) = rest.split_at(NONCE_LEN);
        let nonce = XNonce::try_from(nonce).expect("the length is right");
        (header, nonce, encrypted)
    }

    fn cipher(&self, password: &str) -> Result<XChaCha20Poly1305> {
        let cost = Cost::decode(&self.0[1..=COST_LEN]);
        let params = Params::new(cost.memory_kib, cost.passes, cost.lanes, Some(KEY_LEN));
        let params = params.map_err(|_| Error::MasterKeyDamaged)?;
        // Systems differ in how they encode the same letters. Reserved up front, because growing
        // would leave copies behind.
        let mut normal = Zeroizing::new(String::with_capacity(4 * password.len()));
        normal.extend(password.nfc());
        let mut key = Zeroizing::new([0; KEY_LEN]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(
                normal.as_bytes(),
                &self.0[1 + COST_LEN..HEADER_LEN],
                key.as_mut_slice(),
            )
            .map_err(|error| match error {
                argon2::Error::OutOfMemory => io::Error::from(io::ErrorKind::OutOfMemory).into(),
                _ => Error::MasterKeyDamaged,
            })?;
        Ok(XChaCha20Poly1305::new((&*key).into()))
    }

    /// Creates or replaces the file. If this is interrupted, nothing has changed.
    fn save(&self, data_dir: &Path) -> io::Result<()> {
        let path = data_dir.join(KEY_FILE);
        let temporary = unfinished(data_dir);
        let mut file = File::create(&temporary)?;
        checkpoint();
        file.write_all(&self.0)?;
        file.sync_all()?;
        drop(file);
        if fs::read(&temporary)? != self.0 {
            return Err(io::Error::other("the disk did not keep the file"));
        }
        checkpoint();
        fs::rename(&temporary, &path)?;
        checkpoint();
        sync_directory(data_dir)
    }
}

fn unfinished(data_dir: &Path) -> PathBuf {
    data_dir.join(KEY_FILE).with_extension("new")
}

/// Makes sure that files are still renamed or deleted after a power failure. Windows does that by
/// itself.
fn sync_directory(path: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(path)?.sync_all()?;
    }
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether the data can only be opened with a master password.
pub(crate) fn is_protected(data_dir: &Path) -> io::Result<bool> {
    data_dir.join(KEY_FILE).try_exists()
}

/// Counts wrong passwords and makes the user wait after some. This only slows down somebody at the
/// computer. Whoever copies the file is slowed down by [`Cost`].
///
/// The number is in a file, so that starting again does not help. The time is not, so that changing
/// the clock does not help either: after a start, the whole time has to pass again.
struct Attempts {
    path: PathBuf,
    /// How many have failed, and since when the user is waiting.
    failed: Mutex<(u32, Instant)>,
}

impl Attempts {
    const FREE: u32 = 5;
    const FIRST_WAIT: Duration = Duration::from_secs(5);
    const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);

    fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(ATTEMPTS_FILE);
        let count = fs::read_to_string(&path).ok();
        let count = count.and_then(|count| count.trim().parse().ok());
        Self {
            path,
            failed: Mutex::new((count.unwrap_or(0), Instant::now())),
        }
    }

    fn wait(&self) -> Duration {
        let (count, since) = *lock(&self.failed);
        Self::wait_after(count).saturating_sub(since.elapsed())
    }

    fn wait_after(count: u32) -> Duration {
        let Some(more) = count.checked_sub(Self::FREE) else {
            return Duration::ZERO;
        };
        let wait = Self::FIRST_WAIT * 2_u32.saturating_pow(more.min(16));
        wait.min(Self::LONGEST_WAIT)
    }

    /// Runs `check`, unless the user has to wait. It counts as wrong until it has succeeded, so
    /// ending the process in between does not help.
    fn check<T>(&self, check: impl FnOnce() -> Result<T>) -> Result<T> {
        if !self.wait().is_zero() {
            return Err(Error::TooManyAttempts);
        }
        let before = lock(&self.failed).0;
        self.set(before.saturating_add(1));
        let result = check();
        match &result {
            Ok(_) => self.set(0),
            Err(Error::WrongPassword) => lock(&self.failed).1 = Instant::now(),
            Err(_) => self.set(before),
        }
        result
    }

    fn set(&self, count: u32) {
        *lock(&self.failed) = (count, Instant::now());
        // If this fails, the number is at least right until the end of the process.
        let _ = match count {
            0 => remove(&self.path),
            _ => fs::write(&self.path, count.to_string()),
        };
    }
}

/// A data directory, and what is needed next to open it.
pub enum Access {
    Open(Vault),
    Locked(Lock),
}

impl Access {
    /// Creates the directory and the data key if there is no data yet. Like everything here, this
    /// blocks on the disk and the keyring.
    pub fn new(data_dir: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let _lock = data_dir::lock(data_dir)?;
        if is_protected(data_dir)? {
            return Ok(Self::Locked(Lock {
                data_dir: data_dir.to_owned(),
                secrets,
                attempts: Attempts::load(data_dir),
            }));
        }
        let key = DataKey::load_or_create(&*secrets, data_dir)?;
        // Left if setting a password was interrupted.
        remove(&unfinished(data_dir))?;
        Ok(Self::Open(Vault::new(data_dir, secrets, key, false)))
    }
}

/// A data directory that needs the master password.
pub struct Lock {
    data_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    attempts: Attempts,
}

impl Lock {
    /// How long until another password can be tried.
    pub fn wait(&self) -> Duration {
        self.attempts.wait()
    }

    /// Takes a while, because trying many passwords has to be slow.
    pub fn unlock(&self, password: &str) -> Result<Vault> {
        let _lock = data_dir::lock(&self.data_dir)?;
        let file = WrappedKey::read(&self.data_dir.join(KEY_FILE))?;
        let key = self.attempts.check(|| file.unwrap(password))?;

        // Left if setting or removing a password was interrupted. If this fails, the next time
        // tries again. A different key would belong to other data, so it is not touched.
        if matches!(DataKey::load(&*self.secrets), Ok(Some(left)) if left == key) {
            let _ = self.secrets.delete(DataKey::NAME);
        }
        let _ = remove(&unfinished(&self.data_dir));
        let secrets = Arc::clone(&self.secrets);
        Ok(Vault::new(&self.data_dir, secrets, key, true))
    }

    /// Deletes all data, so that the application can be used again without the password. If this is
    /// interrupted, the rest still needs the password or can be deleted again.
    pub fn delete_everything(&self) -> Result<Vault> {
        let lock = data_dir::lock(&self.data_dir)?;
        if !is_protected(&self.data_dir)? {
            // Somebody else has changed it. This data can be opened.
            return Err(Error::NotLocked);
        }
        Store::delete(&self.data_dir)?;
        checkpoint();
        self.secrets.delete(USER_SESSION)?;
        checkpoint();
        remove(&unfinished(&self.data_dir))?;
        remove(&self.attempts.path)?;
        checkpoint();
        // Last, because data without a key could never be opened or deleted here again.
        remove(&self.data_dir.join(KEY_FILE))?;
        checkpoint();
        sync_directory(&self.data_dir)?;
        drop(lock);
        match Access::new(&self.data_dir, Arc::clone(&self.secrets))? {
            Access::Open(vault) => Ok(vault),
            Access::Locked(_) => Err(Error::Locked),
        }
    }
}

/// The keys of a data directory that is open. As a [`SecretStore`] it keeps the logins of the
/// accounts, and encrypts them while there is a master password.
pub struct Vault {
    data_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    key: DataKey,
    cipher: XChaCha20Poly1305,
    attempts: Attempts,
    /// Whether new secrets are encrypted. Held while one is written, so that none slips through.
    seals: Mutex<bool>,
}

impl Vault {
    fn new(data_dir: &Path, secrets: Arc<dyn SecretStore>, key: DataKey, seals: bool) -> Self {
        Self {
            cipher: XChaCha20Poly1305::new((&*key.derive(Purpose::Secrets)).into()),
            data_dir: data_dir.to_owned(),
            attempts: Attempts::load(data_dir),
            secrets,
            key,
            seals: Mutex::new(seals),
        }
    }

    /// Opens the database.
    pub fn open_store(&self) -> Result<Store> {
        let _lock = data_dir::lock(&self.data_dir)?;
        Store::open_with(&self.data_dir, &self.key)
    }

    pub fn has_password(&self) -> Result<bool> {
        Ok(is_protected(&self.data_dir)?)
    }

    /// How long until the password can be tried again.
    pub fn wait(&self) -> Duration {
        self.attempts.wait()
    }

    /// Protects the data with a password. `names` lists the existing secrets, which are encrypted
    /// first. It is only called once new ones are encrypted anyway.
    pub fn set_password(
        &self,
        password: &str,
        names: impl FnOnce() -> Result<Vec<String>>,
    ) -> Result<()> {
        check_length(password)?;
        let _lock = data_dir::lock(&self.data_dir)?;
        if is_protected(&self.data_dir)? {
            return Err(Error::PasswordExists);
        }
        let result = self.protect(password, names);
        // Even after an error, the file decides whether there is a password.
        *lock(&self.seals) = is_protected(&self.data_dir).unwrap_or(true);
        result
    }

    fn protect(&self, password: &str, names: impl FnOnce() -> Result<Vec<String>>) -> Result<()> {
        *lock(&self.seals) = true;
        for name in names()? {
            self.seal(&name)?;
        }
        WrappedKey::new(&self.key, password)?.save(&self.data_dir)?;
        self.attempts.set(0);
        if let Err(error) = self.forget_key() {
            // No password is better than one that protects nothing. But only if the keyring
            // certainly has the key: it may have deleted it all the same.
            self.keep_key()?;
            remove(&self.data_dir.join(KEY_FILE))?;
            return Err(error);
        }
        Ok(())
    }

    /// Whatever happens, either the old or the new password opens the data afterwards.
    pub fn change_password(&self, current: &str, new: &str) -> Result<()> {
        check_length(new)?;
        let _lock = data_dir::lock(&self.data_dir)?;
        self.check(current)?;
        Ok(WrappedKey::new(&self.key, new)?.save(&self.data_dir)?)
    }

    /// Goes back to a data key in the keyring.
    pub fn remove_password(&self, current: &str) -> Result<()> {
        let _lock = data_dir::lock(&self.data_dir)?;
        self.check(current)?;
        let removed = self.keep_key().and_then(|()| {
            remove(&self.data_dir.join(KEY_FILE))?;
            Ok(())
        });
        if let Err(error) = removed {
            // The password is still needed. If this fails as well, unlocking does it.
            let _ = self.forget_key();
            return Err(error);
        }
        checkpoint();
        // Secrets that are encrypted stay like that until they change. They can be read.
        *lock(&self.seals) = false;
        Ok(sync_directory(&self.data_dir)?)
    }

    fn check(&self, password: &str) -> Result<()> {
        if !is_protected(&self.data_dir)? {
            return Err(Error::NoPassword);
        }
        let file = WrappedKey::read(&self.data_dir.join(KEY_FILE))?;
        let key = self.attempts.check(|| file.unwrap(password))?;
        // Otherwise the file belongs to other data.
        (key == self.key)
            .then_some(())
            .ok_or(Error::MasterKeyDamaged)
    }

    /// Puts the data key into the keyring, and makes sure that it is there.
    fn keep_key(&self) -> Result<()> {
        let is_kept = || Ok::<_, Error>(DataKey::load(&*self.secrets)?.as_ref() == Some(&self.key));
        if !is_kept()? {
            self.secrets.set(DataKey::NAME, self.key.expose())?;
            if !is_kept()? {
                return Err(Error::KeyMissing);
            }
        }
        checkpoint();
        Ok(())
    }

    fn forget_key(&self) -> Result<()> {
        self.secrets.delete(DataKey::NAME)?;
        checkpoint();
        if self.secrets.get(DataKey::NAME)?.is_some() {
            let message = "the keyring did not delete the data key".to_owned();
            return Err(SecretError::Failed(message).into());
        }
        Ok(())
    }

    /// Encrypts a secret that was saved while there was no password. Does nothing without one. What
    /// is incomplete is deleted: nobody can use it, but the rest of it would stay readable.
    pub fn seal(&self, name: &str) -> SecretResult<()> {
        let seals = lock(&self.seals);
        if !*seals {
            return Ok(());
        }
        match self.secrets.get(name) {
            Ok(Some(value)) if !value.expose().starts_with(SEALED) => {
                self.secrets.set(name, &self.encrypt(name, value.expose())?)
            }
            Ok(_) => Ok(()),
            Err(SecretError::Malformed) => self.secrets.delete(name),
            Err(error) => Err(error),
        }
    }

    fn encrypt(&self, name: &str, value: &[u8]) -> SecretResult<Vec<u8>> {
        let failed = |message: String| SecretError::Failed(message);
        let mut nonce = [0; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|error| failed(error.to_string()))?;
        // The name is authenticated, so that nobody can swap two of them.
        let payload = Payload {
            msg: value,
            aad: name.as_bytes(),
        };
        let encrypted = self.cipher.encrypt(&nonce.into(), payload);
        let encrypted = encrypted.map_err(|_| failed("the secret is too long".to_owned()))?;
        Ok([SEALED, &nonce, &encrypted].concat())
    }

    fn decrypt(&self, name: &str, value: Secret) -> SecretResult<Secret> {
        let Some(sealed) = value.expose().strip_prefix(SEALED) else {
            return Ok(value);
        };
        let (nonce, encrypted) = sealed
            .split_first_chunk::<NONCE_LEN>()
            .ok_or(SecretError::Malformed)?;
        let payload = Payload {
            msg: encrypted,
            aad: name.as_bytes(),
        };
        let value = self.cipher.decrypt(&(*nonce).into(), payload);
        value.map(Secret::new).map_err(|_| SecretError::Malformed)
    }
}

impl SecretStore for Vault {
    fn get(&self, name: &str) -> SecretResult<Option<Secret>> {
        let value = self.secrets.get(name)?;
        value.map(|value| self.decrypt(name, value)).transpose()
    }

    fn set(&self, name: &str, value: &[u8]) -> SecretResult<()> {
        let seals = lock(&self.seals);
        if *seals {
            self.secrets.set(name, &self.encrypt(name, value)?)
        } else {
            self.secrets.set(name, value)
        }
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        self.secrets.delete(name)
    }
}

fn check_length(password: &str) -> Result<()> {
    if password.nfc().count() < SHORTEST_PASSWORD {
        return Err(Error::PasswordTooShort);
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "vault_tests.rs"]
mod tests;
