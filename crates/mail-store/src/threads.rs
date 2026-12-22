//! Conversations: messages that refer to each other, or to the same message, by their Message-IDs.
//!
//! All Message-IDs of a thread are linked to it (`thread_links`). A message joins the threads of
//! all IDs that it has or refers to, and connects them if there are several. The result does not
//! depend on the order in which messages arrive.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::{Result, folders::FolderRole, operations::Flag};

/// How many references of a message count. The first ones lead to the start of the thread and the
/// last ones to its neighbors. A header could have any number of them.
const MAX_REFERENCES: usize = 100;
/// How many messages of a conversation are shown.
const MAX_SHOWN: i64 = 500;

/// Puts a message into its thread. Call this after its headers were saved or completed.
pub(crate) fn assign(tx: &Transaction<'_>, message_id: i64) -> Result<i64> {
    let (account_id, headers, current) = tx
        .prepare_cached(
            "SELECT account_id, message_id_header, in_reply_to, references_json, thread_id
             FROM messages WHERE id = ?1",
        )?
        .query_row([message_id], |row| {
            let headers: [Option<String>; 3] = [row.get(1)?, row.get(2)?, row.get(3)?];
            Ok((
                row.get::<_, i64>(0)?,
                headers,
                row.get::<_, Option<i64>>(4)?,
            ))
        })?;
    let headers = links(headers);

    let mut find = tx.prepare_cached(
        "SELECT thread_id FROM thread_links WHERE account_id = ?1 AND header = ?2",
    )?;
    let mut threads = BTreeSet::from_iter(current);
    let mut new = Vec::new();
    for header in &headers {
        let thread = find.query_row(params![account_id, header], |row| row.get(0));
        match thread.optional()? {
            Some(thread) => {
                threads.insert(thread);
            }
            None => new.push(header),
        }
    }
    let thread = match threads.len() {
        0 => message_id,
        1 => *threads.first().expect("there is one"),
        _ => merge(tx, account_id, &threads)?,
    };
    let mut link = tx.prepare_cached(
        "INSERT INTO thread_links (account_id, header, thread_id) VALUES (?1, ?2, ?3)",
    )?;
    for header in new {
        link.execute(params![account_id, header, thread])?;
    }
    if current.is_none() {
        tx.prepare_cached("UPDATE messages SET thread_id = ?2 WHERE id = ?1")?
            .execute([message_id, thread])?;
    }
    Ok(thread)
}

/// All Message-IDs that a message has or refers to.
fn links([own, parent, references]: [Option<String>; 3]) -> BTreeSet<String> {
    let mut references: Vec<String> = references
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    if references.len() > MAX_REFERENCES {
        let half = MAX_REFERENCES / 2;
        references.drain(half..references.len() - half);
    }
    let all = references.into_iter().chain(own).chain(parent);
    all.filter(|header| !header.trim().is_empty()).collect()
}

/// Turns several threads into one, and returns it.
fn merge(tx: &Transaction<'_>, account_id: i64, threads: &BTreeSet<i64>) -> Result<i64> {
    // Changing the smaller ones is less work.
    let mut count = tx
        .prepare_cached("SELECT count(*) FROM messages WHERE account_id = ?1 AND thread_id = ?2")?;
    let mut largest = (0, 0);
    for &thread in threads {
        let messages: i64 = count.query_row([account_id, thread], |row| row.get(0))?;
        if messages >= largest.0 {
            largest = (messages, thread);
        }
    }
    let (_, kept) = largest;
    let mut folders = BTreeSet::new();
    for &thread in threads.iter().filter(|thread| **thread != kept) {
        let mut statement =
            tx.prepare_cached("SELECT DISTINCT folder_id FROM placements WHERE thread_id = ?1")?;
        for folder in statement.query_map([thread], |row| row.get(0))? {
            folders.insert(folder?);
        }
        for sql in [
            "UPDATE messages SET thread_id = ?3 WHERE account_id = ?1 AND thread_id = ?2",
            "UPDATE placements SET thread_id = ?3 WHERE ?1 = ?1 AND thread_id = ?2",
            "UPDATE thread_links SET thread_id = ?3 WHERE ?1 = ?1 AND thread_id = ?2",
        ] {
            tx.prepare_cached(sql)?
                .execute([account_id, thread, kept])?;
        }
    }
    for folder_id in folders {
        let latest = latest(tx, kept, folder_id, None)?.map(|(id, _)| id);
        tx.prepare_cached(
            "UPDATE placements SET is_latest = (id = ?3)
             WHERE thread_id = ?1 AND folder_id = ?2 AND is_latest <> (id = ?3)",
        )?
        .execute(params![kept, folder_id, latest])?;
    }
    Ok(kept)
}

/// The placement of the newest message of a thread in a folder and its date, not counting `except`.
fn latest(
    tx: &Transaction<'_>,
    thread_id: i64,
    folder_id: i64,
    except: Option<i64>,
) -> Result<Option<(i64, i64)>> {
    let latest = tx
        .prepare_cached(
            "SELECT id, received_at FROM placements
             WHERE thread_id = ?1 AND folder_id = ?2 AND id IS NOT ?3
             ORDER BY received_at DESC, id DESC LIMIT 1",
        )?
        .query_row(params![thread_id, folder_id, except], |row| {
            Ok((row.get(0)?, row.get(1)?))
        });
    Ok(latest.optional()?)
}

