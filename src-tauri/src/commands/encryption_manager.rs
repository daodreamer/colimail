// Encryption management commands
// Handles master password setup, unlock, and encryption status

use crate::db;
use crate::encryption::{
    create_data_key, is_encryption_unlocked, lock_encryption, set_data_key, unwrap_data_key,
    verify_legacy_password, DataKey, EncryptionError, WrappedKey,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteExecutor, SqlitePool};
use sqlx::{Sqlite, Transaction};
use tauri::command;
use tokio::sync::Mutex;

const ENCRYPTION_ENABLED: &str = "encryption_enabled";
const ENCRYPTION_SALT: &str = "encryption_salt";
const WRAPPED_DATA_KEY: &str = "wrapped_data_key";
/// Written by version 1.0.1 and earlier. Its hash part is the AES key of the old format, so it
/// is only read to migrate and must never be written again.
const LEGACY_PASSWORD_HASH: &str = "password_hash";
/// "true" while deleted data may still be recoverable from the database files
const CLEANUP_PENDING: &str = "encryption_cleanup_pending";

/// Serializes the commands that change the stored key, so that the key in memory always
/// matches the one in the database
static KEY_CHANGE: Mutex<()> = Mutex::const_new(());

#[derive(Serialize, Deserialize)]
pub struct EncryptionStatus {
    pub enabled: bool,
    pub unlocked: bool,
}

/// Result of checking a master password against the database
enum PasswordCheck {
    Invalid,
    Valid(DataKey),
    /// Correct, but the database still has the old format, which exposes its key
    ValidLegacy,
}

/// Check if encryption is enabled and unlocked
#[command]
pub async fn get_encryption_status() -> Result<EncryptionStatus, String> {
    Ok(EncryptionStatus {
        enabled: is_enabled(&db::pool()).await?,
        unlocked: is_encryption_unlocked(),
    })
}

/// Enable encryption with a new master password
/// This sets up encryption for the first time
/// Mail that was cached without encryption is deleted and will be synced again
#[command]
pub async fn enable_encryption(password: String) -> Result<(), String> {
    enable(&db::pool(), &password).await
}

/// Disable encryption
/// The encrypted mail cache is deleted and will be synced again
#[command]
pub async fn disable_encryption(password: String) -> Result<(), String> {
    disable(&db::pool(), &password).await
}

/// Unlock encryption with master password
/// Called when the app starts or after locking
#[command]
pub async fn unlock_encryption_with_password(password: String) -> Result<(), String> {
    unlock(&db::pool(), &password).await
}

/// Lock encryption (clear key from memory)
#[command]
pub fn lock_encryption_command() {
    lock_encryption();
}

/// Change master password
#[command]
pub async fn change_master_password(
    old_password: String,
    new_password: String,
) -> Result<(), String> {
    change_password(&db::pool(), &old_password, &new_password).await
}

async fn enable(pool: &SqlitePool, password: &str) -> Result<(), String> {
    if password.len() < 8 {
        return Err("Password must be at least 8 characters long".to_string());
    }

    let _guard = KEY_CHANGE.lock().await;
    if is_enabled(pool).await? {
        return Err("Encryption is already enabled".to_string());
    }

    install_new_key(pool, password).await?;
    println!("✅ Encryption enabled successfully");
    Ok(())
}

async fn unlock(pool: &SqlitePool, password: &str) -> Result<(), String> {
    let _guard = KEY_CHANGE.lock().await;

    match check_password(pool, password).await? {
        PasswordCheck::Invalid => return Err("Invalid password".to_string()),
        PasswordCheck::Valid(key) => {
            set_data_key(key);
            // Retry a cleanup that failed or was interrupted
            if get_setting(pool, CLEANUP_PENDING).await?.as_deref() == Some("true") {
                purge_deleted_data(pool).await;
            }
        }
        PasswordCheck::ValidLegacy => {
            tracing::info!("Replacing the exposed encryption key of the old format");
            install_new_key(pool, password).await?;
        }
    }

    println!("🔓 Encryption unlocked successfully");
    Ok(())
}

async fn disable(pool: &SqlitePool, password: &str) -> Result<(), String> {
    let _guard = KEY_CHANGE.lock().await;

    if let PasswordCheck::Invalid = check_password(pool, password).await? {
        return Err("Invalid password".to_string());
    }

    replace_stored_key(pool, None)
        .await
        .map_err(|e| format!("Failed to disable encryption: {}", e))?;
    lock_encryption();
    purge_deleted_data(pool).await;

    println!("🔓 Encryption disabled");
    Ok(())
}

