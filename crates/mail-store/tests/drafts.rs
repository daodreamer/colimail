//! Drafts, next to a server that loses answers and another mail program.

use std::collections::{BTreeMap, BTreeSet};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction, bodies,
    drafts::{self, Content, File, FileKind, Import, Next, Pace, Summary},
    folder_changes, folders,
    messages::{self, Flags, NewMessage, Rows},
    moves, operations,
    search::{self, Words},
    sorting::Section,
};
use tempfile::TempDir;

const PACE: Pace = Pace {
    quiet: 30,
    longest: 300,
    max_pause: 3600,
    large: 1000,
};
/// The folders for drafts, by account.
const DRAFTS: [i64; 3] = [0, 1, 3];
const TRASH: i64 = 2;

struct Fixture {
    store: Store,
    _dir: TempDir,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let setup = store.write(|tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                 imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0),
                    (2, 'b', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0),
                    (3, 'c', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0),
                    (4, 'd', 'gmail', 'oauth', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, delimiter, role,
                 found_role, uidvalidity, backfill_uid_low, last_reconciled_at)
             VALUES (1, 1, 'Drafts', 'Drafts', '/', 'drafts', 'drafts', 1, 1, 0),
                    (2, 1, 'Trash', 'Trash', '/', 'trash', 'trash', 1, 1, 0),
                    (3, 2, 'Drafts', 'Drafts', '/', 'drafts', 'drafts', 1, 1, 0),
                    (4, 3, 'INBOX', 'INBOX', '/', 'inbox', 'inbox', 1, 1, 0),
                    (5, 4, 'INBOX', 'INBOX', '/', 'inbox', 'inbox', 1, 1, 0);",
        )?;
        Ok(())
    });
    setup.await.unwrap();
    Fixture { store, _dir: dir }
}

impl Fixture {
    /// Runs a whole test on the database, because nothing here waits for anything.
    async fn run(self, test: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static) {
        self.store.write(test).await.unwrap();
    }
}

fn content(account_id: i64, subject: &str) -> Content {
    Content {
        account_id,
        subject: subject.to_owned(),
        body_html: format!("<p>{subject}</p>"),
        ..Content::default()
    }
}

fn summary(subject: &str) -> Summary {
    Summary {
        words: Words::new(&format!("body{subject}")),
        ..Summary::default()
    }
}

fn write(tx: &Transaction<'_>, id: i64, account: i64, subject: &str, now: i64) -> Result<()> {
    let saved = drafts::save(tx, id, &content(account, subject), &summary(subject), now)?;
    assert!(saved.is_some_and(|accounts| accounts[0] == account));
    Ok(())
}

fn count(tx: &Transaction<'_>, sql: &str) -> u32 {
    tx.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// The subjects in a folder as the user sees them, with whether the server has given a UID.
fn listed(tx: &Transaction<'_>, folder: i64) -> Vec<String> {
    let rows = messages::list(tx, &[folder], Section::Everything, Rows::Messages, 0, 1000).unwrap();
    let conversations = messages::list(
        tx,
        &[folder],
        Section::Everything,
        Rows::Conversations,
        0,
        1000,
    )
    .unwrap();
    for (kind, len) in [
        (Rows::Messages, rows.len()),
        (Rows::Conversations, conversations.len()),
    ] {
        assert_eq!(
            messages::count(tx, folder, Section::Everything, kind).unwrap() as usize,
            len
        );
    }
    let subjects = rows.into_iter().map(|row| row.subject.unwrap_or_default());
    subjects.collect()
}

fn found(uid: u32, subject: &str, revision: Option<&str>) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{subject}@example.com")),
        subject: Some(subject.to_owned()),
        received_at: 1000 + i64::from(uid),
        size: 10,
        flags: Flags {
            seen: true,
            draft: true,
            ..Flags::default()
        },
        draft_revision: revision.map(str::to_owned),
        ..NewMessage::default()
    }
}

/// Takes the next step, which has to be an upload, and returns the subject that is sent.
fn upload(tx: &Transaction<'_>, account: i64, now: i64, revision: &str) -> Result<String> {
    let Next::Upload {
        draft_id, folder, ..
    } = drafts::next(tx, account, now, PACE)?
    else {
        panic!("{:?}", drafts::next(tx, account, now, PACE)?);
    };
    let begun = drafts::begin_upload(tx, draft_id, folder.id, revision, now, now + 10)?;
    Ok(begun.unwrap().draft.content.subject)
}

fn is_idle(tx: &Transaction<'_>, account: i64, now: i64) -> bool {
    matches!(drafts::next(tx, account, now, PACE).unwrap(), Next::Nothing)
}

