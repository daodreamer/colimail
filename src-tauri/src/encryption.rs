// Email encryption module using AES-256-GCM
// This module provides encryption/decryption for sensitive email data stored locally
//
// Key hierarchy:
// - The data key is 32 random bytes. It encrypts the cached mail and exists in plain form
//   only in memory, while encryption is unlocked.
// - The key encryption key (KEK) is derived from the master password with Argon2id and is
//   never stored.
// - The database stores the KDF salt and the data key encrypted ("wrapped") with the KEK.
//   Unwrapping is authenticated, so it succeeds only with the correct password. No separate
//   password hash is needed, and nothing in the database reveals either key.

use aes_gcm::{
    aead::{Aead, KeyInit, OsRng, Payload},
    Aes256Gcm, Nonce,
};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordVerifier, Version};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use rand::RngCore;
use std::sync::{Mutex, MutexGuard, PoisonError};
use zeroize::Zeroizing;

const KEY_LEN: usize = 32;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;

// Argon2id parameters of the v1 key format. They are pinned here instead of using
// `Argon2::default()`, because a changed default would make existing keys impossible to unwrap.
const KDF_MEMORY_KIB: u32 = 19 * 1024;
const KDF_ITERATIONS: u32 = 2;
const KDF_PARALLELISM: u32 = 1;

/// Binds a wrapped key to its purpose and format version
const KEY_WRAP_CONTEXT: &[u8] = b"colimail/wrapped-data-key/v1";

/// A 256-bit AES key that is zeroed when dropped
pub type DataKey = Zeroizing<[u8; KEY_LEN]>;

/// The data key in the only form that may be written to disk
pub struct WrappedKey {
    /// Base64-encoded KDF salt
    pub salt: String,
    /// Base64-encoded data key, encrypted with the password-derived key
    pub ciphertext: String,
}

/// Data key of the current session (cleared when encryption is locked or the app closes)
static DATA_KEY: Mutex<Option<DataKey>> = Mutex::new(None);

/// Error type for encryption operations
#[derive(Debug)]
pub enum EncryptionError {
    KeyNotInitialized,
    EncryptionFailed,
    DecryptionFailed,
    InvalidData,
    KeyDerivationFailed,
}

impl std::fmt::Display for EncryptionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EncryptionError::KeyNotInitialized => write!(f, "Encryption key not initialized"),
            EncryptionError::EncryptionFailed => write!(f, "Encryption failed"),
            EncryptionError::DecryptionFailed => write!(f, "Decryption failed"),
            EncryptionError::InvalidData => write!(f, "Invalid encrypted data format"),
            EncryptionError::KeyDerivationFailed => write!(f, "Key derivation failed"),
        }
    }
}

impl std::error::Error for EncryptionError {}

fn data_key() -> MutexGuard<'static, Option<DataKey>> {
    DATA_KEY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Derive the key encryption key from a master password using Argon2id
fn derive_key_encryption_key(password: &str, salt: &[u8]) -> Result<DataKey, EncryptionError> {
    let params = Params::new(
        KDF_MEMORY_KIB,
        KDF_ITERATIONS,
        KDF_PARALLELISM,
        Some(KEY_LEN),
    )
    .map_err(|_| EncryptionError::KeyDerivationFailed)?;

    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|_| EncryptionError::KeyDerivationFailed)?;
    Ok(key)
}

/// Generate a new random data key, and wrap it with a key derived from the master password
/// and a new random salt
pub fn create_data_key(password: &str) -> Result<(DataKey, WrappedKey), EncryptionError> {
    let mut data_key = Zeroizing::new([0u8; KEY_LEN]);
    OsRng.fill_bytes(data_key.as_mut());
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);

    let kek = derive_key_encryption_key(password, &salt)?;
    let ciphertext = seal(&kek, data_key.as_ref(), KEY_WRAP_CONTEXT)?;

    let wrapped_key = WrappedKey {
        salt: BASE64.encode(salt),
        ciphertext,
    };
    Ok((data_key, wrapped_key))
}

/// Recover the data key with the master password
/// Returns `DecryptionFailed` if the password is wrong
pub fn unwrap_data_key(
    password: &str,
    wrapped_key: &WrappedKey,
) -> Result<DataKey, EncryptionError> {
    let salt = BASE64
        .decode(&wrapped_key.salt)
        .map_err(|_| EncryptionError::InvalidData)?;

    let kek = derive_key_encryption_key(password, &salt)?;
    let plaintext = Zeroizing::new(open(&kek, &wrapped_key.ciphertext, KEY_WRAP_CONTEXT)?);

    let mut data_key = Zeroizing::new([0u8; KEY_LEN]);
    if plaintext.len() != KEY_LEN {
        return Err(EncryptionError::InvalidData);
    }
    data_key.copy_from_slice(&plaintext);
    Ok(data_key)
}

/// Unlock encryption: use this data key for all following operations
pub fn set_data_key(key: DataKey) {
    *data_key() = Some(key);
}

/// Check if encryption is currently unlocked
pub fn is_encryption_unlocked() -> bool {
    data_key().is_some()
}

/// Lock encryption (clear the key from memory)
/// Should be called when the user locks the app or logs out
pub fn lock_encryption() {
    // Dropping the key zeroes it
    *data_key() = None;
    println!("🔒 Encryption locked");
}