async fn change_password(
    pool: &SqlitePool,
    old_password: &str,
    new_password: &str,
) -> Result<(), String> {
    if new_password.len() < 8 {
        return Err("New password must be at least 8 characters long".to_string());
    }

    let _guard = KEY_CHANGE.lock().await;

    if let PasswordCheck::Invalid = check_password(pool, old_password).await? {
        return Err("Invalid old password".to_string());
    }

    install_new_key(pool, new_password).await?;
    tracing::info!(
        "✅ Master password changed successfully. Email cache and sync state have been deleted."
    );
    Ok(())
}

/// Check a master password, and recover the data key if it is correct
async fn check_password(pool: &SqlitePool, password: &str) -> Result<PasswordCheck, String> {
    if !is_enabled(pool).await? {
        return Err("Encryption is not enabled".to_string());
    }

    if let Some(ciphertext) = get_setting(pool, WRAPPED_DATA_KEY).await? {
        let salt = get_setting(pool, ENCRYPTION_SALT)
            .await?
            .ok_or("Encryption salt not found")?;
        return match unwrap_data_key(password, &WrappedKey { salt, ciphertext }) {
            Ok(key) => Ok(PasswordCheck::Valid(key)),
            Err(EncryptionError::DecryptionFailed) => Ok(PasswordCheck::Invalid),
            Err(e) => Err(format!("Failed to unlock encryption: {}", e)),
        };
    }

    let legacy_hash = get_setting(pool, LEGACY_PASSWORD_HASH)
        .await?
        .ok_or("Encryption key not found")?;
    match verify_legacy_password(password, &legacy_hash) {
        Ok(true) => Ok(PasswordCheck::ValidLegacy),
        Ok(false) => Ok(PasswordCheck::Invalid),
        Err(e) => Err(format!("Password verification failed: {}", e)),
    }
}

/// Switch to a new random data key that is protected by this password, and unlock encryption
/// The mail cache is only a copy of server mail, so it is deleted instead of re-encrypted
async fn install_new_key(pool: &SqlitePool, password: &str) -> Result<(), String> {
    let (key, wrapped_key) = create_data_key(password)
        .map_err(|e| format!("Failed to create the encryption key: {}", e))?;

    replace_stored_key(pool, Some(&wrapped_key))
        .await
        .map_err(|e| format!("Failed to save the encryption key: {}", e))?;
    set_data_key(key);
    purge_deleted_data(pool).await;
    Ok(())
}

/// Replace the stored key, or remove it to disable encryption, and delete all cached mail
/// Changes everything or nothing
async fn replace_stored_key(
    pool: &SqlitePool,
    wrapped_key: Option<&WrappedKey>,
) -> Result<(), sqlx::Error> {
    let (salt, ciphertext) = match wrapped_key {
        Some(key) => (key.salt.as_str(), key.ciphertext.as_str()),
        None => ("", ""),
    };
    let enabled = if wrapped_key.is_some() {
        "true"
    } else {
        "false"
    };

    let mut tx = pool.begin().await?;
    clear_mail_cache(&mut tx).await?;
    set_setting(&mut *tx, ENCRYPTION_ENABLED, enabled).await?;
    set_setting(&mut *tx, ENCRYPTION_SALT, salt).await?;
    set_setting(&mut *tx, WRAPPED_DATA_KEY, ciphertext).await?;
    set_setting(&mut *tx, LEGACY_PASSWORD_HASH, "").await?;
    set_setting(&mut *tx, CLEANUP_PENDING, "true").await?;
    tx.commit().await
}

/// Delete all cached mail, and the sync state so that it is downloaded again
async fn clear_mail_cache(tx: &mut Transaction<'_, Sqlite>) -> Result<(), sqlx::Error> {
    for statement in [
        "DELETE FROM attachments",
        "DELETE FROM emails",
        "DELETE FROM sync_status",
    ] {
        sqlx::query(statement).execute(&mut **tx).await?;
    }
    Ok(())
}

/// Remove deleted mail and old key material from the database files
/// A failure is not fatal for the caller: the cleanup stays pending and the next unlock
/// tries it again
async fn purge_deleted_data(pool: &SqlitePool) {
    if let Err(e) = try_purge_deleted_data(pool).await {
        tracing::warn!(error = %e, "Failed to purge deleted data, will retry at next unlock");
    }
}