#[tokio::test]
async fn a_draft_is_one_message_from_the_first_word_on() {
    let test = |tx: &Transaction<'_>| {
        let id = drafts::create(tx, 1, "id@example.com", 100)?.unwrap();
        assert!(listed(tx, 1).is_empty(), "nothing was written");
        write(tx, id, 1, "one", 100)?;
        assert_eq!(listed(tx, 1), ["one"]);
        let message = drafts::get(tx, id)?.unwrap().message_id.unwrap();
        assert_eq!(search::search(tx, None, "bodyone", 10)?, [message]);
        assert_eq!(bodies::next_missing(tx, 1, 1000, 0, |_| false)?, None);

        // Not while the user is writing, but at some point.
        assert!(matches!(drafts::next(tx, 1, 110, PACE)?, Next::Later(130)));
        for now in (120..400).step_by(20) {
            write(tx, id, 1, "two", now)?;
        }
        assert!(matches!(drafts::next(tx, 1, 399, PACE)?, Next::Later(400)));
        assert_eq!(upload(tx, 1, 400, "r1")?, "two");
        write(tx, id, 1, "three", 401)?;
        // It does not matter which folder gets a look first, or whether the answer arrived.
        messages::save(tx, 1, 1, &found(7, "two", Some("r1")))?;
        assert_eq!(listed(tx, 1), ["three"]);
        assert_eq!(messages::count_known(tx, 1)?, 1);
        assert!(matches!(drafts::next(tx, 1, 402, PACE)?, Next::Later(431)));

        // Closing the window ends the wait.
        assert_eq!(drafts::close(tx, id)?, [1]);
        assert_eq!(upload(tx, 1, 403, "r2")?, "three");
        messages::save(tx, 1, 1, &found(8, "three", Some("r2")))?;
        assert_eq!(listed(tx, 1), ["three"]);
        assert_eq!(messages::count_known(tx, 1)?, 2);
        assert_eq!(messages::uids_up_to(tx, 1, 100, 10)?, [7, 8]);
        let Next::Remove { copy, folder } = drafts::next(tx, 1, 404, PACE)? else {
            panic!();
        };
        assert_eq!((copy.uid, copy.is_foreign, folder.id), (7, false, 1));
        assert!(drafts::begin_removal(tx, copy.id, 500)?);
        assert!(matches!(drafts::next(tx, 1, 405, PACE)?, Next::Later(500)));
        messages::remove(tx, 1, &[7])?;
        assert!(is_idle(tx, 1, 1000));
        assert_eq!(messages::count_known(tx, 1)?, 1);
        assert_eq!(count(tx, "SELECT count(*) FROM messages"), 1);
        assert_eq!(drafts::get(tx, id)?.unwrap().message_id, Some(message));
        Ok(())
    };
    fixture().await.run(test).await;
}

#[tokio::test]
async fn nothing_stays_of_what_was_not_written_or_discarded() {
    let test = |tx: &Transaction<'_>| {
        let picture = |id: &str| File {
            id: id.to_owned(),
            kind: FileKind::Picture,
            blob_key: format!("blob-{id}"),
            filename: None,
            mime_type: "image/png".to_owned(),
            size: 5,
        };
        let id = drafts::create(tx, 1, "1@example.com", 0)?.unwrap();
        assert!(drafts::add_file(tx, id, &picture("p1"))?);
        drafts::close_all(tx)?;
        assert_eq!(drafts::get(tx, id)?, None);

        let id = drafts::create(tx, 1, "2@example.com", 0)?.unwrap();
        for name in ["p2", "p3"] {
            assert!(drafts::add_file(tx, id, &picture(name))?);
        }
        let mut text = content(1, "x");
        text.body_html = "<p><img src=\"cid:p2\"></p>".to_owned();
        drafts::save(tx, id, &text, &summary("x"), 0)?;
        assert_eq!(drafts::files(tx, id)?.len(), 2, "undoing brings it back");
        assert_eq!(bodies::used_blobs(tx)?, ["blob-p2", "blob-p3"]);
        drafts::close(tx, id)?;
        assert_eq!(drafts::files(tx, id)?, [picture("p2")]);
        let dead = || {
            let mut dead = bodies::dead_blobs(tx, 10).unwrap();
            dead.sort();
            dead
        };
        assert_eq!(dead(), ["blob-p1", "blob-p3"]);

        // Discarding also deletes what may arrive on the server later.
        upload(tx, 1, 0, "r1")?;
        assert_eq!(drafts::discard(tx, id)?, [1]);
        assert_eq!(dead(), ["blob-p1", "blob-p2", "blob-p3"]);
        assert!(listed(tx, 1).is_empty() && is_idle(tx, 1, 0));
        messages::save(tx, 1, 1, &found(3, "x", Some("r1")))?;
        assert!(listed(tx, 1).is_empty());
        assert!(matches!(drafts::next(tx, 1, 0, PACE)?, Next::Remove { .. }));
        messages::remove(tx, 1, &[3])?;
        assert!(is_idle(tx, 1, 0));
        messages::remove_orphans(tx, 1, 10)?;
        assert_eq!(count(tx, "SELECT count(*) FROM messages"), 0);

        // Nothing is left of the text.
        let id = drafts::create(tx, 1, "3@example.com", 0)?.unwrap();
        write(tx, id, 1, "y", 0)?;
        let empty = Summary {
            is_empty: true,
            ..Summary::default()
        };
        drafts::save(
            tx,
            id,
            &Content {
                account_id: 1,
                ..Content::default()
            },
            &empty,
            0,
        )?;
        assert!(is_idle(tx, 1, 1000));
        drafts::close(tx, id)?;
        assert!(drafts::get(tx, id)?.is_none() && listed(tx, 1).is_empty());

        // An account takes its drafts along.
        let id = drafts::create(tx, 1, "4@example.com", 0)?.unwrap();
        assert!(drafts::add_file(tx, id, &picture("p4"))?);
        write(tx, id, 1, "z", 0)?;
        mail_store::accounts::delete(tx, 1)?;
        assert!(dead().contains(&"blob-p4".to_owned()));
        assert_eq!(count(tx, "SELECT count(*) FROM messages"), 0);
        Ok(())
    };
    fixture().await.run(test).await;
}

