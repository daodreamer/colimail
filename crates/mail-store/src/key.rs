//! The random data key and the keys derived from it.

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{Error, Result, SecretStore};

const KEY_LEN: usize = 32;
const SECRET_NAME: &str = "data-key";

/// What a derived key is used for. Each purpose gets an independent key.
#[derive(Clone, Copy)]
pub(crate) enum Purpose {
    Database,
    Blobs,
}

impl Purpose {
    /// Changing a label makes existing data unreadable.
    fn label(self) -> &'static [u8] {
        match self {
            Self::Database => b"colimail v2 database",
            Self::Blobs => b"colimail v2 blobs",
        }
    }
}

/// The key that all local data ultimately depends on. It never encrypts anything directly.
pub(crate) struct DataKey(Zeroizing<[u8; KEY_LEN]>);

impl DataKey {
    /// Loads the key, or creates it if there is no data yet.
    ///
    /// When `data_exists`, a missing key is an error: a new one could not read that data.
    pub fn load_or_create(secrets: &dyn SecretStore, data_exists: bool) -> Result<Self> {
        let mut key = Zeroizing::new([0; KEY_LEN]);
        if let Some(stored) = secrets.get(SECRET_NAME)? {
            if stored.expose().len() != KEY_LEN {
                return Err(Error::KeyMalformed);
            }
            key.copy_from_slice(stored.expose());
        } else if data_exists {
            return Err(Error::KeyMissing);
        } else {
            getrandom::fill(key.as_mut_slice())?;
            secrets.set(SECRET_NAME, key.as_slice())?;
        }
        Ok(Self(key))
    }

    pub fn derive(&self, purpose: Purpose) -> Zeroizing<[u8; KEY_LEN]> {
        let mut derived = Zeroizing::new([0; KEY_LEN]);
        Hkdf::<Sha256>::new(None, self.0.as_slice())
            .expand(purpose.label(), derived.as_mut_slice())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        derived
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySecretStore;

    #[test]
    fn key_is_created_once_and_then_reused() {
        let secrets = MemorySecretStore::default();
        let created = DataKey::load_or_create(&secrets, false).unwrap();
        for data_exists in [false, true] {
            let loaded = DataKey::load_or_create(&secrets, data_exists).unwrap();
            assert_eq!(created.0, loaded.0);
        }

        let other = DataKey::load_or_create(&MemorySecretStore::default(), false).unwrap();
        assert_ne!(created.0, other.0);
    }

    #[test]
    fn malformed_key_is_rejected_and_kept() {
        let secrets = MemorySecretStore::default();
        secrets.set(SECRET_NAME, b"short").unwrap();
        let result = DataKey::load_or_create(&secrets, false);
        assert!(matches!(result, Err(Error::KeyMalformed)));
        let kept = secrets.get(SECRET_NAME).unwrap().unwrap();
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