async fn try_purge_deleted_data(pool: &SqlitePool) -> Result<(), String> {
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;

    // DELETE and UPDATE leave the old content in free pages. VACUUM rebuilds the file without it.
    sqlx::query("VACUUM")
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;

    // The WAL holds old pages until it is truncated
    let (busy, _, _) = sqlx::query_as::<_, (i64, i64, i64)>("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
    if busy != 0 {
        return Err("the database is in use".to_string());
    }

    set_setting(&mut *conn, CLEANUP_PENDING, "false")
        .await
        .map_err(|e| e.to_string())
}

/// Check if the content of cached mail is encrypted
///
/// Fails while encryption is enabled but locked: the cache cannot be read then, and writing to
/// it would store mail in plaintext. Check this before every access to cached content.
pub async fn is_cache_encrypted(pool: &SqlitePool) -> Result<bool, String> {
    if !is_enabled(pool).await? {
        return Ok(false);
    }
    if !is_encryption_unlocked() {
        return Err("Encryption is locked. Unlock it in Settings to access your mail".to_string());
    }
    Ok(true)
}

async fn is_enabled(pool: &SqlitePool) -> Result<bool, String> {
    Ok(get_setting(pool, ENCRYPTION_ENABLED).await?.as_deref() == Some("true"))
}

/// Read a setting. A missing and an empty value are the same.
async fn get_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>, String> {
    let value = sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("Failed to read setting {}: {}", key, e))?;
    Ok(value.filter(|v| !v.is_empty()))
}