#[tokio::test]
async fn drafts_of_other_programs_go_to_the_trash_when_they_are_replaced() {
    let test = |tx: &Transaction<'_>| {
        messages::save(tx, 1, 1, &found(1, "theirs", None))?;
        let message =
            messages::list(tx, &[1], Section::Everything, Rows::Messages, 0, 1)?[0].message_id;
        let import = Import {
            content: content(1, "theirs"),
            message_id_header: "theirs@example.com".to_owned(),
            ..Import::default()
        };
        // Reading it changes nothing.
        let id = drafts::import(tx, message, &import, 10)?.unwrap();
        assert!(!drafts::is_importable(tx, 999)?);
        assert!(is_idle(tx, 1, 1000));
        drafts::close(tx, id)?;
        assert!(drafts::get(tx, id)?.is_none());
        assert_eq!(listed(tx, 1), ["theirs"]);
        assert_eq!(count(tx, "SELECT count(*) FROM draft_copies"), 0);

        let id = drafts::import(tx, message, &import, 10)?.unwrap();
        write(tx, id, 1, "ours", 20)?;
        assert_eq!(listed(tx, 1), ["ours"]);
        assert_eq!(upload(tx, 1, 100, "r1")?, "ours");
        messages::save(tx, 1, 1, &found(2, "ours", Some("r1")))?;
        let Next::Remove { copy, .. } = drafts::next(tx, 1, 100, PACE)? else {
            panic!();
        };
        assert!(copy.is_foreign && copy.uid == 1);
        // If that is not possible, it is an ordinary message again.
        drafts::forget_copy(tx, copy.id)?;
        assert_ne!(messages::count_known(tx, 1)?, 2);
        messages::save(tx, 1, 1, &found(1, "theirs", None))?;
        assert_eq!(listed(tx, 1).len(), 2);
        Ok(())
    };
    fixture().await.run(test).await;
}

