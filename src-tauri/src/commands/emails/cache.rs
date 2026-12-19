// Database cache operations for emails
// This module handles storing and retrieving emails from local SQLite database

use crate::commands::encryption_manager::is_cache_encrypted;
use crate::db;
use crate::encryption::{decrypt, encrypt, encrypt_bytes};
use crate::models::{Attachment, EmailHeader};
use chrono::Utc;
use tauri::command;

/// Save emails to database cache
pub async fn save_emails_to_cache(
    account_id: i32,
    folder_name: &str,
    emails: &[EmailHeader],
) -> Result<(), String> {
    let pool = db::pool();
    let current_time = Utc::now().timestamp();

    let encrypted = is_cache_encrypted(&pool).await?;

    for email in emails {
        // Encrypt subject if encryption is enabled
        let subject_to_store = if encrypted {
            encrypt(&email.subject).map_err(|e| format!("Failed to encrypt subject: {}", e))?
        } else {
            email.subject.clone()
        };

        // Use INSERT with ON CONFLICT to preserve cached body
        let result = sqlx::query(
            "INSERT INTO emails
            (account_id, folder_name, uid, subject, from_addr, to_addr, cc_addr, date, timestamp, has_attachments, seen, flagged, synced_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(account_id, folder_name, uid) DO UPDATE SET
                subject = excluded.subject,
                from_addr = excluded.from_addr,
                to_addr = excluded.to_addr,
                cc_addr = excluded.cc_addr,
                date = excluded.date,
                timestamp = excluded.timestamp,
                has_attachments = excluded.has_attachments,
                seen = excluded.seen,
                flagged = excluded.flagged,
                synced_at = excluded.synced_at",
        )
        .bind(account_id)
        .bind(folder_name)
        .bind(email.uid as i64)
        .bind(&subject_to_store)
        .bind(&email.from)
        .bind(&email.to)
        .bind(&email.cc)
        .bind(&email.date)
        .bind(email.timestamp)
        .bind(None::<i64>)  // has_attachments: NULL (未检查), 后台任务会填充
        .bind(email.seen as i64)
        .bind(email.flagged as i64)
        .bind(current_time)
        .execute(pool.as_ref())
        .await;

        // Only log if there's an error
        if let Err(e) = result {
            eprintln!("❌ Failed to save email UID {} to cache: {}", email.uid, e);
            return Err(format!(
                "Failed to save email UID {} to cache: {}",
                email.uid, e
            ));
        }
    }

    println!(
        "✅ Saved {} emails to cache for folder {}",
        emails.len(),
        folder_name
    );
    Ok(())
}

/// Load emails from database cache
#[command]
pub async fn load_emails_from_cache(
    account_id: i32,
    folder: Option<String>,
) -> Result<Vec<EmailHeader>, String> {
    let folder_name = folder.unwrap_or_else(|| "INBOX".to_string());
    println!(
        "Loading emails from cache for account {} folder {}",
        account_id, folder_name
    );

    let pool = db::pool();

    let rows = sqlx::query_as::<_, (i64, String, String, String, Option<String>, String, i64, i64, i64, i64)>(
        "SELECT uid, subject, from_addr, to_addr, cc_addr, date, timestamp, COALESCE(has_attachments, 0), COALESCE(seen, 0), COALESCE(flagged, 0)
        FROM emails
        WHERE account_id = ? AND folder_name = ?
        ORDER BY timestamp DESC",
    )
    .bind(account_id)
    .bind(&folder_name)
    .fetch_all(pool.as_ref())
    .await
    .map_err(|e| format!("Failed to load emails from cache: {}", e))?;

    let encrypted = is_cache_encrypted(&pool).await?;

    let emails: Vec<EmailHeader> = rows
        .into_iter()
        .map(
            |(uid, subject, from, to, cc, date, timestamp, has_attachments, seen, flagged)| {
                // Decrypt subject if encryption is enabled
                let decrypted_subject = if encrypted {
                    decrypt(&subject).unwrap_or_else(|e| {
                        tracing::warn!(
                            "Failed to decrypt subject for UID {} (might be during re-encryption): {}. Using placeholder.",
                            uid,
                            e
                        );
                        // Return a placeholder subject so user can still see the email in the list
                        format!("[Subject temporarily unavailable - UID {}]", uid)
                    })
                } else {
                    subject
                };

                EmailHeader {
                    uid: uid as u32,
                    subject: decrypted_subject,
                    from,
                    to,
                    cc: cc.unwrap_or_default(),
                    date,
                    timestamp,
                    has_attachments: has_attachments != 0,
                    seen: seen != 0,
                    flagged: flagged != 0,
                }
            },
        )
        .collect();

    println!(
        "✅ Loaded {} emails from cache for folder {}",
        emails.len(),
        folder_name
    );
    Ok(emails)
}

/// Save email body to cache
pub async fn save_email_body_to_cache(
    account_id: i32,
    folder_name: &str,
    uid: u32,
    body: &str,
) -> Result<(), String> {
    let pool = db::pool();

    let encrypted = is_cache_encrypted(&pool).await?;

    // Encrypt body if encryption is enabled
    let body_to_store = if encrypted {
        encrypt(body).map_err(|e| format!("Failed to encrypt body: {}", e))?
    } else {
        body.to_string()
    };

    sqlx::query("UPDATE emails SET body = ? WHERE account_id = ? AND folder_name = ? AND uid = ?")
        .bind(&body_to_store)
        .bind(account_id)
        .bind(folder_name)
        .bind(uid as i64)
        .execute(pool.as_ref())
        .await
        .map_err(|e| format!("Failed to save body to cache: {}", e))?;

    println!(
        "✅ Saved body to cache for UID {} (encrypted: {})",
        uid, encrypted
    );
    Ok(())
}

/// Load email body from cache
pub async fn load_email_body_from_cache(
    account_id: i32,
    folder_name: &str,
    uid: u32,
) -> Result<Option<String>, String> {
    let pool = db::pool();

    let result = sqlx::query_as::<_, (Option<String>,)>(
        "SELECT body FROM emails WHERE account_id = ? AND folder_name = ? AND uid = ?",
    )
    .bind(account_id)
    .bind(folder_name)
    .bind(uid as i64)
    .fetch_optional(pool.as_ref())
    .await
    .map_err(|e| format!("Failed to load body from cache: {}", e))?;

    let encrypted = is_cache_encrypted(&pool).await?;

    // Decrypt body if encryption is enabled
    if let Some((Some(body),)) = result {
        if encrypted {
            match decrypt(&body) {
                Ok(decrypted_body) => Ok(Some(decrypted_body)),
                Err(e) => {
                    // Decryption failed - this could happen during password change re-encryption
                    // Return None to trigger a fresh fetch from server
                    tracing::warn!(
                        "Failed to decrypt body for UID {} (might be during re-encryption): {}. Will fetch from server.",
                        uid,
                        e
                    );
                    Ok(None)
                }
            }
        } else {
            Ok(Some(body))
        }
    } else {
        Ok(None)
    }
}

/// Save raw email headers to cache
pub async fn save_raw_headers_to_cache(
    account_id: i32,
    folder_name: &str,
    uid: u32,
    raw_headers: &str,
) -> Result<(), String> {
    let pool = db::pool();

    let encrypted = is_cache_encrypted(&pool).await?;

    // Encrypt headers if encryption is enabled
    let headers_to_store = if encrypted {
        encrypt(raw_headers).map_err(|e| format!("Failed to encrypt headers: {}", e))?
    } else {
        raw_headers.to_string()
    };

    sqlx::query(
        "UPDATE emails SET raw_headers = ? WHERE account_id = ? AND folder_name = ? AND uid = ?",
    )
    .bind(&headers_to_store)
    .bind(account_id)
    .bind(folder_name)
    .bind(uid as i64)
    .execute(pool.as_ref())
    .await
    .map_err(|e| format!("Failed to save raw headers to cache: {}", e))?;

    tracing::debug!(
        "✅ Saved raw headers to cache for UID {} (encrypted: {})",
        uid,
        encrypted
    );
    Ok(())
}

/// Load raw email headers from cache
pub async fn load_raw_headers_from_cache(
    account_id: i32,
    folder_name: &str,
    uid: u32,
) -> Result<Option<String>, String> {
    let pool = db::pool();

    let result = sqlx::query_as::<_, (Option<String>,)>(
        "SELECT raw_headers FROM emails WHERE account_id = ? AND folder_name = ? AND uid = ?",
    )
    .bind(account_id)
    .bind(folder_name)
    .bind(uid as i64)
    .fetch_optional(pool.as_ref())
    .await
    .map_err(|e| format!("Failed to load raw headers from cache: {}", e))?;

    let encrypted = is_cache_encrypted(&pool).await?;

    // Decrypt headers if encryption is enabled
    if let Some((Some(headers),)) = result {
        if encrypted {
            match decrypt(&headers) {
                Ok(decrypted_headers) => Ok(Some(decrypted_headers)),
                Err(e) => {
                    tracing::warn!(
                        "Failed to decrypt headers for UID {} (might be during re-encryption): {}. Will fetch from server.",
                        uid,
                        e
                    );
                    Ok(None)
                }
            }
        } else {
            Ok(Some(headers))
        }
    } else {
        Ok(None)
    }
}

/// Save attachments to database
pub async fn save_attachments_to_cache(
    email_id: i64,
    attachments: &[Attachment],
) -> Result<(), String> {
    let pool = db::pool();

    let encrypted = is_cache_encrypted(&pool).await?;

    for attachment in attachments {
        if let Some(ref data) = attachment.data {
            // Encrypt attachment data if encryption is enabled
            let data_to_store = if encrypted {
                // Encrypt and store as base64 string in BLOB field
                let encrypted = encrypt_bytes(data)
                    .map_err(|e| format!("Failed to encrypt attachment: {}", e))?;
                encrypted.as_bytes().to_vec()
            } else {
                data.clone()
            };

            sqlx::query(
                "INSERT INTO attachments (email_id, filename, content_type, size, data)
                VALUES (?, ?, ?, ?, ?)",
            )
            .bind(email_id)
            .bind(&attachment.filename)
            .bind(&attachment.content_type)
            .bind(attachment.size)
            .bind(&data_to_store)
            .execute(pool.as_ref())
            .await
            .map_err(|e| format!("Failed to save attachment: {}", e))?;
        }
    }

    println!(
        "✅ Saved {} attachments to cache (encrypted: {})",
        attachments.len(),
        encrypted
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{
        download_attachment, enable_encryption, lock_encryption_command, save_attachment_to_file,
        unlock_encryption_with_password,
    };
    use crate::encryption::TEST_LOCK;

    const PASSWORD: &str = "correct horse battery";
    const SECRET: &str = "confidential mail content";

    fn email(uid: u32) -> EmailHeader {
        EmailHeader {
            uid,
            subject: SECRET.to_string(),
            from: "from@example.com".to_string(),
            to: "user@example.com".to_string(),
            cc: String::new(),
            date: String::new(),
            timestamp: 0,
            has_attachments: false,
            seen: false,
            flagged: false,
        }
    }

    fn attachment() -> Attachment {
        Attachment {
            id: None,
            filename: "a.txt".to_string(),
            content_type: "text/plain".to_string(),
            size: SECRET.len() as i64,
            data: Some(SECRET.as_bytes().to_vec()),
        }
    }

    /// The real cache functions use the global database, so this is one test
    #[tokio::test]
    async fn locked_cache_rejects_mail_content() {
        let _guard = TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let pool = db::open(&dir.path().join("test.db")).await.unwrap();
        db::set_pool_for_test(pool.clone());
        sqlx::query(
            "INSERT INTO accounts (id, email, imap_server, imap_port, smtp_server, smtp_port)
            VALUES (1, 'user@example.com', 'imap.example.com', 993, 'smtp.example.com', 465)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // Unlocked: everything can be stored and read back
        enable_encryption(PASSWORD.to_string()).await.unwrap();
        save_emails_to_cache(1, "INBOX", &[email(1)]).await.unwrap();
        save_email_body_to_cache(1, "INBOX", 1, SECRET)
            .await
            .unwrap();
        save_raw_headers_to_cache(1, "INBOX", 1, SECRET)
            .await
            .unwrap();
        save_attachments_to_cache(1, &[attachment()]).await.unwrap();

        // Locked: every write and read of mail content fails
        lock_encryption_command();
        assert!(save_emails_to_cache(1, "INBOX", &[email(1), email(2)])
            .await
            .is_err());
        assert!(save_email_body_to_cache(1, "INBOX", 1, SECRET)
            .await
            .is_err());
        assert!(save_raw_headers_to_cache(1, "INBOX", 1, SECRET)
            .await
            .is_err());
        assert!(save_attachments_to_cache(1, &[attachment()]).await.is_err());
        assert!(load_emails_from_cache(1, None).await.is_err());
        assert!(load_email_body_from_cache(1, "INBOX", 1).await.is_err());
        assert!(load_raw_headers_from_cache(1, "INBOX", 1).await.is_err());
        assert!(download_attachment(1).await.is_err());
        let file = dir.path().join("saved.txt");
        assert!(
            save_attachment_to_file(1, file.to_str().unwrap().to_string())
                .await
                .is_err()
        );
        assert!(!file.exists());
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let content = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!content
                .windows(SECRET.len())
                .any(|w| w == SECRET.as_bytes()));
        }

        // Unlocked again: the content from before is intact
        unlock_encryption_with_password(PASSWORD.to_string())
            .await
            .unwrap();
        let emails = load_emails_from_cache(1, None).await.unwrap();
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].subject, SECRET);
        for content in [
            load_email_body_from_cache(1, "INBOX", 1).await,
            load_raw_headers_from_cache(1, "INBOX", 1).await,
        ] {
            assert_eq!(content.unwrap().as_deref(), Some(SECRET));
        }
        assert_eq!(
            download_attachment(1).await.unwrap().data.as_deref(),
            Some(SECRET.as_bytes())
        );

        pool.close().await;
    }
}
