//! Compares the local copy of an account with the server, over a connection of its own.
//!
//! Nothing here contains addresses, subjects or names of folders, so all of it can be logged.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mail_engine::{Accounts, Connector, Result, Store};
use mail_proto::{
    ErrorKind,
    imap::{ImapError, ImapSession, Item, UidSet},
};
use mail_store::{
    folders::{self, Folder},
    messages::Flags,
    operations,
};

/// How many messages are asked about at once.
const BATCH: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// The server has a folder that is unknown here.
    FolderMissing,
    /// The server does not have this folder anymore.
    FolderExtra,
    /// The UIDs of the folder belong to an earlier version of it.
    FolderReset,
    /// The server has a message that is not here.
    Missing,
    /// The server does not have this message anymore.
    Extra,
    /// The message is read, starred, answered or a draft in only one of the two places.
    Flags,
}

/// Something that is not the same here and on the server. That is normal for a while after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Difference {
    pub kind: Kind,
    /// The local ID. 0 if the folder has none.
    pub folder: i64,
    /// 0 if this is about the whole folder.
    pub uid: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub folders: usize,
    /// Folders whose history is not complete yet. Older messages are not compared there.
    pub incomplete: usize,
    /// Folders that the server refuses to open.
    pub refused: usize,
    /// Messages on the server, counted in every folder.
    pub on_server: usize,
    pub local: usize,
    /// How many messages the largest folder on the server has.
    pub largest: usize,
    /// Without it, changes of older flags are only noticed after hours.
    pub has_condstore: bool,
    /// Changes by the user that the server does not have yet. They are not differences.
    pub waiting: u32,
    pub differences: BTreeSet<Difference>,
}

type Messages = BTreeMap<u32, Flags>;