#[tokio::test]
async fn others_can_change_or_delete_a_draft() {
    let test = |tx: &Transaction<'_>| {
        let start = |uid: u32, subject: &str| -> Result<i64> {
            let id = drafts::create(tx, 1, &format!("{uid}@example.com"), 0)?.unwrap();
            write(tx, id, 1, subject, 0)?;
            upload(tx, 1, 1000, subject)?;
            messages::save(tx, 1, 1, &found(uid, subject, Some(subject)))?;
            Ok(id)
        };
        // Nothing was changed here, so it is gone.
        let id = start(1, "same")?;
        drafts::close(tx, id)?;
        messages::remove(tx, 1, &[1])?;
        assert!(drafts::get(tx, id)?.is_none() && listed(tx, 1).is_empty());

        // A window still shows it.
        let id = start(2, "open")?;
        messages::remove(tx, 1, &[2])?;
        assert!(drafts::get(tx, id)?.unwrap().is_detached);
        assert_eq!(listed(tx, 1), ["open"]);
        assert!(is_idle(tx, 1, 5000));
        drafts::close(tx, id)?;
        assert!(drafts::get(tx, id)?.is_none() && listed(tx, 1).is_empty());

        // The same, but the application is killed.
        let id = start(6, "killed")?;
        messages::remove(tx, 1, &[6])?;
        drafts::close_all(tx)?;
        assert_eq!(listed(tx, 1), ["killed"]);
        assert_eq!(upload(tx, 1, 5000, "r6")?, "killed");
        drafts::discard(tx, id)?;

        // It was changed on both sides: both stay.
        let id = start(3, "ours")?;
        write(tx, id, 1, "ours, longer", 2000)?;
        messages::save(tx, 1, 1, &found(4, "theirs", None))?;
        messages::remove(tx, 1, &[3])?;
        assert!(drafts::get(tx, id)?.unwrap().is_detached);
        let mut both = listed(tx, 1);
        both.sort();
        assert_eq!(both, ["ours, longer", "theirs"]);
        assert_eq!(upload(tx, 1, 3000, "r9")?, "ours, longer");
        messages::save(tx, 1, 1, &found(5, "ours, longer", Some("r9")))?;
        assert!(!drafts::get(tx, id)?.unwrap().is_detached);
        assert!(is_idle(tx, 1, 5000));
        assert_eq!(listed(tx, 1).len(), 2);
        Ok(())
    };
    fixture().await.run(test).await;
}

#[tokio::test]
async fn drafts_are_moved_and_deleted_like_messages_only_if_nothing_is_lost() {
    let test = |tx: &Transaction<'_>| {
        let id = drafts::create(tx, 1, "1@example.com", 0)?.unwrap();
        write(tx, id, 1, "one", 0)?;
        let message = drafts::get(tx, id)?.unwrap().message_id.unwrap();
        let state = |for_good| moves::delete(tx, &[message], &[1], for_good, 0).unwrap();
        assert_eq!(state(true).open_drafts, 1);
        drafts::close(tx, id)?;

        // Only this computer has it.
        assert_eq!(moves::count_final(tx, &[message], &[1])?, 1);
        assert!(state(false).accounts.is_empty());
        let outcome = moves::move_to(tx, &[message], &[1], TRASH, 0)?;
        assert_eq!(outcome.unsent_drafts, 1);
        assert_eq!(listed(tx, 1), ["one"]);

        upload(tx, 1, 0, "r1")?;
        messages::save(tx, 1, 1, &found(1, "one", Some("r1")))?;
        assert_eq!(moves::count_final(tx, &[message], &[1])?, 0);
        assert_eq!(state(false).accounts.len(), 1);
        assert!(listed(tx, 1).is_empty() && drafts::get(tx, id)?.is_none());
        assert_eq!(listed(tx, TRASH), ["one"]);
        assert!(operations::is_waiting(tx, 1)?);
        // It can be downloaded like any other.
        assert_eq!(bodies::source(tx, message)?.unwrap().locations.len(), 1);
        assert_eq!(
            count(
                tx,
                "SELECT count(*) FROM messages WHERE body_state = 'missing'"
            ),
            1
        );

        let id = drafts::create(tx, 1, "2@example.com", 0)?.unwrap();
        write(tx, id, 1, "two", 0)?;
        drafts::close(tx, id)?;
        let message = drafts::get(tx, id)?.unwrap().message_id.unwrap();
        moves::delete(tx, &[message], &[1], true, 0)?;
        assert!(drafts::get(tx, id)?.is_none() && listed(tx, 1).is_empty());
        Ok(())
    };
    fixture().await.run(test).await;
}

#[tokio::test]
async fn an_account_without_a_folder_for_drafts_gets_one() {
    let test = |tx: &Transaction<'_>| {
        // The first sync has not listed any folder yet.
        tx.execute("UPDATE folders SET account_id = 2 WHERE id = 4", [])?;
        let id = drafts::create(tx, 3, "1@example.com", 0)?.unwrap();
        write(tx, id, 3, "one", 0)?;
        drafts::close(tx, id)?;
        assert_eq!(drafts::strays(tx)?.len(), 1);
        tx.execute("UPDATE folders SET account_id = 3 WHERE id = 4", [])?;
        assert!(is_idle(tx, 3, 50));
        let shown = folder_changes::shown(tx, 3)?;
        let folder = shown.iter().find(|item| item.levels == ["Drafts"]).unwrap();
        let folder = &folder.folder;
        assert_eq!(folder.role, Some(folders::FolderRole::Drafts));
        assert_eq!(listed(tx, folder.id), ["one"]);
        assert!(is_idle(tx, 3, 100), "the folder comes first");
        // The server refuses it.
        let operation = i64::from(count(tx, "SELECT id FROM operations"));
        folder_changes::begin(tx, operation, 0)?;
        folder_changes::fail(tx, operation, "server_error")?;
        assert_eq!(drafts::strays(tx)?.len(), 1);
        write(tx, id, 3, "two", 0)?;
        assert_eq!(drafts::strays(tx)?[0].2, "two");
        assert!(is_idle(tx, 3, 100));
        // Also after the user has seen that.
        tx.execute("DELETE FROM operations", [])?;
        assert!(is_idle(tx, 3, 100));
        assert_eq!(folder_changes::shown(tx, 3)?.len(), 1, "not again");
        // The user chooses one.
        tx.execute("UPDATE folders SET role = 'drafts' WHERE id = 4", [])?;
        assert_eq!(upload(tx, 3, 100, "r1")?, "two");
        assert_eq!(listed(tx, 4), ["two"]);
        assert!(drafts::strays(tx)?.is_empty());

        // In Gmail, a label could not replace the hidden folder.
        let id = drafts::create(tx, 4, "2@example.com", 0)?.unwrap();
        write(tx, id, 4, "three", 0)?;
        assert_eq!(folder_changes::shown(tx, 4)?.len(), 1);
        assert_eq!(drafts::strays(tx)?.len(), 1);
        Ok(())
    };
    fixture().await.run(test).await;
}

