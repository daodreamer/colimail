//! The outbox: what a draft becomes when it is sent, and that nothing is lost or sent twice.

use mail_store::{
    MemorySecretStore, Result, Store, Transaction, bodies,
    drafts::{self, Content, Import, Origin, OriginKind, Pace, Summary},
    folders::FolderRole,
    messages::{self, Flags, NewMessage},
    moves,
    outbox::{self, Begin, Entry, NewEntry, Next, NextMark, Reason, State},
};

const PACE: Pace = Pace {
    quiet: 30,
    longest: 300,
    max_pause: 3600,
    large: 1000,
};
const DRAFTS: i64 = 1;
const SENT: i64 = 2;
const INBOX: i64 = 3;
const TRASH: i64 = 4;

/// Runs a whole test on a database with account 1, which has all folders, and account 2 at Gmail.
async fn run(test: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let work = store.write(|tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                 imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0),
                    (2, 'b', 'gmail', 'oauth', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, delimiter, role,
                 found_role, uidvalidity, backfill_uid_low, last_reconciled_at)
             VALUES (1, 1, 'Drafts', 'Drafts', '/', 'drafts', 'drafts', 1, 1, 0),
                    (2, 1, 'Sent', 'Sent', '/', 'sent', 'sent', 1, 1, 0),
                    (3, 1, 'INBOX', 'INBOX', '/', 'inbox', 'inbox', 1, 1, 0),
                    (4, 1, 'Trash', 'Trash', '/', 'trash', 'trash', 1, 1, 0),
                    (5, 1, 'Mine', 'Mine', '/', NULL, NULL, 1, 1, 0),
                    (6, 2, 'All', 'All', '/', 'all', 'all', 1, 1, 0),
                    (7, 2, 'Sent Mail', 'Sent Mail', '/', 'sent', 'sent', 1, 1, 0);",
        )?;
        test(tx)
    });
    work.await.unwrap();
}

/// Writes a draft and returns its ID.
fn write(tx: &Transaction<'_>, account_id: i64, subject: &str) -> Result<i64> {
    let id = drafts::create(tx, account_id, &format!("{subject}@example.com"), 0)?.unwrap();
    let content = Content {
        account_id,
        subject: subject.to_owned(),
        body_html: format!("<p>{subject}</p>"),
        ..Content::default()
    };
    drafts::save(tx, id, &content, &Summary::default(), 0)?.unwrap();
    Ok(id)
}

fn entry(tx: &Transaction<'_>, draft_id: i64) -> NewEntry {
    NewEntry {
        draft_id,
        version: drafts::get(tx, draft_id).unwrap().unwrap().version,
        blob_key: format!("blob-{draft_id}"),
        sender: "me@example.com".to_owned(),
        recipients: vec!["a@example.com".to_owned(), "b@example.com".to_owned()],
        bcc: vec!["b@example.com".to_owned()],
        send_at: None,
    }
}

/// Writes a message and puts it into the outbox.
fn queue(tx: &Transaction<'_>, account_id: i64, subject: &str) -> Result<i64> {
    let draft_id = write(tx, account_id, subject)?;
    Ok(outbox::add(tx, &entry(tx, draft_id), 10)?.unwrap())
}

fn next(tx: &Transaction<'_>, now: i64) -> Option<Entry> {
    match outbox::next(tx, 1, now, 1000).unwrap() {
        Next::Now(entry) => Some(*entry),
        _ => None,
    }
}

fn state(tx: &Transaction<'_>, id: i64) -> Option<State> {
    outbox::get(tx, id).unwrap().map(|entry| entry.state)
}

fn found(uid: u32, subject: &str) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{subject}@example.com")),
        subject: Some(subject.to_owned()),
        received_at: 1000 + i64::from(uid),
        size: 10,
        ..NewMessage::default()
    }
}