/// Marks a placement that was just added if it is the newest of its thread now.
pub(crate) fn placed(
    tx: &Transaction<'_>,
    placement_id: i64,
    thread_id: i64,
    folder_id: i64,
    received_at: i64,
) -> Result<()> {
    let before = latest(tx, thread_id, folder_id, Some(placement_id))?;
    if before.is_some_and(|(id, date)| (date, id) > (received_at, placement_id)) {
        return Ok(());
    }
    let mut mark = tx.prepare_cached("UPDATE placements SET is_latest = ?2 WHERE id = ?1")?;
    if let Some((id, _)) = before {
        mark.execute([id, 0])?;
    }
    mark.execute([placement_id, 1])?;
    Ok(())
}

/// The messages to change so that the rows of these conversations in the lists of `folders` show a
/// flag or not, as [`summary`] combines them. Whatever makes the row unread or starred goes away in
/// all messages, but only the newest one becomes unread or starred.
pub fn to_change(
    tx: &Transaction<'_>,
    threads: &[i64],
    folders: &[i64],
    flag: Flag,
    value: bool,
) -> Result<Vec<i64>> {
    let condition = match (flag, value) {
        (Flag::Seen, true) | (Flag::Flagged, false) => format!("{} <> ?3", flag.column()),
        (Flag::Seen, false) | (Flag::Flagged, true) => {
            format!("is_latest = 1 AND {} <> ?3", flag.column())
        }
    };
    let mut statement = tx.prepare_cached(&format!(
        "SELECT message_id FROM placements WHERE thread_id = ?1 AND folder_id = ?2 AND {condition}"
    ))?;
    let mut messages = Vec::new();
    for thread in threads {
        for folder in folders {
            for id in statement.query_map(params![thread, folder, value], |row| row.get(0))? {
                messages.push(id?);
            }
        }
    }
    Ok(messages)
}

/// The messages of conversations that are in these folders.
pub fn in_folders(tx: &Transaction<'_>, threads: &[i64], folders: &[i64]) -> Result<Vec<i64>> {
    let mut statement = tx.prepare_cached(
        "SELECT DISTINCT message_id FROM placements WHERE thread_id = ?1 AND folder_id = ?2",
    )?;
    let mut messages = Vec::new();
    for thread in threads {
        for folder in folders {
            for id in statement.query_map([thread, folder], |row| row.get(0))? {
                messages.push(id?);
            }
        }
    }
    Ok(messages)
}

/// What a list shows of a conversation in addition to its newest message.
pub(crate) struct Summary {
    /// How many messages [`messages`] returns, unless there are too many.
    pub size: u32,
    /// All messages in the folder are read.
    pub seen: bool,
    pub flagged: bool,
}

pub(crate) fn summary(tx: &Transaction<'_>, placement_id: i64) -> Result<Summary> {
    let summary = tx
        .prepare_cached(
            "SELECT
                 (SELECT count(DISTINCT message_id) FROM placements p
                  JOIN folders f ON f.id = p.folder_id
                  WHERE p.thread_id = here.thread_id
                      AND (here.is_removed OR f.role IS NULL OR f.role NOT IN (?2, ?3))),
                 min(p.seen), max(p.flagged)
             FROM (SELECT thread_id, folder_id, ifnull(role IN (?2, ?3), 0) AS is_removed
                   FROM placements JOIN folders ON folders.id = folder_id
                   WHERE placements.id = ?1) here
             CROSS JOIN placements p
                 ON p.thread_id = here.thread_id AND p.folder_id = here.folder_id",
        )?
        .query_row(
            params![placement_id, FolderRole::Junk, FolderRole::Trash],
            |row| {
                Ok(Summary {
                    size: row.get(0)?,
                    seen: row.get(1)?,
                    flagged: row.get(2)?,
                })
            },
        )?;
    Ok(summary)
}

/// The IDs of the messages in the conversation of a message, the newest first, from all folders of
/// the account. Messages in the trash or among junk are left out, unless this one is there as well.
/// Empty if the message is gone.
pub fn messages(tx: &Transaction<'_>, message_id: i64) -> Result<Vec<i64>> {
    let removed = params![message_id, FolderRole::Junk, FolderRole::Trash, MAX_SHOWN];
    let mut statement = tx.prepare_cached(
        "WITH kept AS MATERIALIZED (
             SELECT DISTINCT p.message_id AS id FROM placements p
             JOIN folders f ON f.id = p.folder_id
             WHERE p.thread_id = (SELECT thread_id FROM messages WHERE id = ?1)
                 AND (f.role IS NULL OR f.role NOT IN (?2, ?3)))
         SELECT m.id FROM messages m
         WHERE m.id IN (
             SELECT id FROM kept WHERE EXISTS (SELECT 1 FROM kept WHERE id = ?1)
             UNION ALL
             SELECT message_id FROM placements
             WHERE thread_id = (SELECT thread_id FROM messages WHERE id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM kept WHERE id = ?1))
         ORDER BY m.received_at DESC, m.id DESC LIMIT ?4",
    )?;
    let ids = statement.query_map(removed, |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}