#[tokio::test]
async fn servers_that_drop_the_header_get_no_more_than_one_copy() {
    let test = |tx: &Transaction<'_>| {
        let id = drafts::create(tx, 1, "1@example.com", 0)?.unwrap();
        write(tx, id, 1, "one", 0)?;
        drafts::close(tx, id)?;
        upload(tx, 1, 0, "r1")?;
        drafts::appended(tx, "r1", Some(7), 0)?;
        messages::save(tx, 1, 1, &found(7, "one", None))?;
        assert_eq!(listed(tx, 1), ["one"]);
        assert!(is_idle(tx, 1, 5000));

        // Without UIDPLUS, nothing tells which one it is.
        write(tx, id, 1, "two", 5000)?;
        upload(tx, 1, 5000, "r2")?;
        drafts::appended(tx, "r2", None, 5000)?;
        messages::save(tx, 1, 1, &found(8, "two", None))?;
        drafts::sought(tx, 1, 5000)?;
        assert!(matches!(
            drafts::next(tx, 1, 5000, PACE)?,
            Next::Seek { .. }
        ));
        drafts::sought(tx, 1, 6000)?;
        assert!(is_idle(tx, 1, 90_000));
        assert!(drafts::get(tx, id)?.unwrap().last_error.is_some());
        write(tx, id, 1, "three", 90_000)?;
        assert_eq!(upload(tx, 1, 90_000, "r3")?, "three");
        Ok(())
    };
    fixture().await.run(test).await;
}

/// At Gmail, all mail has drafts as well, and every version has another ID.
#[tokio::test]
async fn all_mail_never_shows_old_versions() {
    let test = |tx: &Transaction<'_>| {
        tx.execute_batch(
            "INSERT INTO folders (id, account_id, remote_name, display_name, role, uidvalidity,
                 backfill_uid_low, last_reconciled_at)
             VALUES (6, 4, 'Drafts', 'Drafts', 'drafts', 1, 1, 0), (7, 4, 'All', 'All', 'all', 1, 1, 0);",
        )?;
        let gmail = |uid, subject: &str, id| NewMessage {
            gm_msgid: Some(id),
            ..found(uid, subject, Some(subject))
        };
        let id = drafts::create(tx, 4, "1@example.com", 0)?.unwrap();
        write(tx, id, 4, "one", 0)?;
        upload(tx, 4, 1000, "one")?;
        messages::save(tx, 4, 7, &gmail(50, "one", 111))?;
        assert!(listed(tx, 7).is_empty());
        messages::save(tx, 4, 6, &gmail(1, "one", 111))?;
        messages::save(tx, 4, 7, &gmail(50, "one", 111))?;
        assert_eq!((listed(tx, 6).len(), listed(tx, 7).len()), (1, 1));

        write(tx, id, 4, "two", 2000)?;
        upload(tx, 4, 3000, "two")?;
        messages::save(tx, 4, 6, &gmail(2, "two", 222))?;
        messages::save(tx, 4, 7, &gmail(50, "one", 111))?;
        messages::save(tx, 4, 7, &gmail(51, "two", 222))?;
        assert_eq!(
            (listed(tx, 6), listed(tx, 7)),
            (vec!["two".into()], vec!["two".into()])
        );
        assert_eq!(count(tx, "SELECT count(*) FROM messages"), 1);
        Ok(())
    };
    fixture().await.run(test).await;
}

#[derive(Clone, Debug)]
struct Stored {
    subject: String,
    revision: Option<String>,
}

