//! The random data key and the keys derived from it.

use std::{fs, io, path::Path};

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{Error, Result, SecretStore, store::DATABASE_FILE};

pub(crate) const KEY_LEN: usize = 32;

/// What a derived key is used for. Each purpose gets an independent key.
#[derive(Clone, Copy)]
pub(crate) enum Purpose {
    Database,
    Blobs,
    /// The logins of the accounts in the keyring, while there is a master password.
    Secrets,
}

impl Purpose {
    /// Changing a label makes existing data unreadable.
    fn label(self) -> &'static [u8] {
        match self {
            Self::Database => b"colimail v2 database",
            Self::Blobs => b"colimail v2 blobs",
            Self::Secrets => b"colimail v2 secrets",
        }
    }
}

/// The key that all local data ultimately depends on. It never encrypts anything directly.
#[derive(PartialEq, Eq)]
pub(crate) struct DataKey(Zeroizing<[u8; KEY_LEN]>);

impl DataKey {
    /// Where it is in the keyring, unless there is a master password.
    pub const NAME: &str = "data-key";

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut key = Zeroizing::new([0; KEY_LEN]);
        if bytes.len() != KEY_LEN {
            return Err(Error::KeyMalformed);
        }
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    pub fn load(secrets: &dyn SecretStore) -> Result<Option<Self>> {
        let stored = secrets.get(Self::NAME)?;
        stored.map(|key| Self::from_bytes(key.expose())).transpose()
    }

    /// Loads the key, or creates it if there is no data yet. If there is, a missing key is an error:
    /// a new one could not read that data.
    pub fn load_or_create(secrets: &dyn SecretStore, data_dir: &Path) -> Result<Self> {
        if let Some(key) = Self::load(secrets)? {
            return Ok(key);
        }
        if has_content(&data_dir.join(DATABASE_FILE))? {
            return Err(Error::KeyMissing);
        }
        let mut key = Zeroizing::new([0; KEY_LEN]);
        getrandom::fill(key.as_mut_slice())?;
        secrets.set(Self::NAME, key.as_slice())?;
        Ok(Self(key))
    }

    pub fn expose(&self) -> &[u8] {
        self.0.as_slice()
    }

    pub fn derive(&self, purpose: Purpose) -> Zeroizing<[u8; KEY_LEN]> {
        let mut derived = Zeroizing::new([0; KEY_LEN]);
        Hkdf::<Sha256>::new(None, self.0.as_slice())
            .expand(purpose.label(), derived.as_mut_slice())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        derived
    }
}

/// An interrupted first start can leave an empty file behind, which holds no data.
fn has_content(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len() > 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySecretStore;

    #[test]
    fn key_is_created_once_and_then_reused() {
        let secrets = MemorySecretStore::default();
        let dir = tempfile::tempdir().unwrap();
        let created = DataKey::load_or_create(&secrets, dir.path()).unwrap();
        for content in ["", "data"] {
            fs::write(dir.path().join(DATABASE_FILE), content).unwrap();
            let loaded = DataKey::load_or_create(&secrets, dir.path()).unwrap();
            assert_eq!(created.0, loaded.0);
        }

        let other = tempfile::tempdir().unwrap();
        let other = DataKey::load_or_create(&MemorySecretStore::default(), other.path()).unwrap();
        assert_ne!(created.0, other.0);
    }

    #[test]
    fn malformed_key_is_rejected_and_kept() {
        let secrets = MemorySecretStore::default();
        secrets.set(DataKey::NAME, b"short").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let result = DataKey::load_or_create(&secrets, dir.path());
        assert!(matches!(result, Err(Error::KeyMalformed)));
        let kept = secrets.get(DataKey::NAME).unwrap().unwrap();
        assert_eq!(kept.expose(), b"short");
    }

    /// If these values change, existing data becomes unreadable. They were computed separately
    /// with Python's `hmac` module.
    #[test]
    fn derivation_is_stable() {
        let key = DataKey(Zeroizing::new([7; KEY_LEN]));
        for (purpose, expected) in [
            (
                Purpose::Database,
                "8c80694c4872788be1f995711d1976dd920689932bc9ba5354611ee5a49e7115",
            ),
            (
                Purpose::Blobs,
                "401570eca7b414fcecc6b678691a477f67eda567d7acddbebcb581d36fc3d67f",
            ),
        ] {
            let derived = key.derive(purpose);
            let hex: String = derived.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(hex, expected);
        }
    }
}