async fn set_setting(
    executor: impl SqliteExecutor<'_>,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?)
        ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(executor)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encryption::{decrypt, encrypt, TEST_LOCK};
    use argon2::password_hash::{PasswordHasher, SaltString};
    use argon2::Argon2;
    use base64::engine::general_purpose::{STANDARD as BASE64, STANDARD_NO_PAD};
    use base64::Engine;
    use std::path::Path;
    use tempfile::TempDir;

    const PASSWORD: &str = "correct horse battery";
    const DRAFT: &str = "draft that must be kept";

    /// A database file with the production schema, an account, a draft and a changed setting
    async fn test_db() -> (TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::open(&dir.path().join("test.db")).await.unwrap();
        sqlx::query(
            "INSERT INTO accounts (id, email, imap_server, imap_port, smtp_server, smtp_port)
            VALUES (1, 'user@example.com', 'imap.example.com', 993, 'smtp.example.com', 465)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO drafts (account_id, to_addr, subject, body, created_at, updated_at)
            VALUES (1, 'to@example.com', 'Draft', ?, 0, 0)",
        )
        .bind(DRAFT)
        .execute(&pool)
        .await
        .unwrap();
        set_setting(&pool, "sync_interval", "900").await.unwrap();
        (dir, pool)
    }

    /// Cache an email with an attachment, both with this stored content
    async fn cache_mail(pool: &SqlitePool, content: &str) {
        sqlx::query(
            "INSERT INTO emails
            (id, account_id, folder_name, uid, subject, from_addr, to_addr, date, timestamp, body, synced_at)
            VALUES (1, 1, 'INBOX', 1, ?1, 'from@example.com', 'user@example.com', '', 0, ?1, 0)",
        )
        .bind(content)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO attachments (email_id, filename, content_type, size, data)
            VALUES (1, 'a.txt', 'text/plain', 1, ?)",
        )
        .bind(content.as_bytes())
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO sync_status (account_id, folder_name, last_sync_time, uidvalidity, highest_uid)
            VALUES (1, 'INBOX', 1, 1, 1)",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    async fn cached_body(pool: &SqlitePool) -> String {
        sqlx::query_scalar("SELECT body FROM emails WHERE id = 1")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn count(pool: &SqlitePool, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {}", table))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn assert_only_mail_cache_deleted(pool: &SqlitePool) {
        for table in ["emails", "attachments", "sync_status"] {
            assert_eq!(count(pool, table).await, 0, "{} must be empty", table);
        }
        assert_eq!(count(pool, "accounts").await, 1);
        let draft: String = sqlx::query_scalar("SELECT body FROM drafts")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(draft, DRAFT);
        assert_eq!(
            get_setting(pool, "sync_interval").await.unwrap().as_deref(),
            Some("900")
        );
    }

    /// Search the database, WAL and shared memory files
    fn files_contain(dir: &Path, needle: &[u8]) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            let content = std::fs::read(entry.unwrap().path()).unwrap();
            content.windows(needle.len()).any(|w| w == needle)
        })
    }

    /// Search for a key in raw, hex and base64 form
    /// Unpadded base64 also matches the padded form and the hash part of a PHC string
    fn files_contain_key(dir: &Path, key: &DataKey) -> bool {
        files_contain(dir, key.as_ref())
            || files_contain(dir, hex::encode(**key).as_bytes())
            || files_contain(dir, STANDARD_NO_PAD.encode(**key).as_bytes())
    }

    async fn current_key(pool: &SqlitePool, password: &str) -> DataKey {
        match check_password(pool, password).await.unwrap() {
            PasswordCheck::Valid(key) => key,
            _ => panic!("expected a valid password and the new format"),
        }
    }

    /// Enable encryption like version 1.0.1 and return its key
    async fn enable_legacy(pool: &SqlitePool, password: &str) -> DataKey {
        let salt = [7u8; 16];
        let salt_string = SaltString::encode_b64(&salt).unwrap();
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt_string)
            .unwrap();
        for (key, value) in [
            (ENCRYPTION_ENABLED, "true"),
            (ENCRYPTION_SALT, &BASE64.encode(salt)),
            (LEGACY_PASSWORD_HASH, &hash.to_string()),
        ] {
            set_setting(pool, key, value).await.unwrap();
        }
        DataKey::new(hash.hash.unwrap().as_bytes().try_into().unwrap())
    }

    #[tokio::test]
    async fn stored_data_does_not_contain_the_key() {
        let _guard = TEST_LOCK.lock().await;
        let (dir, pool) = test_db().await;

        enable(&pool, PASSWORD).await.unwrap();

        let key = current_key(&pool, PASSWORD).await;
        assert!(!files_contain_key(dir.path(), &key));
        assert_eq!(
            get_setting(&pool, LEGACY_PASSWORD_HASH).await.unwrap(),
            None
        );
        // The key must be random, not a function of the password and the stored salt
        let salt = get_setting(&pool, ENCRYPTION_SALT).await.unwrap().unwrap();
        let mut derived = [0u8; 32];
        Argon2::default()
            .hash_password_into(
                PASSWORD.as_bytes(),
                &BASE64.decode(salt).unwrap(),
                &mut derived,
            )
            .unwrap();
        assert_ne!(derived, *key);
        assert!(!files_contain_key(dir.path(), &DataKey::new(derived)));
    }

    #[tokio::test]
    async fn mail_cached_after_enabling_survives_lock_and_unlock() {
        let _guard = TEST_LOCK.lock().await;
        let (_dir, pool) = test_db().await;

        enable(&pool, PASSWORD).await.unwrap();
        cache_mail(&pool, &encrypt("secret body").unwrap()).await;
        lock_encryption();
        assert!(decrypt(&cached_body(&pool).await).is_err());

        unlock(&pool, PASSWORD).await.unwrap();
        assert_eq!(decrypt(&cached_body(&pool).await).unwrap(), "secret body");
    }

    #[tokio::test]
    async fn wrong_password_is_rejected() {
        let _guard = TEST_LOCK.lock().await;
        let (_dir, pool) = test_db().await;
        enable(&pool, PASSWORD).await.unwrap();
        lock_encryption();

        for wrong in ["", "wrong password", "correct horse batterY"] {
            assert_eq!(unlock(&pool, wrong).await.unwrap_err(), "Invalid password");
            assert_eq!(disable(&pool, wrong).await.unwrap_err(), "Invalid password");
            assert_eq!(
                change_password(&pool, wrong, "another password")
                    .await
                    .unwrap_err(),
                "Invalid old password"
            );
            assert!(!is_encryption_unlocked());
        }
        unlock(&pool, PASSWORD).await.unwrap();
    }

    #[tokio::test]
    async fn legacy_database_is_migrated_on_unlock() {
        let _guard = TEST_LOCK.lock().await;
        let (dir, pool) = test_db().await;
        let old_key = enable_legacy(&pool, PASSWORD).await;
        set_data_key(old_key.clone());
        let old_ciphertext = encrypt("old secret").unwrap();
        cache_mail(&pool, &old_ciphertext).await;
        lock_encryption();
        // This is the defect: the old key is readable without the password
        assert!(files_contain_key(dir.path(), &old_key));
        assert!(files_contain(dir.path(), old_ciphertext.as_bytes()));

        // A wrong password changes nothing
        assert_eq!(
            unlock(&pool, "wrong password").await.unwrap_err(),
            "Invalid password"
        );
        assert!(!is_encryption_unlocked());
        assert_eq!(cached_body(&pool).await, old_ciphertext);

        unlock(&pool, PASSWORD).await.unwrap();

        assert_only_mail_cache_deleted(&pool).await;
        assert_eq!(
            get_setting(&pool, LEGACY_PASSWORD_HASH).await.unwrap(),
            None
        );
        assert!(decrypt(&old_ciphertext).is_err(), "the key must be rotated");
        assert!(!files_contain_key(dir.path(), &old_key));
        assert!(!files_contain(dir.path(), old_ciphertext.as_bytes()));

        // The new format works, and unlocking again does not clear the cache again
        cache_mail(&pool, &encrypt("new secret").unwrap()).await;
        lock_encryption();
        unlock(&pool, PASSWORD).await.unwrap();
        assert_eq!(decrypt(&cached_body(&pool).await).unwrap(), "new secret");
    }

    #[tokio::test]
    async fn enabling_removes_plaintext_mail() {
        let _guard = TEST_LOCK.lock().await;
        let (dir, pool) = test_db().await;
        let plaintext = "cached before encryption was enabled";
        cache_mail(&pool, plaintext).await;
        assert!(files_contain(dir.path(), plaintext.as_bytes()));

        enable(&pool, PASSWORD).await.unwrap();

        assert_only_mail_cache_deleted(&pool).await;
        assert!(!files_contain(dir.path(), plaintext.as_bytes()));
    }

    #[tokio::test]
    async fn changing_the_password_rotates_the_key() {
        let _guard = TEST_LOCK.lock().await;
        let (dir, pool) = test_db().await;
        enable(&pool, PASSWORD).await.unwrap();
        let old_wrapped_key = get_setting(&pool, WRAPPED_DATA_KEY).await.unwrap().unwrap();
        let old_ciphertext = encrypt("old secret").unwrap();
        cache_mail(&pool, &old_ciphertext).await;

        change_password(&pool, PASSWORD, "another password")
            .await
            .unwrap();

        assert_only_mail_cache_deleted(&pool).await;
        assert!(decrypt(&old_ciphertext).is_err());
        assert!(!files_contain(dir.path(), old_wrapped_key.as_bytes()));
        let encrypted = encrypt("new secret").unwrap();
        lock_encryption();
        assert!(unlock(&pool, PASSWORD).await.is_err());
        unlock(&pool, "another password").await.unwrap();
        assert_eq!(decrypt(&encrypted).unwrap(), "new secret");
    }

    #[tokio::test]
    async fn disabling_a_legacy_database_removes_the_exposed_key() {
        let _guard = TEST_LOCK.lock().await;
        let (dir, pool) = test_db().await;
        let old_key = enable_legacy(&pool, PASSWORD).await;
        cache_mail(&pool, "ciphertext").await;

        disable(&pool, PASSWORD).await.unwrap();

        assert!(!is_enabled(&pool).await.unwrap());
        assert!(!is_encryption_unlocked());
        assert_only_mail_cache_deleted(&pool).await;
        assert!(!files_contain_key(dir.path(), &old_key));
    }

    #[tokio::test]
    async fn interrupted_cleanup_is_retried_on_unlock() {
        let _guard = TEST_LOCK.lock().await;
        let (dir, pool) = test_db().await;
        let old_key = enable_legacy(&pool, PASSWORD).await;

        // An open read transaction prevents truncating the WAL
        let mut reader = pool.begin().await.unwrap();
        sqlx::query("SELECT * FROM settings")
            .fetch_all(&mut *reader)
            .await
            .unwrap();
        unlock(&pool, PASSWORD).await.unwrap();
        assert!(files_contain_key(dir.path(), &old_key));
        reader.rollback().await.unwrap();

        unlock(&pool, PASSWORD).await.unwrap();
        assert!(!files_contain_key(dir.path(), &old_key));
        assert_eq!(
            get_setting(&pool, CLEANUP_PENDING)
                .await
                .unwrap()
                .as_deref(),
            Some("false")
        );
    }
}