/// What a server with two accounts has.
#[derive(Default)]
struct Server {
    folders: [BTreeMap<u32, Stored>; 3],
    uid_validity: [u32; 3],
    last_uid: u32,
    /// Uploads that arrive after they were looked for.
    late: Vec<(usize, String, String)>,
}

impl Server {
    fn add(&mut self, account: usize, subject: &str, revision: Option<&str>) {
        self.last_uid += 1;
        let stored = Stored {
            subject: subject.to_owned(),
            revision: revision.map(str::to_owned),
        };
        self.folders[account].insert(self.last_uid, stored);
    }

    fn sync(&self, tx: &Transaction<'_>, account: usize, now: i64) -> Result<()> {
        let folder = DRAFTS[account];
        folders::open(tx, folder, self.uid_validity[account])?;
        let known = messages::uids_up_to(tx, folder, u32::MAX, 10_000)?;
        let server = &self.folders[account];
        let gone: Vec<_> = known
            .iter()
            .filter(|uid| !server.contains_key(uid))
            .copied()
            .collect();
        messages::remove(tx, folder, &gone)?;
        for (uid, stored) in server.iter().filter(|(uid, _)| !known.contains(uid)) {
            let found = found(*uid, &stored.subject, stored.revision.as_deref());
            messages::save(tx, account as i64, folder, &found)?;
        }
        assert_eq!(messages::count_known(tx, folder)? as usize, server.len());
        drafts::sought(tx, folder, now)
    }

    /// Does what is next for an account, and may fail at any point. Returns whether there was
    /// anything.
    fn push(
        &mut self,
        tx: &Transaction<'_>,
        account: usize,
        now: i64,
        rng: &mut Rng,
        is_reliable: bool,
    ) -> Result<bool> {
        let fails = |rng: &mut Rng| !is_reliable && rng.u8(..3) == 0;
        match drafts::next(tx, account as i64, now, PACE)? {
            Next::Nothing => return Ok(false),
            Next::Later(time) => assert!(time > now),
            Next::Seek { draft_id, .. } => {
                drafts::begin_search(tx, draft_id, now + 5)?;
                if !fails(rng) {
                    self.sync(tx, account, now)?;
                }
            }
            Next::Upload {
                draft_id, folder, ..
            } => {
                assert_eq!(folder.id, DRAFTS[account]);
                let revision = format!("{:016x}", rng.u64(..));
                let begun = drafts::begin_upload(tx, draft_id, folder.id, &revision, now, now + 5)?;
                let draft = begun.unwrap().draft;
                if fails(rng) {
                    match rng.u8(..3) {
                        0 => drafts::refused(tx, &revision, "server_error", now + 60)?,
                        1 => self.late.push((account, draft.content.subject, revision)),
                        _ => {}
                    }
                    return Ok(true);
                }
                self.add(account, &draft.content.subject, Some(&revision));
                if !fails(rng) {
                    drafts::appended(tx, &revision, None, now)?;
                    if !fails(rng) {
                        self.sync(tx, account, now)?;
                    }
                }
            }
            Next::Remove { copy, .. } => {
                assert!(drafts::begin_removal(tx, copy.id, now + 5)?);
                let newer = tx
                    .prepare(
                        "SELECT c.revision FROM draft_copies old JOIN draft_copies c
                             ON c.draft_id = old.draft_id AND c.id > old.id
                         WHERE old.id = ?1",
                    )?
                    .query_map([copy.id], |row| row.get::<_, Option<String>>(0))?
                    .collect::<mail_store::rusqlite::Result<Vec<_>>>()?;
                let is_kept = "SELECT draft_id IS NOT NULL FROM draft_copies WHERE id = ?1";
                if tx.query_row(is_kept, [copy.id], |row| row.get(0))? {
                    let mut all = self.folders.iter().flat_map(BTreeMap::values);
                    assert!(all.any(|stored| newer.contains(&stored.revision)));
                }
                if fails(rng) {
                    return Ok(true);
                }
                self.folders[account].remove(&copy.uid);
                if !fails(rng) {
                    messages::remove(tx, DRAFTS[account], &[copy.uid])?;
                }
            }
        }
        Ok(true)
    }
}

/// Whatever happens in whatever order, the server ends up with the latest version of every draft
/// once, and with everything that others have written.
#[tokio::test]
async fn random_changes_end_with_one_copy_of_each_draft() {
    let test = |tx: &Transaction<'_>| {
        for seed in 0..100 {
            random_changes(tx, &mut Rng::with_seed(seed), seed)?;
        }
        Ok(())
    };
    fixture().await.run(test).await;
}