/// Encrypt with AES-256-GCM and a random nonce
/// Returns base64-encoded string: nonce(12 bytes) + ciphertext
fn seal(key: &DataKey, plaintext: &[u8], context: &[u8]) -> Result<String, EncryptionError> {
    let cipher =
        Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| EncryptionError::EncryptionFailed)?;

    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);

    let payload = Payload {
        msg: plaintext,
        aad: context,
    };
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), payload)
        .map_err(|_| EncryptionError::EncryptionFailed)?;

    let mut result = nonce.to_vec();
    result.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(&result))
}

/// Decrypt the output of `seal`
fn open(key: &DataKey, encrypted_data: &str, context: &[u8]) -> Result<Vec<u8>, EncryptionError> {
    let data = BASE64
        .decode(encrypted_data)
        .map_err(|_| EncryptionError::InvalidData)?;
    if data.len() < NONCE_LEN + TAG_LEN {
        return Err(EncryptionError::InvalidData);
    }

    let (nonce, ciphertext) = data.split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| EncryptionError::InvalidData)?;

    let cipher =
        Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| EncryptionError::DecryptionFailed)?;
    let payload = Payload {
        msg: ciphertext,
        aad: context,
    };
    cipher
        .decrypt(&Nonce::from(nonce), payload)
        .map_err(|_| EncryptionError::DecryptionFailed)
}

/// Encrypt text with the data key
/// Returns base64-encoded string: nonce(12 bytes) + ciphertext
pub fn encrypt(plaintext: &str) -> Result<String, EncryptionError> {
    encrypt_bytes(plaintext.as_bytes())
}

/// Decrypt text encrypted with `encrypt`
pub fn decrypt(encrypted_data: &str) -> Result<String, EncryptionError> {
    String::from_utf8(decrypt_bytes(encrypted_data)?).map_err(|_| EncryptionError::DecryptionFailed)
}

/// Encrypt binary data (for attachments) with the data key
/// Returns base64-encoded string: nonce(12 bytes) + ciphertext
pub fn encrypt_bytes(plaintext: &[u8]) -> Result<String, EncryptionError> {
    let key = data_key();
    let key = key.as_ref().ok_or(EncryptionError::KeyNotInitialized)?;
    seal(key, plaintext, &[])
}

/// Decrypt binary data encrypted with `encrypt_bytes`
pub fn decrypt_bytes(encrypted_data: &str) -> Result<Vec<u8>, EncryptionError> {
    let key = data_key();
    let key = key.as_ref().ok_or(EncryptionError::KeyNotInitialized)?;
    open(key, encrypted_data, &[])
}

/// Verify a password against the password hash stored by version 1.0.1 and earlier
///
/// The output of that hash is the AES key of the old format. Use this only to migrate, and
/// never store such a hash again.
pub fn verify_legacy_password(password: &str, hash: &str) -> Result<bool, EncryptionError> {
    let parsed_hash = PasswordHash::new(hash).map_err(|_| EncryptionError::InvalidData)?;

    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok())
}

/// The data key is global, so tests that use it must hold this lock
#[cfg(test)]
pub static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encryption_decryption() {
        let _guard = TEST_LOCK.blocking_lock();
        let (key, _) = create_data_key("test_password_123").unwrap();
        set_data_key(key);

        // Test string encryption
        let plaintext = "Hello, World! 你好世界 🌍";
        let encrypted = encrypt(plaintext).unwrap();
        let decrypted = decrypt(&encrypted).unwrap();
        assert_eq!(plaintext, decrypted);

        // Test binary encryption
        let binary_data = vec![0u8, 1, 2, 3, 255, 128, 64];
        let encrypted_bin = encrypt_bytes(&binary_data).unwrap();
        let decrypted_bin = decrypt_bytes(&encrypted_bin).unwrap();
        assert_eq!(binary_data, decrypted_bin);

        // Clean up
        lock_encryption();
    }

    #[test]
    fn test_encryption_locked() {
        let _guard = TEST_LOCK.blocking_lock();
        lock_encryption();

        // Trying to encrypt while locked should fail
        assert!(matches!(
            encrypt("test"),
            Err(EncryptionError::KeyNotInitialized)
        ));
    }

    #[test]
    fn test_unwrap_returns_the_wrapped_key() {
        let (key, wrapped) = create_data_key("correct password").unwrap();

        assert_eq!(
            *unwrap_data_key("correct password", &wrapped).unwrap(),
            *key
        );
        assert!(matches!(
            unwrap_data_key("wrong password", &wrapped),
            Err(EncryptionError::DecryptionFailed)
        ));
    }

    #[test]
    fn test_same_password_gives_different_keys() {
        let (key1, wrapped1) = create_data_key("same password").unwrap();
        let (key2, wrapped2) = create_data_key("same password").unwrap();

        assert_ne!(*key1, *key2);
        assert_ne!(wrapped1.salt, wrapped2.salt);
        assert_ne!(wrapped1.ciphertext, wrapped2.ciphertext);
    }

    #[test]
    fn test_unwrap_v1_format() {
        // Keys wrapped by a released version must stay readable. If this fails, a KDF parameter
        // or the wrapping format changed and existing users would be locked out.
        let wrapped = WrappedKey {
            salt: "AAECAwQFBgcICQoLDA0ODw==".to_string(),
            ciphertext:
                "EBESExQVFhcYGRobC+t5Q6WeffBI1D12eURKf7kyMIgVNtMnyZuZscfuSU1Z7/VtlvIZAV5F5nSfFW+j"
                    .to_string(),
        };

        let key = unwrap_data_key("fixed test password", &wrapped).unwrap();
        assert_eq!(
            hex::encode(*key),
            "a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf"
        );
    }
}