#[tokio::test]
async fn messages_are_sent_in_order_but_one_that_fails_does_not_block_the_others() {
    run(|tx| {
        let ids = [queue(tx, 1, "a")?, queue(tx, 1, "b")?, queue(tx, 1, "c")?];
        queue(tx, 2, "other")?;
        assert_eq!(outbox::count_unsent(tx, 10)?, 4);
        let first = next(tx, 10).unwrap();
        assert_eq!((first.id, &*first.subject), (ids[0], "a"));
        assert_eq!(first.recipients.len(), 2);
        assert_eq!(first.bcc, ["b@example.com"]);

        outbox::defer(tx, ids[0], &Reason::new("later"), 100)?;
        assert_eq!(next(tx, 10).unwrap().id, ids[1]);
        assert_eq!(outbox::begin(tx, ids[1], 11)?, Begin::Go);
        assert_eq!(outbox::begin(tx, ids[1], 11)?, Begin::Gone, "only once");
        outbox::fail(tx, ids[1], &Reason::new("never"), 12)?;
        assert_eq!(next(tx, 12).unwrap().id, ids[2]);
        outbox::defer(tx, ids[2], &Reason::new("later"), 200)?;
        assert!(matches!(outbox::next(tx, 1, 12, 1000)?, Next::Later(100)));
        assert_eq!(next(tx, 100).unwrap().id, ids[0]);
        // The clock was set back.
        assert_eq!(next(tx, -5000).unwrap().id, ids[0]);

        // Trying again starts over.
        assert_eq!(outbox::retry(tx, ids[1], 20)?, Some(1));
        let again = next(tx, 20).unwrap();
        assert_eq!(
            (again.id, again.attempts, again.last_error),
            (ids[1], 0, None)
        );
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_draft_stays_as_it_is_while_its_message_is_on_its_way() {
    run(|tx| {
        let draft_id = write(tx, 1, "x")?;
        let new = entry(tx, draft_id);
        let message_id = drafts::get(tx, draft_id)?.unwrap().message_id.unwrap();
        // The user has written something else since then.
        drafts::save(
            tx,
            draft_id,
            &drafts::get(tx, draft_id)?.unwrap().content,
            &Summary::default(),
            1,
        )?;
        assert_eq!(outbox::add(tx, &new, 10)?, None);
        let id = outbox::add(tx, &entry(tx, draft_id), 10)?.unwrap();
        assert_eq!(outbox::add(tx, &entry(tx, draft_id), 10)?, None, "twice");

        let draft = drafts::get(tx, draft_id)?.unwrap();
        assert!(!draft.is_open);
        let locked = |tx: &Transaction<'_>| -> Result<()> {
            assert!(matches!(
                drafts::next(tx, 1, 99, PACE)?,
                drafts::Next::Nothing
            ));
            assert!(drafts::begin_upload(tx, draft_id, DRAFTS, "r", 99, 99)?.is_none());
            assert!(!drafts::open(tx, draft_id)?);
            let save = drafts::save(tx, draft_id, &draft.content, &Summary::default(), 99)?;
            assert_eq!(save, None);
            let outcome = moves::delete(tx, &[message_id], &[], true, 99)?;
            assert_eq!(outcome.sending_drafts, 1);
            assert!(drafts::get(tx, draft_id)?.is_some());
            Ok(())
        };
        locked(tx)?;
        assert!(outbox::is_in_use(tx, 1)?);
        outbox::begin(tx, id, 20)?;
        locked(tx)?;
        assert_eq!(outbox::take_back(tx, id, "new@example.com")?, None);
        // The process ends, or the task that sends it.
        outbox::recover(tx, 1, 30)?;
        assert_eq!(state(tx, id), Some(State::Unknown));
        locked(tx)?;
        assert!(next(tx, 1_000_000).is_none(), "never by itself");

        // Continuing to write makes another message, which nobody mistakes for the first one.
        assert_eq!(
            outbox::take_back(tx, id, "new@example.com")?,
            Some(message_id)
        );
        let draft = drafts::get(tx, draft_id)?.unwrap();
        assert_eq!(draft.message_id_header, "new@example.com");
        assert_eq!(draft.content.body_html, "<p>x</p>");
        assert!(matches!(
            drafts::next(tx, 1, 99, PACE)?,
            drafts::Next::Upload { .. }
        ));
        assert_eq!(bodies::dead_blobs(tx, 9)?, [format!("blob-{draft_id}")]);

        // After it was certainly not sent, it stays the same one.
        let id = outbox::add(tx, &entry(tx, draft_id), 40)?.unwrap();
        outbox::fail(tx, id, &Reason::new("never"), 41)?;
        assert!(drafts::open(tx, draft_id)?);
        assert_eq!(state(tx, id), None);
        let draft = drafts::get(tx, draft_id)?.unwrap();
        assert_eq!(draft.message_id_header, "new@example.com");
        Ok(())
    })
    .await;
}

/// Another mail program can delete the draft on the server at any time.
#[tokio::test]
async fn a_draft_that_is_deleted_elsewhere_is_still_there_after_a_failure() {
    run(|tx| {
        let draft_id = write(tx, 1, "x")?;
        drafts::begin_upload(tx, draft_id, DRAFTS, "r1", 1, 2)?.unwrap();
        let upload = NewMessage {
            draft_revision: Some("r1".to_owned()),
            flags: Flags {
                draft: true,
                ..Flags::default()
            },
            ..found(1, "x")
        };
        messages::save(tx, 1, DRAFTS, &upload)?;
        let id = outbox::add(tx, &entry(tx, draft_id), 10)?.unwrap();
        messages::remove(tx, DRAFTS, &[1])?;
        assert_eq!(state(tx, id), Some(State::Queued));
        outbox::fail(tx, id, &Reason::new("never"), 11)?;
        drafts::next(tx, 1, 5000, PACE)?;
        assert_eq!(state(tx, id), Some(State::Failed));
        assert_eq!(drafts::get(tx, draft_id)?.unwrap().content.subject, "x");

        // The user deletes it.
        drafts::discard(tx, draft_id)?;
        assert_eq!(state(tx, id), None);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn sending_replaces_the_draft_and_marks_the_original() {
    run(|tx| {
        messages::save(tx, 1, INBOX, &found(5, "original"))?;
        let original: i64 = tx.query_row("SELECT id FROM messages", [], |row| row.get(0))?;
        for (kind, name) in [(OriginKind::Answered, "re"), (OriginKind::Forwarded, "fwd")] {
            let start = Import {
                content: Content {
                    account_id: 1,
                    ..Content::default()
                },
                message_id_header: format!("{name}@example.com"),
                origin: Some(Origin {
                    kind,
                    message_id: Some(original),
                    message_id_header: None,
                }),
                ..Import::default()
            };
            let draft_id = drafts::answer(tx, &start, 0)?.unwrap();
            drafts::save(tx, draft_id, &start.content, &Summary::default(), 0)?;
            let id = outbox::add(tx, &entry(tx, draft_id), 10)?.unwrap();
            assert_eq!(outbox::sent(tx, id, 20)?, None, "not even tried");
            outbox::begin(tx, id, 20)?;
            assert_eq!(outbox::sent(tx, id, 21)?, Some(vec![1]));
            assert_eq!(outbox::sent(tx, id, 21)?, None);
            assert!(drafts::get(tx, draft_id)?.is_none());
            assert_eq!(state(tx, id), Some(State::Sent));
            assert!(bodies::dead_blobs(tx, 9)?.is_empty(), "needed for the copy");
            outbox::finish(tx, id)?;
            assert_eq!(bodies::dead_blobs(tx, 9)?.len(), 1);
            tx.execute("DELETE FROM dead_blobs", [])?;
        }
        for expected in [OriginKind::Answered, OriginKind::Forwarded] {
            let NextMark::Now(mark) = outbox::next_mark(tx, 1, 30, 100)? else {
                panic!();
            };
            assert_eq!((mark.kind, mark.folder.id, mark.uid), (expected, INBOX, 5));
            outbox::begin_mark(tx, mark.id, 60)?;
            outbox::end_mark(tx, &mark, true)?;
        }
        assert!(matches!(
            outbox::next_mark(tx, 1, 30, 100)?,
            NextMark::Nothing
        ));
        assert!(messages::rows(tx, &[original])?[0].flags.answered);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn only_the_message_itself_proves_that_it_was_sent() {
    run(|tx| {
        let id = queue(tx, 1, "x")?;
        outbox::begin(tx, id, 20)?;
        outbox::lose(tx, id, "timeout", 21)?;
        // An old version of the draft, and other messages.
        let draft = NewMessage {
            flags: Flags {
                draft: true,
                ..Flags::default()
            },
            ..found(1, "x")
        };
        messages::save(tx, 1, SENT, &draft)?;
        messages::save(tx, 1, SENT, &found(2, "y"))?;
        messages::save(tx, 1, TRASH, &found(3, "x"))?;
        assert!(!outbox::is_there(tx, id, true)?);
        // Sent to oneself.
        messages::save(tx, 1, INBOX, &found(1, "x"))?;
        assert!(outbox::is_there(tx, id, true)?);
        assert!(!outbox::is_there(tx, id, false)?, "but there is no copy");
        // Outlook gives messages another ID.
        let changed = NewMessage {
            message_id_header: Some("theirs@example.com".to_owned()),
            original_message_id: Some("x@example.com".to_owned()),
            ..found(4, "x")
        };
        messages::save(tx, 1, SENT, &changed)?;
        assert!(outbox::is_there(tx, id, false)?);
        messages::remove(tx, SENT, &[4])?;
        assert!(!outbox::is_there(tx, id, false)?);

        let names = |tx: &Transaction<'_>, account, with_inbox| -> Vec<String> {
            let places = outbox::places(tx, account, with_inbox).unwrap();
            places
                .into_iter()
                .map(|folder| folder.remote_name)
                .collect()
        };
        assert_eq!(names(tx, 1, false), ["Sent"]);
        assert_eq!(names(tx, 1, true), ["Sent", "INBOX"]);
        assert_eq!(names(tx, 2, true), ["Sent Mail", "All"]);
        // The server does not know what the user has chosen.
        mail_store::folder_roles::choose(tx, 1, FolderRole::Sent, Some(5))?.unwrap();
        assert_eq!(names(tx, 1, false), ["Sent", "Mine"]);
        assert_eq!(outbox::folder(tx, 1, 0)?.unwrap().remote_name, "Mine");
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn copies_that_cannot_be_saved_wait_for_the_user() {
    run(|tx| {
        let id = queue(tx, 1, "x")?;
        outbox::begin(tx, id, 20)?;
        outbox::sent(tx, id, 21)?;
        assert!(matches!(outbox::next_check(tx, 1, 21, 100)?, Next::Now(e) if e.id == id));
        outbox::begin_check(tx, id, 50)?;
        assert!(matches!(
            outbox::next_check(tx, 1, 21, 100)?,
            Next::Later(50)
        ));
        outbox::give_up_copy(tx, id, &Reason::new("no_folder"), 60)?;
        assert!(matches!(
            outbox::next_check(tx, 1, 1000, 100)?,
            Next::Nothing
        ));
        assert!(!outbox::is_in_use(tx, 1)?);
        // Whatever the user does, it is not sent again.
        assert_eq!(outbox::take_back(tx, id, "n@example.com")?, None);
        outbox::retry(tx, id, 70)?;
        assert_eq!(state(tx, id), Some(State::Sent));
        assert!(next(tx, 1000).is_none());
        outbox::give_up_copy(tx, id, &Reason::new("no_folder"), 80)?;
        assert!(outbox::dismiss(tx, id)?);
        assert_eq!(state(tx, id), None);

        // Without a folder, one is created.
        tx.execute("DELETE FROM folders WHERE id = 2", [])?;
        let folder = outbox::folder(tx, 1, 0)?.unwrap();
        assert_eq!(folder.display_name, "Sent");
        assert!(!outbox::is_ready(tx, folder.id)?);
        assert_eq!(outbox::folder(tx, 1, 0)?.unwrap().id, folder.id);
        tx.execute("DELETE FROM folders WHERE id = 7", [])?;
        assert!(outbox::folder(tx, 2, 0)?.is_none(), "Gmail");
        Ok(())
    })
    .await;
}

/// Like [`queue`], but for a time.
fn schedule(tx: &Transaction<'_>, subject: &str, send_at: i64) -> Result<i64> {
    let draft_id = write(tx, 1, subject)?;
    let new = NewEntry {
        send_at: Some(send_at),
        ..entry(tx, draft_id)
    };
    Ok(outbox::add(tx, &new, 10)?.unwrap())
}

/// When something is sent next, if not now.
fn later(tx: &Transaction<'_>, now: i64) -> Option<i64> {
    match outbox::next(tx, 1, now, 1000).unwrap() {
        Next::Later(time) => Some(time),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn nothing_is_sent_before_its_time() {
    run(|tx| {
        const YEAR: i64 = 365 * 86400;
        let id = schedule(tx, "x", YEAR)?;
        // It is much further away than any pause after a failure, also if the clock is set back.
        for now in [-YEAR, 10, YEAR - 1] {
            assert_eq!(later(tx, now), Some(YEAR));
            assert_eq!(outbox::begin(tx, id, now)?, Begin::Gone);
            assert!(!outbox::set_date(tx, id, "blob-1", "new", now)?);
            outbox::recover(tx, 1, now)?;
            // Whatever keeps the others waiting has nothing to do with this one.
            outbox::set_waiting(tx, 1, "offline", now)?;
            outbox::fail_all(tx, 1, &Reason::new("login"), now)?;
            assert_eq!(outbox::retry(tx, id, now)?, Some(1));
            let entry = outbox::get(tx, id)?.unwrap();
            assert!(entry.is_scheduled(now) && entry.last_error.is_none());
            assert_eq!(entry.send_at, Some(YEAR));
            assert_eq!(outbox::count_unsent(tx, now)?, 0);
        }
        assert_eq!(outbox::count_scheduled(tx, 10, YEAR - 1)?, 0);
        assert_eq!(outbox::count_scheduled(tx, 10, YEAR)?, 1);
        assert!(outbox::is_in_use(tx, 1)?);

        // Others do not wait for it.
        let other = queue(tx, 1, "other")?;
        assert_eq!(next(tx, 10).unwrap().id, other);
        outbox::defer(tx, other, &Reason::new("later"), 50)?;
        assert_eq!(later(tx, 10), Some(50), "the first of both");
        outbox::fail_all(tx, 1, &Reason::new("login"), 20)?;
        assert_eq!(state(tx, other), Some(State::Failed));

        assert_eq!(next(tx, YEAR).unwrap().id, id);
        assert_eq!(outbox::count_unsent(tx, YEAR)?, 1);
        assert_eq!(outbox::count_scheduled(tx, YEAR, 2 * YEAR)?, 0);
        // A pause after a failure counts as well, and its time does not come twice.
        outbox::defer(tx, id, &Reason::new("later"), YEAR + 60)?;
        assert_eq!(later(tx, YEAR), Some(YEAR + 60));
        assert_eq!(later(tx, YEAR - 5), Some(YEAR + 60));
        assert_eq!(outbox::begin(tx, id, YEAR + 60)?, Begin::Go);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_message_that_is_too_late_waits_for_the_user() {
    run(|tx| {
        const LAST: i64 = 1000 + outbox::LATEST;
        let id = schedule(tx, "x", 1000)?;
        assert_eq!(next(tx, LAST).unwrap().id, id);
        assert!(matches!(
            outbox::next(tx, 1, LAST + 1, 1000)?,
            Next::Unsettled
        ));
        // Also if it was chosen before that.
        assert_eq!(outbox::begin(tx, id, LAST + 1)?, Begin::Gone);
        assert!(!outbox::set_date(tx, id, "blob-1", "new", LAST + 1)?);
        outbox::recover(tx, 1, LAST)?;
        assert_eq!(state(tx, id), Some(State::Queued));
        outbox::recover(tx, 1, LAST + 1)?;
        let entry = outbox::get(tx, id)?.unwrap();
        assert_eq!(entry.state, State::Failed);
        assert_eq!(entry.last_error.as_deref(), Some(outbox::OVERDUE));
        assert_eq!(entry.send_at, Some(1000), "the user can see what it was");
        assert!(!entry.is_locked() && !entry.may_have_arrived);
        assert!(next(tx, LAST + 1).is_none());

        // To try again means now, and from then on it is like any other.
        let now = LAST + 1;
        assert_eq!(outbox::retry(tx, id, now)?, Some(1));
        assert_eq!(next(tx, now + 10 * outbox::LATEST).unwrap().id, id);
        assert!(next(tx, now).unwrap().needs_date);

        outbox::fail(tx, id, &Reason::new("never"), now)?;
        assert_eq!(outbox::schedule(tx, id, Some(now + 50), now)?, Some(1));
        assert_eq!(later(tx, now), Some(now + 50));
        assert_eq!(outbox::schedule(tx, id, None, now)?, Some(1));
        let entry = next(tx, now).unwrap();
        assert_eq!((entry.send_at, entry.last_error), (None, None));
        Ok(())
    })
    .await;
}

/// The time and the date only change as long as it is certain that the message was not sent.
#[tokio::test]
async fn what_may_have_arrived_stays_the_same_message() {
    run(|tx| {
        let id = schedule(tx, "x", 1000)?;
        assert!(outbox::set_date(tx, id, "blob-1", "second", 1000)?);
        assert_eq!(bodies::dead_blobs(tx, 9)?, ["blob-1"]);
        // Somebody else was faster.
        assert!(!outbox::set_date(tx, id, "blob-1", "third", 1000)?);
        assert!(outbox::set_date(tx, id, "second", "third", 1001)?);
        outbox::begin(tx, id, 1001)?;
        for sending in [true, false] {
            assert!(!outbox::set_date(tx, id, "third", "fourth", 1001)?);
            assert_eq!(outbox::schedule(tx, id, Some(5000), 1001)?, None);
            assert_eq!(outbox::schedule(tx, id, None, 1001)?, None);
            if sending {
                outbox::lose(tx, id, "timeout", 1002)?;
            }
        }
        // The user wants to risk it, also if the clock says that it is too early now.
        outbox::retry(tx, id, 500)?;
        assert_eq!(outbox::schedule(tx, id, Some(5000), 500)?, None);
        assert!(!outbox::set_date(tx, id, "third", "fourth", 500)?);
        assert_eq!(next(tx, 500).unwrap().blob_key, "third");
        assert_eq!(outbox::begin(tx, id, 500)?, Begin::Go);

        // Others keep the date that they have.
        let other = queue(tx, 1, "other")?;
        assert!(!outbox::set_date(tx, other, "blob-2", "new", 1000)?);
        outbox::schedule(tx, other, Some(2000), 1000)?;
        assert!(outbox::set_date(tx, other, "blob-2", "new", 2000)?);
        Ok(())
    })
    .await;
}

/// It could begin to be sent after somebody has looked for such messages, and then nobody would
/// look again.
#[tokio::test]
async fn an_interrupted_message_is_never_overlooked() {
    run(|tx| {
        let id = queue(tx, 1, "x")?;
        outbox::begin(tx, id, 20)?;
        assert!(matches!(outbox::next(tx, 1, 20, 1000)?, Next::Unsettled));
        queue(tx, 1, "y")?;
        assert!(matches!(outbox::next(tx, 1, 20, 1000)?, Next::Unsettled));
        assert!(matches!(outbox::next(tx, 2, 20, 1000)?, Next::Nothing));
        outbox::recover(tx, 1, 21)?;
        assert_eq!(state(tx, id), Some(State::Unknown));
        assert_eq!(next(tx, 21).unwrap().subject, "y");
        Ok(())
    })
    .await;
}

/// Sending again does not undo that somebody may have got the message already.
#[tokio::test]
async fn an_attempt_that_may_have_arrived_is_never_forgotten() {
    run(|tx| {
        // Whatever becomes of the second attempt.
        for (case, second) in ["queued", "deferred", "failed", "all failed", "unknown"]
            .into_iter()
            .enumerate()
        {
            let name = format!("m{case}");
            let draft_id = write(tx, 1, &name)?;
            let id = outbox::add(tx, &entry(tx, draft_id), 10)?.unwrap();
            assert!(!outbox::get(tx, id)?.unwrap().may_have_arrived);
            outbox::begin(tx, id, 20)?;
            outbox::lose(tx, id, "timeout", 21)?;
            assert_eq!(outbox::retry(tx, id, 30)?, Some(1));
            match second {
                "queued" => {}
                "deferred" => outbox::defer(tx, id, &Reason::new("later"), 900)?,
                "failed" => {
                    assert_eq!(outbox::begin(tx, id, 40)?, Begin::Go);
                    outbox::fail(tx, id, &Reason::new("never"), 41)?;
                }
                "all failed" => outbox::fail_all(tx, 1, &Reason::new("login"), 41)?,
                _ => {
                    assert_eq!(outbox::begin(tx, id, 40)?, Begin::Go);
                    outbox::lose(tx, id, "timeout", 41)?;
                }
            }
            let row = outbox::get(tx, id)?.unwrap();
            assert!(row.may_have_arrived && row.is_unsettled(), "{second}");
            assert!(outbox::is_in_use(tx, 1)?, "{second}");
            // The draft cannot become another message without a new Message-ID.
            assert!(!drafts::open(tx, draft_id)?, "{second}");
            let message_id = drafts::get(tx, draft_id)?.unwrap().message_id.unwrap();
            let outcome = moves::delete(tx, &[message_id], &[], true, 50)?;
            assert_eq!(outcome.sending_drafts, 1, "{second}");
            // It is still searched for.
            let sought = outbox::next_check(tx, 1, 1000, 100)?;
            assert!(matches!(sought, Next::Now(e) if e.id == id), "{second}");

            if case % 2 == 0 {
                // The first one turns up, so there is no reason to send it again.
                messages::save(tx, 1, INBOX, &found(100 + case as u32, &name))?;
                if second == "queued" {
                    assert_eq!(outbox::begin(tx, id, 60)?, Begin::Arrived(vec![1]));
                } else {
                    assert!(outbox::is_there(tx, id, true)?);
                    assert_eq!(outbox::sent(tx, id, 60)?, Some(vec![1]), "{second}");
                }
                assert_eq!(state(tx, id), Some(State::Sent), "{second}");
                assert_eq!(outbox::begin(tx, id, 61)?, Begin::Gone);
                assert!(drafts::get(tx, draft_id)?.is_none());
                outbox::finish(tx, id)?;
            } else {
                outbox::take_back(tx, id, &format!("new{case}@example.com"))?.unwrap();
                let draft = drafts::get(tx, draft_id)?.unwrap();
                assert_eq!(draft.message_id_header, format!("new{case}@example.com"));
                // This one is another message, of which nobody has got anything.
                let id = outbox::add(tx, &entry(tx, draft_id), 70)?.unwrap();
                assert!(!outbox::get(tx, id)?.unwrap().may_have_arrived);
                outbox::fail(tx, id, &Reason::new("never"), 71)?;
                assert!(!outbox::is_in_use(tx, 1)?);
                assert!(drafts::open(tx, draft_id)?);
                drafts::discard(tx, draft_id)?;
            }
        }
        Ok(())
    })
    .await;
}