fn random_changes(tx: &Transaction<'_>, rng: &mut Rng, seed: u64) -> Result<()> {
    let mut server = Server {
        uid_validity: [1; 3],
        ..Server::default()
    };
    server.sync(tx, 1, 0)?;
    server.sync(tx, 2, 0)?;
    let mut now = 1000;
    let mut number = 0;
    // The open and closed drafts with their latest text.
    let mut latest: BTreeMap<i64, String> = BTreeMap::new();
    let mut open: BTreeSet<i64> = BTreeSet::new();
    let mut outdated: BTreeSet<String> = BTreeSet::new();
    // What others have deleted or replaced on the server.
    let mut deleted: BTreeSet<String> = BTreeSet::new();
    let mut theirs: BTreeSet<String> = BTreeSet::new();
    for _ in 0..rng.usize(5..60) {
        now += rng.i64(0..60);
        number += 1;
        let account = rng.usize(1..=2);
        let subject = format!("s{seed}-{number}");
        let chosen = rng.choice(latest.keys().copied().collect::<Vec<_>>());
        match (rng.u8(..15), chosen) {
            (0, _) => {
                let id = drafts::create(tx, account as i64, &subject, now)?.unwrap();
                write(tx, id, account as i64, &subject, now)?;
                latest.insert(id, subject);
                open.insert(id);
            }
            (1..=3, Some(id)) if open.contains(&id) => {
                let current = drafts::get(tx, id)?.unwrap().content.account_id;
                let to = if rng.u8(..4) == 0 {
                    account as i64
                } else {
                    current
                };
                write(tx, id, to, &subject, now)?;
                outdated.extend(latest.insert(id, subject));
            }
            (4, Some(id)) if open.remove(&id) => {
                drafts::close(tx, id)?;
            }
            (5, Some(id)) if !open.contains(&id) && drafts::open(tx, id)? => {
                open.insert(id);
            }
            (6, Some(id)) if open.contains(&id) && rng.bool() => {
                drafts::discard(tx, id)?;
                open.remove(&id);
                outdated.extend(latest.remove(&id));
            }
            (7, _) => {
                let uids: Vec<_> = server.folders[account].keys().copied().collect();
                if let Some(uid) = rng.choice(uids) {
                    let old = server.folders[account].remove(&uid).unwrap();
                    theirs.remove(&old.subject);
                    deleted.insert(old.subject);
                    if rng.bool() {
                        server.add(account, &subject, None);
                        theirs.insert(subject);
                    }
                }
            }
            (8, _) => {
                let rows = messages::list(
                    tx,
                    &[DRAFTS[account]],
                    Section::Everything,
                    Rows::Messages,
                    0,
                    100,
                )?;
                let foreign = rows
                    .iter()
                    .filter(|row| drafts::of_message(tx, row.message_id).unwrap().is_none());
                if let Some(row) = rng.choice(foreign.collect::<Vec<_>>()) {
                    let old = row.subject.clone().unwrap();
                    let import = Import {
                        content: content(account as i64, &old),
                        message_id_header: old.clone(),
                        ..Import::default()
                    };
                    let id = drafts::import(tx, row.message_id, &import, now)?.unwrap();
                    if rng.bool() {
                        write(tx, id, account as i64, &subject, now)?;
                        // It goes to the trash, unless the server changes its UIDs before that.
                        theirs.remove(&old);
                        latest.insert(id, subject);
                        open.insert(id);
                    } else {
                        drafts::close(tx, id)?;
                    }
                }
            }
            (9, _) if rng.u8(..4) == 0 => {
                server.uid_validity[account] += 1;
                let folder = std::mem::take(&mut server.folders[account]);
                for stored in folder.into_values() {
                    server.add(account, &stored.subject, stored.revision.as_deref());
                }
            }
            (10, _) => server.sync(tx, account, now)?,
            (11, _) => {
                for (account, subject, revision) in std::mem::take(&mut server.late) {
                    server.add(account, &subject, Some(&revision));
                }
            }
            _ => {
                server.push(tx, account, now, rng, false)?;
            }
        }
    }
    drafts::close_all(tx)?;
    server.late.clear();
    for _ in 0..200 {
        now += 100;
        for account in [1, 2] {
            server.push(tx, account, now, rng, true)?;
            server.sync(tx, account, now)?;
        }
    }

    let case = format!("seed {seed}");
    for account in [1, 2] {
        assert!(is_idle(tx, account as i64, now), "{case}");
        let mut shown = listed(tx, DRAFTS[account]);
        shown.sort();
        let there = server.folders[account].values();
        let mut there: Vec<_> = there.map(|stored| stored.subject.clone()).collect();
        there.sort();
        assert_eq!(shown, there, "{case}");
    }
    assert_eq!(
        count(tx, "SELECT count(*) FROM placements WHERE uid < 0"),
        0
    );
    let all: Vec<_> = server.folders.iter().flat_map(BTreeMap::values).collect();
    let copies = |subject: &str| all.iter().filter(|s| s.subject == subject).count();
    for subject in latest.values() {
        let is_deleted = deleted.contains(subject);
        assert!(copies(subject) == 1 || is_deleted, "{case}: {subject}");
        assert!(copies(subject) <= 1, "{case}: {subject}");
    }
    for subject in &theirs {
        assert_eq!(copies(subject), 1, "{case}: {subject} of another program");
    }
    for stored in &all {
        let is_ours = stored.revision.is_some();
        assert!(
            !is_ours || !outdated.contains(&stored.subject),
            "{case}: {stored:?}"
        );
    }
    // Start over.
    tx.execute_batch("DELETE FROM drafts; DELETE FROM draft_copies; DELETE FROM messages;")?;
    Ok(())
}