/// Only reads from the server.
pub async fn audit(
    store: &Store,
    accounts: &Accounts,
    connector: &Connector,
    account: i64,
) -> Result<Report> {
    let mut connection = accounts.connect(account, connector).await?;
    let mut report = Report {
        has_condstore: connection.capabilities().has("CONDSTORE"),
        ..Report::default()
    };
    let known = store.read(move |tx| folders::list(tx, account)).await?;
    let mut known: HashMap<_, _> = known
        .into_iter()
        .map(|folder| (folder.remote_name.clone(), folder))
        .collect();
    for remote in connection.list_folders().await? {
        let local = known.remove(&remote.name);
        if !remote.selectable {
            continue;
        }
        report.folders += 1;
        let Some(local) = local else {
            report.add(Kind::FolderMissing, 0, 0);
            continue;
        };
        match read_folder(&mut connection, &remote.name).await {
            Ok((uid_validity, messages)) => {
                let place = (account, local.id);
                compare_folder(store, &mut report, place, uid_validity, &messages).await?;
            }
            // Sync skips these folders too.
            Err(error @ ImapError::Refused(_)) if error.kind() == ErrorKind::Permanent => {
                report.refused += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
    for folder in known.values() {
        report.add(Kind::FolderExtra, folder.id, 0);
    }
    report.waiting = store
        .read(move |tx| operations::count_waiting(tx, account))
        .await?;
    // Everything is known, so it does not matter if this fails.
    let _ = connection.logout().await;
    Ok(report)
}

/// Returns the UIDVALIDITY and the messages of a folder. Messages without flags are those that the
/// server does not describe.
async fn read_folder(
    connection: &mut impl ImapSession,
    name: &str,
) -> std::result::Result<(u32, BTreeMap<u32, Option<Flags>>), ImapError> {
    let selected = connection.select(name).await?;
    let mut messages = BTreeMap::new();
    if selected.exists == 0 {
        return Ok((selected.uid_validity, messages));
    }
    let uids = connection.existing_uids(&UidSet::starting_at(1)).await?;
    messages.extend(uids.iter().map(|&uid| (uid, None)));
    for batch in uids.chunks(BATCH) {
        let Some(batch) = UidSet::from_uids(batch.iter().copied()) else {
            continue;
        };
        for message in connection.fetch(&batch, &[Item::Flags]).await? {
            let flags = message.flags.map(|flags| Flags {
                seen: flags.seen,
                flagged: flags.flagged,
                answered: flags.answered,
                draft: flags.draft,
            });
            messages.insert(message.uid, flags);
        }
    }
    Ok((selected.uid_validity, messages))
}

async fn compare_folder(
    store: &Store,
    report: &mut Report,
    (account, id): (i64, i64),
    uid_validity: u32,
    server: &BTreeMap<u32, Option<Flags>>,
) -> Result<()> {
    report.on_server += server.len();
    report.largest = report.largest.max(server.len());
    // Read after the server, so that a sync meanwhile helps instead of causing differences.
    let read = store.read(move |tx| {
        let folder = folders::list(tx, account)?.into_iter().find(|f| f.id == id);
        let mut statement = tx.prepare(
            // Without the changes that the server does not have yet.
            "SELECT uid, ifnull(server_seen, seen), ifnull(server_flagged, flagged), answered, draft
             FROM placements WHERE folder_id = ?1 AND uid > 0",
        )?;
        let rows = statement.query_map([id], |row| {
            let flags = Flags {
                seen: row.get(1)?,
                flagged: row.get(2)?,
                answered: row.get(3)?,
                draft: row.get(4)?,
            };
            Ok((row.get(0)?, flags))
        })?;
        let messages = rows.collect::<mail_store::rusqlite::Result<Messages>>()?;
        let moved = "SELECT uid FROM departures WHERE folder_id = ?1 AND uid IS NOT NULL";
        let moved = tx
            .prepare(moved)?
            .query_map([id], |row| row.get(0))?
            .collect::<mail_store::rusqlite::Result<BTreeSet<u32>>>()?;
        Ok((folder, messages, moved))
    });
    let (folder, local, moved) = read.await?;
    report.local += local.len() + moved.len();
    let Some(folder) = folder else {
        report.add(Kind::FolderMissing, 0, 0);
        return Ok(());
    };
    if folder.backfill_uid_low != Some(1) {
        report.incomplete += 1;
    }
    if folder
        .uid_validity
        .is_some_and(|known| known != uid_validity)
    {
        report.add(Kind::FolderReset, id, 0);
        return Ok(());
    }
    let mut server = server.clone();
    server.retain(|uid, _| !moved.contains(uid));
    compare(report, &folder, &server, &local);
    Ok(())
}

fn compare(
    report: &mut Report,
    folder: &Folder,
    server: &BTreeMap<u32, Option<Flags>>,
    local: &Messages,
) {
    // Everything is still to come in a folder that was never synced.
    let low = folder.backfill_uid_low.unwrap_or(u32::MAX);
    for (&uid, flags) in server {
        match local.get(&uid) {
            None if uid >= low => report.add(Kind::Missing, folder.id, uid),
            Some(known) if flags.is_some_and(|flags| flags != *known) => {
                report.add(Kind::Flags, folder.id, uid);
            }
            _ => {}
        }
    }
    for &uid in local.keys().filter(|uid| !server.contains_key(uid)) {
        report.add(Kind::Extra, folder.id, uid);
    }
}

impl Report {
    fn add(&mut self, kind: Kind, folder: i64, uid: u32) {
        self.differences.insert(Difference { kind, folder, uid });
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.differences.iter().filter(|d| d.kind == kind).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(backfill_uid_low: Option<u32>) -> Folder {
        Folder {
            id: 7,
            remote_name: "INBOX".to_owned(),
            display_name: "INBOX".to_owned(),
            role: None,
            delimiter: None,
            selectable: true,
            uid_validity: Some(1),
            synced_uid_high: 9,
            backfill_uid_low,
            highest_modseq: None,
            last_reconciled_at: None,
        }
    }

    fn found(low: Option<u32>) -> Vec<(Kind, u32)> {
        let read = Flags {
            seen: true,
            ..Flags::default()
        };
        let unread = Flags::default();
        let server = [
            (2, Some(read)),
            (4, Some(read)),
            (5, Some(read)),
            (6, None),
            (9, Some(read)),
        ];
        let local = [(3, read), (4, read), (5, unread), (6, unread)];
        let mut report = Report::default();
        compare(&mut report, &folder(low), &server.into(), &local.into());
        report.differences.iter().map(|d| (d.kind, d.uid)).collect()
    }

    #[test]
    fn differences_are_found() {
        let expected = [
            (Kind::Missing, 2),
            (Kind::Missing, 9),
            (Kind::Extra, 3),
            (Kind::Flags, 5),
        ];
        assert_eq!(found(Some(1)), expected);
    }

    #[test]
    fn history_that_is_still_to_come_is_not_missing() {
        assert_eq!(found(Some(4))[0], (Kind::Missing, 9));
        assert_eq!(found(None)[0], (Kind::Extra, 3));
    }
}