#[tokio::test]
async fn attaching_a_file_changes_the_draft_at_once() {
    let fixture = fixture().await;
    let blobs = fixture.store.blobs().clone();
    let file = move |id: &str, kind, size| File {
        id: id.to_owned(),
        kind,
        blob_key: blobs.write(b"x").unwrap(),
        filename: Some("报告.pdf".to_owned()),
        mime_type: "application/pdf".to_owned(),
        size,
    };
    let test = move |tx: &Transaction<'_>| {
        let id = drafts::create(tx, 1, "id@example.com", 0)?.unwrap();
        // Nothing was saved yet, so the first save has to come.
        assert!(drafts::attach(
            tx,
            id,
            &file("a", FileKind::Attachment, 100),
            1
        )?);
        assert_eq!(drafts::get(tx, id)?.unwrap().version, 0);
        write(tx, id, 1, "One", 2)?;
        assert_eq!(drafts::get(tx, id)?.unwrap().version, 1);

        // As if the process ended right after this.
        assert!(drafts::attach(
            tx,
            id,
            &file("b", FileKind::Attachment, 200),
            3
        )?);
        let draft = drafts::get(tx, id)?.unwrap();
        assert_eq!((draft.version, draft.updated_at), (2, 3));
        let marked = "SELECT count(*) FROM messages WHERE has_attachments = 1";
        assert_eq!(count(tx, marked), 1);

        // Only what the message will have counts.
        drafts::add_file(tx, id, &file("shown", FileKind::Picture, 30))?;
        drafts::add_file(tx, id, &file("undone", FileKind::Picture, 40))?;
        let mut new = content(1, "One");
        new.body_html = "<p><img src=\"cid:shown\">你</p>".to_owned();
        drafts::save(tx, id, &new, &summary("One"), 4)?;
        let sizes = drafts::sizes(tx, id)?;
        assert_eq!(sizes.text, new.body_html.len() as i64);
        assert_eq!(sizes.files, [100, 200, 30]);

        assert!(!drafts::attach(
            tx,
            99,
            &file("c", FileKind::Attachment, 1),
            5
        )?);
        Ok(())
    };
    fixture.run(test).await;
}

#[tokio::test]
async fn large_drafts_wait_until_their_window_is_closed() {
    let fixture = fixture().await;
    let blob_key = fixture.store.blobs().write(b"x").unwrap();
    let test = move |tx: &Transaction<'_>| {
        let id = drafts::create(tx, 1, "id@example.com", 0)?.unwrap();
        let file = File {
            id: "a".to_owned(),
            kind: FileKind::Attachment,
            blob_key,
            filename: None,
            mime_type: String::new(),
            size: PACE.large + 1,
        };
        drafts::attach(tx, id, &file, 0)?;
        write(tx, id, 1, "One", 0)?;
        assert!(matches!(drafts::next(tx, 1, 10_000, PACE)?, Next::Nothing));
        drafts::close(tx, id)?;
        assert!(matches!(
            drafts::next(tx, 1, 10_000, PACE)?,
            Next::Upload { .. }
        ));

        // Without the file, it is like any other.
        drafts::open(tx, id)?;
        let new = Content {
            removed_files: vec!["a".to_owned()],
            ..content(1, "One")
        };
        drafts::save(tx, id, &new, &summary("One"), 10_000)?;
        assert!(matches!(
            drafts::next(tx, 1, 10_010, PACE)?,
            Next::Later(10_030)
        ));
        assert!(matches!(
            drafts::next(tx, 1, 10_030, PACE)?,
            Next::Upload { .. }
        ));
        Ok(())
    };
    fixture.run(test).await;
}
