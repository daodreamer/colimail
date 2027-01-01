//! Which messages are among the promotions, in what order and how many, compared with working it
//! out from the beginning after every change.

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ops::Range,
};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction, accounts, arrivals,
    bodies::{self, Headers, NewBody},
    drafts::{self, Content, Import, Summary},
    emptying, folder_roles,
    folders::{self, FolderRole, NewFolder},
    habits::{self, Showing},
    messages::{self, Flags, NewMessage, Rows},
    moves::{self, Origin},
    operations::{self, Change, Flag},
    outbox::{self, NewEntry},
    read_all,
    rusqlite::{self, types::FromSql},
    sorting::{self, Correction, Kind, Reason, Section},
    threads,
};
use tempfile::TempDir;
use tokio::task::JoinSet;

const INBOX: i64 = 1;
const WORK: i64 = 2;
const TRASH: i64 = 3;
const SENT: i64 = 4;
const JUNK: i64 = 5;
const ARCHIVE: i64 = 6;
const DRAFTS: i64 = 7;
/// The folders of an account at Gmail.
const LABEL_INBOX: i64 = 11;
const LABEL: i64 = 12;
const LABEL_TRASH: i64 = 13;
const LABEL_SENT: i64 = 14;
const LABEL_JUNK: i64 = 15;
const LABEL_ALL: i64 = 16;

const FOLDERS: [&[i64]; 2] = [
    &[INBOX, WORK, TRASH, SENT, JUNK, ARCHIVE, DRAFTS],
    &[
        LABEL_INBOX,
        LABEL,
        LABEL_TRASH,
        LABEL_SENT,
        LABEL_JUNK,
        LABEL_ALL,
    ],
];
const KINDS: [Kind; 6] = [
    Kind::Transaction,
    Kind::Promotion,
    Kind::Offer,
    Kind::Doubtful,
    Kind::Discussion,
    Kind::Other,
];

struct Fixture {
    store: Store,
    secrets: MemorySecretStore,
    dir: TempDir,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    let store = Store::open(dir.path(), &secrets).unwrap();
    let setup = store.write(|tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                 imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'Me@own.example', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls',
                     'active', 0),
                    (2, 'me@gmail.example', 'gmail', 'oauth', 'h', 993, 'tls', 'h', 465, 'tls',
                     'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, delimiter, role,
                 found_role, uidvalidity, backfill_uid_low, last_reconciled_at)
             VALUES (1, 1, 'INBOX', 'Inbox', '/', 'inbox', 'inbox', 1, 1, 0),
                    (2, 1, 'Work', 'Work', '/', NULL, NULL, 1, 1, 0),
                    (3, 1, 'Trash', 'Trash', '/', 'trash', 'trash', 1, 1, 0),
                    (4, 1, 'Sent', 'Sent', '/', 'sent', 'sent', 1, 1, 0),
                    (5, 1, 'Junk', 'Junk', '/', 'junk', 'junk', 1, 1, 0),
                    (6, 1, 'Archive', 'Archive', '/', 'archive', 'archive', 1, 1, 0),
                    (7, 1, 'Drafts', 'Drafts', '/', 'drafts', 'drafts', 1, 1, 0),
                    (11, 2, 'INBOX', 'Inbox', '/', 'inbox', 'inbox', 1, 1, 0),
                    (12, 2, 'Label', 'Label', '/', NULL, NULL, 1, 1, 0),
                    (13, 2, 'Trash', 'Trash', '/', 'trash', 'trash', 1, 1, 0),
                    (14, 2, 'Sent', 'Sent', '/', 'sent', 'sent', 1, 1, 0),
                    (15, 2, 'Spam', 'Spam', '/', 'junk', 'junk', 1, 1, 0),
                    (16, 2, 'All', 'All', '/', 'all', 'all', 1, 1, 0);",
        )?;
        Ok(())
    });
    setup.await.unwrap();
    Fixture {
        store,
        secrets,
        dir,
    }
}

impl Fixture {
    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> T {
        self.store.write(work).await.unwrap()
    }

    /// Checks everything and returns the messages among the promotions with the reasons.
    async fn promotions(&self) -> BTreeMap<i64, Reason> {
        let read = self.store.read(|tx| Ok(audit(tx, "")));
        read.await.unwrap()
    }

    /// Opens the same data again, as after the end of the process.
    async fn restarted(self) -> Self {
        self.store.close();
        let store = Store::open(self.dir.path(), &self.secrets).unwrap();
        Self { store, ..self }
    }
}

fn from(address: &str) -> Option<String> {
    Some(format!(r#"[{{"name":"Somebody","email":"{address}"}}]"#))
}

fn message(number: u32, sender: &str) -> NewMessage {
    NewMessage {
        uid: number,
        message_id_header: Some(format!("{number}@mail.example")),
        subject: Some(number.to_string()),
        from_json: from(sender),
        received_at: i64::from(number),
        size: number,
        ..NewMessage::default()
    }
}

fn answer(number: u32, sender: &str, to: u32) -> NewMessage {
    NewMessage {
        in_reply_to: Some(format!("{to}@mail.example")),
        ..message(number, sender)
    }
}

// The rules again, from the raw tables and without anything that the program derives from them.

#[derive(Clone, Debug)]
struct Message {
    account: i64,
    thread: Option<i64>,
    senders: Vec<String>,
    kind: Option<Kind>,
    is_bulk: bool,
    chosen: Option<bool>,
}

/// What is remembered about how the user has dealt with a message.
struct Dealing {
    message: i64,
    address: Option<String>,
    is_look: bool,
    at: i64,
}

#[derive(Clone, Copy, Debug)]
struct Placement {
    id: i64,
    folder: i64,
    message: i64,
    thread: i64,
    received_at: i64,
    seen: bool,
    draft: bool,
    is_latest: bool,
    is_promotion: bool,
}

struct World {
    own: BTreeSet<String>,
    /// The role, and the counts of messages, conversations, and promotions of both kinds.
    folders: BTreeMap<i64, (Option<FolderRole>, [usize; 4])>,
    messages: BTreeMap<i64, Message>,
    placements: Vec<Placement>,
    senders: BTreeMap<String, bool>,
    learned: BTreeSet<String>,
    /// For whom that is not up to date.
    to_learn: BTreeSet<String>,
    dealings: Vec<Dealing>,
    /// Whom the user has written to, by account.
    written: BTreeSet<(i64, String)>,
}

fn rows<T>(
    tx: &Transaction<'_>,
    sql: &str,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Vec<T> {
    let mut statement = tx.prepare(sql).unwrap();
    let rows = statement.query_map([], read).unwrap();
    rows.map(rusqlite::Result::unwrap).collect()
}

/// The addresses in a list like `[{"name": "A", "email": "a@example.com"}]`.
fn addresses(json: Option<String>) -> Vec<String> {
    let Some(json) = json else { return Vec::new() };
    let people = json.split(r#""email":""#).skip(1);
    people
        .map(|rest| rest.split('"').next().unwrap().to_ascii_lowercase())
        .collect()
}

impl World {
    fn read(tx: &Transaction<'_>) -> Self {
        fn count<T: FromSql + TryInto<usize>>(row: &rusqlite::Row<'_>, column: usize) -> usize {
            let count: T = row.get(column).unwrap();
            count.try_into().ok().expect("a count is not negative")
        }
        Self {
            own: rows(tx, "SELECT email FROM accounts", |row| {
                Ok(row.get::<_, String>(0)?.to_ascii_lowercase())
            })
            .into_iter()
            .collect(),
            folders: rows(
                tx,
                "SELECT id, role, message_count, thread_count, promotion_count,
                     promotion_thread_count FROM folders",
                |row| {
                    let counts = [2, 3, 4, 5].map(|column| count::<i64>(row, column));
                    Ok((row.get(0)?, (row.get(1)?, counts)))
                },
            )
            .into_iter()
            .collect(),
            messages: rows(
                tx,
                "SELECT id, account_id, from_json, kind, chosen_promotion, thread_id,
                     ifnull(is_bulk, 0) FROM messages",
                |row| {
                    let message = Message {
                        account: row.get(1)?,
                        senders: addresses(row.get(2)?),
                        kind: row.get(3)?,
                        chosen: row.get(4)?,
                        thread: row.get(5)?,
                        is_bulk: row.get(6)?,
                    };
                    Ok((row.get(0)?, message))
                },
            )
            .into_iter()
            .collect(),
            placements: rows(
                tx,
                "SELECT p.id, folder_id, message_id, m.thread_id, p.received_at, seen, draft,
                     is_latest, is_promotion
                 FROM placements p JOIN messages m ON m.id = message_id",
                |row| {
                    Ok(Placement {
                        id: row.get(0)?,
                        folder: row.get(1)?,
                        message: row.get(2)?,
                        thread: row.get(3)?,
                        received_at: row.get(4)?,
                        seen: row.get(5)?,
                        draft: row.get(6)?,
                        is_latest: row.get(7)?,
                        is_promotion: row.get(8)?,
                    })
                },
            ),
            senders: rows(
                tx,
                "SELECT address, is_promotion FROM sorted_senders",
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .into_iter()
            .collect(),
            learned: rows(tx, "SELECT address FROM learned_senders", |row| row.get(0))
                .into_iter()
                .collect(),
            to_learn: rows(tx, "SELECT address FROM senders_to_learn", |row| row.get(0))
                .into_iter()
                .collect(),
            dealings: rows(
                tx,
                "SELECT message_id, address, ifnull(is_look, 0), ifnull(at, 0) FROM dealings
                 ORDER BY at, message_id",
                |row| {
                    Ok(Dealing {
                        message: row.get(0)?,
                        address: row.get(1)?,
                        is_look: row.get(2)?,
                        at: row.get(3)?,
                    })
                },
            ),
            written: rows(
                tx,
                "SELECT account_id, address FROM addresses WHERE written > 0",
                |row| Ok((row.get(0)?, row.get::<_, String>(1)?.to_ascii_lowercase())),
            )
            .into_iter()
            .collect(),
        }
    }

    fn role(&self, folder: i64) -> Option<FolderRole> {
        self.folders[&folder].0
    }

    fn only_sender(&self, message: i64) -> Option<&String> {
        match &self.messages[&message].senders[..] {
            [only] => Some(only),
            _ => None,
        }
    }

    fn was_written_by_user(&self, placement: &Placement) -> bool {
        let is_own = || {
            let sender = self.only_sender(placement.message);
            sender.is_some_and(|sender| self.own.contains(sender))
        };
        !placement.draft && (self.role(placement.folder) == Some(FolderRole::Sent) || is_own())
    }

    /// The conversations in which the user has written.
    fn conversations_of_user(&self) -> BTreeSet<i64> {
        let mut written = self.placements.iter();
        let mut threads = BTreeSet::new();
        while let Some(p) = written.find(|p| self.was_written_by_user(p)) {
            threads.insert(p.thread);
        }
        threads
    }

    /// The address that is saved for looking up what somebody has sent.
    fn check_senders(&self, tx: &Transaction<'_>, case: &str) {
        for (id, sender) in rows(tx, "SELECT id, sender_address FROM messages", |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        }) {
            assert_eq!(
                sender.as_ref(),
                self.only_sender(id),
                "{case}: sender of {id}"
            );
        }
    }

    /// What the user thinks of a sender, one day after the other.
    fn is_unwanted(&self, address: &str) -> bool {
        let mut days: Vec<(i64, bool)> = Vec::new();
        for dealing in &self.dealings {
            if dealing.address.as_deref() != Some(address) {
                continue;
            }
            match days.last_mut() {
                Some((start, looked)) if dealing.at - *start < 86_400 => *looked |= dealing.is_look,
                _ => days.push((dealing.at, dealing.is_look)),
            }
        }
        let mut is_unwanted = false;
        for end in 1..=days.len() {
            let ignored = days[..end].iter().rev().take_while(|(_, look)| !look);
            let ignored = ignored.count();
            let has_looked = ignored < end;
            if ignored >= if has_looked { 15 } else { 4 } {
                is_unwanted = true;
            } else if ignored == 0 {
                // The second look, if there were not many days without one in between.
                let before = &days[..end - 1];
                let since = before.iter().rev().take_while(|(_, look)| !look).count();
                let earlier = &before[..before.len() - since];
                let is_first = earlier.is_empty();
                is_unwanted &= since >= if is_first { 4 } else { 15 };
            }
        }
        is_unwanted
    }

    /// What was learned follows from what is remembered, and that fits where the messages are.
    fn check_habits(&self, case: &str) {
        for address in self.dealings.iter().filter_map(|d| d.address.as_ref()) {
            if !self.to_learn.contains(address) {
                let expected = !self.senders.contains_key(address) && self.is_unwanted(address);
                let is_learned = self.learned.contains(address);
                assert_eq!(is_learned, expected, "{case}: learned {address}");
            }
        }
        for address in self.learned.difference(&self.to_learn) {
            let is_known = |d: &Dealing| d.address.as_ref() == Some(address);
            assert!(self.dealings.iter().any(is_known), "{case}: {address}");
        }
        for dealing in &self.dealings {
            let Some(address) = &dealing.address else {
                continue;
            };
            let Some(message) = self.messages.get(&dealing.message) else {
                continue;
            };
            assert_eq!(self.only_sender(dealing.message), Some(address), "{case}");
            assert!(message.is_bulk, "{case}: {}", dealing.message);
            if !dealing.is_look {
                let is_telling = matches!(message.kind, Some(Kind::Offer | Kind::Other));
                assert!(is_telling, "{case}");
                let mut places = self.placements.iter();
                let kept = places.find(|p| {
                    p.message == dealing.message && self.role(p.folder) != Some(FolderRole::Trash)
                });
                assert!(
                    kept.is_none(),
                    "{case}: {} was not deleted",
                    dealing.message
                );
            }
        }
    }

    /// Where a message belongs, whatever the others in its conversation are.
    fn reason(&self, id: i64, of_user: &BTreeSet<i64>) -> Option<Reason> {
        let message = &self.messages[&id];
        let sender = self.only_sender(id);
        let for_sender = sender.and_then(|sender| self.senders.get(sender));
        let is_known = sender
            .is_some_and(|sender| self.written.contains(&(message.account, sender.clone())))
            || message
                .thread
                .is_some_and(|thread| of_user.contains(&thread));
        match (message.chosen, message.kind, for_sender) {
            (Some(true), ..) => Some(Reason::Chosen),
            (Some(false), ..) => None,
            (None, Some(Kind::Promotion | Kind::Offer), Some(for_sender)) => {
                for_sender.then_some(Reason::Sender)
            }
            (None, Some(Kind::Promotion), None) if !is_known => Some(Reason::Content),
            (None, Some(Kind::Offer), None)
                if !is_known
                    && message.is_bulk
                    && sender.is_some_and(|sender| self.learned.contains(sender)) =>
            {
                Some(Reason::Learned)
            }
            (None, ..) => None,
        }
    }
}

/// Compares everything that is derived with working it out, and what the lists show of it. `case` is
/// printed if it differs.
fn audit(tx: &Transaction<'_>, case: &str) -> BTreeMap<i64, Reason> {
    let world = World::read(tx);
    let (expected, found) = compare(&world, case);
    world.check_senders(tx, case);
    world.check_habits(case);
    check_lists(tx, &world, expected, &found, case);
    found
}

/// Returns the placements as they should be, and the messages among the promotions.
fn compare(world: &World, case: &str) -> (Vec<Placement>, BTreeMap<i64, Reason>) {
    let of_user = world.conversations_of_user();
    let reasons: BTreeMap<_, _> = world
        .messages
        .keys()
        .map(|&id| (id, world.reason(id, &of_user)))
        .collect();
    // What a conversation has in one folder.
    let mut together: BTreeMap<(i64, i64), Vec<&Placement>> = BTreeMap::new();
    for p in &world.placements {
        together.entry((p.folder, p.thread)).or_default().push(p);
    }
    let mut found = BTreeMap::new();
    let mut expected: Vec<Placement> = Vec::new();
    for p in &world.placements {
        let others = &together[&(p.folder, p.thread)];
        let newest = others.iter().map(|q| (q.received_at, q.id)).max();
        let is_promotion = world.role(p.folder) == Some(FolderRole::Inbox)
            && others.iter().all(|q| reasons[&q.message].is_some());
        let right = Placement {
            is_latest: newest == Some((p.received_at, p.id)),
            is_promotion,
            ..*p
        };
        assert_eq!(p.is_latest, right.is_latest, "{case}: is_latest of {p:?}");
        assert_eq!(
            p.is_promotion, right.is_promotion,
            "{case}: is_promotion of {p:?}"
        );
        if is_promotion {
            found.insert(p.message, reasons[&p.message].unwrap());
        }
        expected.push(right);
    }
    for (folder, (_, counts)) in &world.folders {
        let here = || expected.iter().filter(|p| p.folder == *folder);
        let right = [
            here().count(),
            here().filter(|p| p.is_latest).count(),
            here().filter(|p| p.is_promotion).count(),
            here().filter(|p| p.is_latest && p.is_promotion).count(),
        ];
        assert_eq!(*counts, right, "{case}: counts of folder {folder}");
    }
    (expected, found)
}

fn check_lists(
    tx: &Transaction<'_>,
    world: &World,
    mut expected: Vec<Placement>,
    found: &BTreeMap<i64, Reason>,
    case: &str,
) {
    for &id in world.messages.keys() {
        let reason = sorting::reason(tx, id).unwrap();
        assert_eq!(reason, found.get(&id).copied(), "{case}: why, message {id}");
    }

    expected.sort_by_key(|p| std::cmp::Reverse((p.received_at, p.id)));
    let all: Vec<i64> = world.folders.keys().copied().collect();
    let inboxes = folders::inboxes(tx).unwrap();
    let lists = all
        .iter()
        .map(|folder| vec![*folder])
        .chain([inboxes.clone(), all.clone()]);
    for folders in lists {
        for section in [Section::Everything, Section::Main, Section::Promotions] {
            let case = format!("{case}: {section:?} of {folders:?}");
            let is_shown = |p: &&Placement| {
                folders.contains(&p.folder)
                    && match section {
                        Section::Everything => true,
                        Section::Main => !p.is_promotion,
                        Section::Promotions => p.is_promotion,
                    }
            };
            let shown: Vec<_> = expected.iter().filter(is_shown).collect();
            check_list(tx, &folders, section, &shown, world, &case);
        }
    }
    let unread = |section| {
        let mut unread: BTreeMap<i64, u32> = BTreeMap::new();
        for account in [1, 2] {
            unread.extend(folders::unread(tx, account, section).unwrap());
        }
        let in_inboxes: u32 = inboxes.iter().map(|inbox| unread[inbox]).sum();
        let total = folders::unread_in_inboxes(tx, section).unwrap();
        assert_eq!(in_inboxes, total, "{case}: unread in inboxes");
        unread
    };
    let (main, promotions) = (unread(Section::Main), unread(Section::Promotions));
    for (folder, count) in unread(Section::Everything) {
        assert_eq!(
            count,
            main[&folder] + promotions[&folder],
            "{case}: {folder}"
        );
    }
}

fn check_list(
    tx: &Transaction<'_>,
    folders: &[i64],
    section: Section,
    shown: &[&Placement],
    world: &World,
    case: &str,
) {
    for kind in [Rows::Messages, Rows::Conversations] {
        let rows: Vec<_> = shown
            .iter()
            .filter(|p| kind == Rows::Messages || p.is_latest)
            .collect();
        let expected: Vec<i64> = rows.iter().map(|p| p.id).collect();
        // In pages, so that they have to fit together.
        let mut listed = Vec::new();
        while listed.len() < expected.len() + 1 {
            let page = messages::list(tx, folders, section, kind, listed.len(), 7).unwrap();
            if page.is_empty() {
                break;
            }
            listed.extend(page.iter().map(|row| row.placement_id));
        }
        assert_eq!(listed, expected, "{case}: {kind:?}");
        let ids = messages::ids(tx, folders, section, kind, 0, 10_000).unwrap();
        let expected_ids: Vec<i64> = rows
            .iter()
            .map(|p| match kind {
                Rows::Messages => p.message,
                Rows::Conversations => p.thread,
            })
            .collect();
        assert_eq!(ids, expected_ids, "{case}: {kind:?}");

        let count = |folder: &i64| messages::count(tx, *folder, section, kind).unwrap() as usize;
        assert_eq!(
            folders.iter().map(count).sum::<usize>(),
            rows.len(),
            "{case}: {kind:?}"
        );
        for (index, id) in ids.iter().enumerate() {
            // The first one counts if a message is there twice.
            let first = ids.iter().position(|other| other == id).unwrap();
            if first < index {
                continue;
            }
            let message = rows[index].message;
            let position = messages::position(tx, folders, section, kind, message).unwrap();
            assert_eq!(
                position,
                Some(index as u32),
                "{case}: {kind:?} of {message}"
            );
        }
        assert!(
            messages::missing(tx, Some(folders), section, kind, &ids)
                .unwrap()
                .is_empty(),
            "{case}: {kind:?}"
        );
        if kind == Rows::Messages {
            let others: Vec<i64> = world.messages.keys().copied().collect();
            let others: Vec<i64> = others.into_iter().filter(|id| !ids.contains(id)).collect();
            // Looking for all of them in every list takes too long.
            for &id in others.iter().filter(|_| folders == [INBOX]) {
                let position = messages::position(tx, folders, section, kind, id).unwrap();
                assert_eq!(position, None, "{case}: {id} is not there");
            }
            let missing = messages::missing(tx, Some(folders), section, kind, &others).unwrap();
            assert_eq!(missing, others, "{case}");
        }
    }
    let unread = shown.iter().filter(|p| !p.seen).count();
    let found = read_all::unread(tx, folders, section).unwrap();
    assert_eq!(found.count as usize, unread, "{case}: unread");
}

/// What the random runs remember from one step to the next.
struct State {
    rng: Rng,
    /// What the servers have sent, with the account.
    made: Vec<(i64, NewMessage)>,
    next_uid: u32,
    validity: u32,
    undoable: Vec<Vec<Origin>>,
    corrections: Vec<Correction>,
    drafts: Vec<i64>,
    now: i64,
    /// For what the user does, which goes on for months.
    today: i64,
    log: Vec<String>,
    /// How often something was among the promotions for each reason, and has come and gone.
    seen: BTreeMap<&'static str, u32>,
}

const PEOPLE: [&str; 11] = [
    // The words of these are the same, or there are none.
    "shop.store@example",
    "_@_",
    "shop@store.example",
    "Shop@Store.example",
    "news@paper.example",
    "NEWS@paper.EXAMPLE",
    "friend@people.example",
    "Friend@people.example",
    "deals@travel.example",
    "me@OWN.example",
    "ME@gmail.example",
];

/// What the first account can be called.
const OWN: [&str; 3] = ["me@own.example", "shop@store.example", "me@else.example"];

/// Adds an account without any folders.
fn add_account(tx: &Transaction<'_>, email: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
             smtp_host, smtp_port, smtp_tls, state, created_at)
         VALUES (3, ?1, 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0)",
        [email],
    )?;
    Ok(())
}

impl State {
    fn sender(&mut self) -> Option<String> {
        let mut person = || *self.rng.choice(&PEOPLE).unwrap();
        let (one, other) = (person(), person());
        match self.rng.u8(..12) {
            0 => None,
            1 => Some("[]".to_owned()),
            2 => Some(format!(
                r#"[{{"name":null,"email":"{one}"}},{{"name":"B","email":"{other}"}}]"#
            )),
            // The people that the user knows are rare.
            _ if self.rng.u8(..4) > 0 => from(PEOPLE[self.rng.usize(..4)]),
            _ => from(one),
        }
    }

    fn header(&mut self) -> String {
        format!("{}@mail.example", self.rng.u32(..40))
    }

    fn uid(&mut self) -> u32 {
        self.next_uid += 1;
        self.next_uid
    }

    fn folder(&mut self, account: i64) -> i64 {
        let all = FOLDERS[account as usize - 1];
        // Half of everything happens in the inbox.
        if self.rng.bool() {
            all[0]
        } else {
            *self.rng.choice(all).unwrap()
        }
    }

    /// Any message in an inbox, or in any folder.
    fn any(&mut self, tx: &Transaction<'_>) -> Option<(i64, i64)> {
        let condition = if self.rng.u8(..4) > 0 {
            "folder_id IN (1, 11)"
        } else {
            "1"
        };
        let sql = format!("SELECT message_id, folder_id FROM placements WHERE {condition}");
        let all: Vec<(i64, i64)> = rows(tx, &sql, |row| Ok((row.get(0)?, row.get(1)?)));
        self.rng.choice(all)
    }

    fn choice(&mut self) -> Option<bool> {
        *self
            .rng
            .choice(&[Some(true), Some(true), Some(false), None])
            .unwrap()
    }

    /// The messages of a conversation in a folder, or only the one.
    fn chosen(&mut self, tx: &Transaction<'_>, (message, folder): (i64, i64)) -> Vec<i64> {
        if self.rng.u8(..4) == 0 {
            return vec![message];
        }
        let thread = "SELECT thread_id FROM messages WHERE id = ?1";
        let thread = tx.query_row(thread, [message], |row| row.get(0)).unwrap();
        threads::in_folders(tx, &[thread], &[folder]).unwrap()
    }

    fn step(&mut self, tx: &Transaction<'_>) -> Result<()> {
        self.now += self.rng.i64(0..5);
        let now = self.now;
        self.today += self.rng.i64(0..86_400);
        let action = self.rng.u8(..36);
        let place = self.any(tx);
        self.log.push(format!("{action} with {place:?}"));
        match (action, place) {
            (0..=5, _) => {
                let account = self.rng.i64(1..=2);
                let number = self.made.len() as u32;
                let references = (0..self.rng.usize(..3)).map(|_| self.header());
                let references: Vec<_> = references.collect();
                let new = NewMessage {
                    // The same Message-ID can turn up again.
                    message_id_header: Some(self.header()),
                    gm_msgid: (account == 2).then_some(u64::from(number) + 1),
                    references_json: Some(format!("{references:?}")),
                    subject: Some(number.to_string()),
                    from_json: self.sender(),
                    to_json: from(self.rng.choice(&PEOPLE).unwrap()),
                    received_at: self.rng.i64(0..40),
                    size: self.rng.u32(1..3),
                    is_bulk: *self
                        .rng
                        .choice(&[None, Some(false), Some(true), Some(true)])
                        .unwrap(),
                    ..NewMessage::default()
                };
                let folder = self.folder(account);
                self.made.push((account, new.clone()));
                self.save(tx, account, folder, new)?;
                if self.rng.bool() {
                    let newest = "SELECT max(id) FROM messages";
                    let id = tx.query_row(newest, [], |row| row.get(0))?;
                    let kind = if self.rng.u8(..3) > 0 {
                        Kind::Promotion
                    } else {
                        self.kind()
                    };
                    sorting::set_kind(tx, id, kind, 1)?;
                }
            }
            // The same message in another folder.
            (6..=7, _) => {
                if let Some((account, message)) = self.rng.choice(&self.made).cloned() {
                    let folder = self.folder(account);
                    self.save(tx, account, folder, message)?;
                }
            }
            // First without its headers, and later with them.
            (8, _) => {
                let number = self.made.len() as u32;
                let bare = NewMessage {
                    gm_msgid: Some(u64::from(number) + 1),
                    received_at: self.rng.i64(0..40),
                    size: 1,
                    ..NewMessage::default()
                };
                let whole = NewMessage {
                    message_id_header: Some(self.header()),
                    in_reply_to: Some(self.header()),
                    from_json: self.sender(),
                    ..bare.clone()
                };
                self.made.push((2, whole));
                self.save(tx, 2, LABEL_INBOX, bare)?;
            }
            (9..=12, Some((message, _))) => {
                let kind = if self.rng.bool() {
                    Kind::Promotion
                } else {
                    self.kind()
                };
                sorting::set_kind(tx, message, kind, 1)?;
            }
            // As the user does it, and sometimes takes it back.
            (13..=14, Some((message, _))) if self.rng.bool() => {
                let is_promotion = self.rng.u8(..3) > 0;
                let subject = sorting::of_messages(tx, &[message], is_promotion)?;
                let (messages, senders) = (&subject.messages, &subject.senders);
                let correction = sorting::correct(tx, messages, senders, is_promotion)?;
                self.corrections.push(correction);
                if self.rng.bool() {
                    while sorting::step(tx)? {}
                }
                if self.rng.u8(..3) == 0
                    && let Some(correction) = self.rng.choice(&self.corrections)
                {
                    sorting::take_back(tx, correction)?;
                }
            }
            (13..=14, Some(place)) => {
                let (messages, choice) = (self.chosen(tx, place), self.choice());
                sorting::choose(tx, &messages, choice)?;
            }
            (15..=16, Some((message, _))) => {
                if let Some(sender) = sorting::sender(tx, message)? {
                    let choice = self.choice();
                    sorting::choose_sender(tx, &sender, choice)?;
                    assert_eq!(sorting::sender_choice(tx, &sender)?, choice);
                }
            }
            (17..=18, Some(place)) => {
                let account = if place.1 < LABEL_INBOX { 1 } else { 2 };
                let to = self.folder(account);
                let messages = self.chosen(tx, place);
                let outcome = moves::move_to(tx, &messages, &[place.1], to, now)?;
                self.undoable.push(outcome.origins);
            }
            (19, Some(place)) => {
                let (messages, folder) = (self.chosen(tx, place), [place.1]);
                let outcome = match self.rng.u8(..3) {
                    0 => moves::archive(tx, &messages, &folder, now)?,
                    1 => moves::junk(tx, &messages, &folder, true, now)?,
                    _ => moves::junk(tx, &messages, &folder, false, now)?,
                };
                self.undoable.push(outcome.origins);
            }
            (20, Some(place)) => {
                let messages = self.chosen(tx, place);
                let for_good = self.rng.bool();
                let outcome = moves::delete(tx, &messages, &[place.1], for_good, now)?;
                self.undoable.push(outcome.origins);
            }
            (21..=22, _) => {
                if let Some(origins) = self.undoable.pop() {
                    moves::undo(tx, &origins, now)?;
                }
            }
            (23, Some(place)) => {
                let (messages, value) = (self.chosen(tx, place), self.rng.bool());
                operations::set_flag(tx, &messages, Flag::Seen, value, now)?;
            }
            // Somebody else has deleted it, or marked it as a draft.
            (24, Some((message, folder))) => {
                let uid =
                    "SELECT max(uid) FROM placements WHERE message_id = ?1 AND folder_id = ?2";
                let uid: i64 = tx.query_row(uid, [message, folder], |row| row.get(0))?;
                if let Ok(uid) = u32::try_from(uid) {
                    if self.rng.u8(..4) > 0 {
                        messages::remove(tx, folder, &[uid])?;
                    } else {
                        let draft = self.rng.bool();
                        let flags = Flags {
                            draft,
                            ..Flags::default()
                        };
                        messages::set_flags(tx, folder, uid, flags)?;
                    }
                }
            }
            (25, _) => {
                self.answer_from_server(tx, 1)?;
                self.answer_from_server(tx, 2)?;
            }
            (26, _) => match self.rng.u8(..5) {
                0 => {
                    let bin = *self.rng.choice(&[TRASH, JUNK, LABEL_TRASH]).unwrap();
                    if let Ok(contents) = emptying::contents(tx, bin)? {
                        emptying::plan(tx, &contents)?;
                        while emptying::step(tx, now)?.is_some() {}
                    }
                }
                1 => {
                    let account = self.rng.i64(1..=2);
                    messages::remove_orphans(tx, account, 1000)?;
                }
                2 => {
                    self.validity += 1;
                    let account = self.rng.i64(1..=2);
                    let folder = self.folder(account);
                    folders::open(tx, folder, self.validity)?;
                    tx.execute("UPDATE folders SET backfill_uid_low = 1", [])?;
                }
                // Another folder is used for what was sent, or the inbox is another one.
                3 => {
                    let folder = self.rng.bool().then_some(WORK);
                    let _ = folder_roles::choose(tx, 1, FolderRole::Sent, folder)?;
                }
                _ => {
                    let is_inbox = self.rng.u8(..3) > 0;
                    let folder = NewFolder {
                        remote_name: "INBOX".to_owned(),
                        display_name: "Inbox".to_owned(),
                        role: is_inbox.then_some(FolderRole::Inbox),
                        delimiter: None,
                        selectable: true,
                    };
                    folders::save(tx, self.rng.i64(1..=2), &folder)?;
                }
            },
            // The user answers, which may be discarded or sent.
            (27..=28, Some((message, _))) => self.write_answer(tx, message)?,
            (29, _) => {
                if let Some(id) = self.drafts.pop() {
                    if self.rng.bool() {
                        drafts::discard(tx, id)?;
                    } else {
                        self.send(tx, id)?;
                    }
                }
            }
            // The whole message has better headers.
            (30, Some((message, _))) => {
                let body = NewBody {
                    headers: Headers {
                        from_json: self.sender(),
                        in_reply_to: Some(self.header()),
                        ..Headers::default()
                    },
                    blob_key: format!("{}", self.uid()),
                    ..NewBody::default()
                };
                bodies::save(tx, message, &body, now)?;
            }
            // The user has other addresses, which may be those of people that have written.
            (31, _) => {
                let own = *self.rng.choice(&OWN).unwrap();
                match self.rng.u8(..3) {
                    0 => {
                        let change = "UPDATE accounts SET email = ?1 WHERE id = 1";
                        tx.execute(change, [own])?;
                    }
                    1 => accounts::delete(tx, 3)?,
                    _ => {
                        accounts::delete(tx, 3)?;
                        add_account(tx, "FRIEND@people.example")?;
                    }
                }
            }
            // The user keeps deleting what somebody writes, and looks at some of it.
            (32..=33, _) => {
                let sender = PEOPLE[self.rng.usize(..5)];
                let account = self.rng.i64(1..=2);
                let (inbox, trash) =
                    [(INBOX, TRASH), (LABEL_INBOX, LABEL_TRASH)][account as usize - 1];
                let deleted = self.rng.usize(1..8);
                for number_of_day in 0..deleted + 2 {
                    let number = self.made.len() as u32;
                    let new = NewMessage {
                        message_id_header: Some(format!("news-{number}@mail.example")),
                        gm_msgid: (account == 2).then_some(u64::from(number) + 1),
                        from_json: from(sender),
                        received_at: self.rng.i64(0..40),
                        is_bulk: Some(true),
                        uid: self.uid(),
                        ..NewMessage::default()
                    };
                    self.made.push((account, new.clone()));
                    messages::save(tx, account, inbox, &new)?;
                    let id = tx.query_row("SELECT max(id) FROM messages", [], |row| row.get(0))?;
                    let kind = *self
                        .rng
                        .choice(&[Kind::Offer, Kind::Offer, Kind::Other])
                        .unwrap();
                    sorting::set_kind(tx, id, kind, 1)?;
                    if self.rng.u8(..10) == 0 {
                        self.show(tx, id)?;
                    }
                    if number_of_day >= deleted {
                        // It is still there.
                        continue;
                    }
                    let outcome = moves::delete(tx, &[id], &[inbox], false, now)?;
                    self.undoable.push(outcome.origins);
                    if self.rng.bool() {
                        moves::delete(tx, &[id], &[trash], true, now)?;
                    }
                    habits::settle(tx, self.today)?;
                    self.today += 86_400;
                }
                if self.rng.bool() {
                    while sorting::step(tx)? {}
                }
            }
            (34, Some((message, _))) => self.show(tx, message)?,
            (35, _) => while sorting::step(tx)? {},
            _ => {}
        }
        habits::settle(tx, self.today)
    }

    fn show(&mut self, tx: &Transaction<'_>, message: i64) -> Result<()> {
        let showing = Showing {
            milliseconds: self.rng.u32(..8000),
            is_next: self.rng.bool(),
            was_unread: self.rng.bool(),
        };
        habits::shown(tx, message, showing)
    }

    fn kind(&mut self) -> Kind {
        *self.rng.choice(&KINDS).unwrap()
    }

    fn save(
        &mut self,
        tx: &Transaction<'_>,
        account: i64,
        folder: i64,
        new: NewMessage,
    ) -> Result<()> {
        let new = NewMessage {
            uid: self.uid(),
            flags: Flags {
                seen: self.rng.bool(),
                ..Flags::default()
            },
            ..new
        };
        messages::save(tx, account, folder, &new)
    }

    /// The server has done, or refuses, what comes next.
    fn answer_from_server(&mut self, tx: &Transaction<'_>, account: i64) -> Result<()> {
        let operations::Next::Now {
            operation_id,
            folder,
            ..
        } = operations::next(tx, account, self.now, 300)?
        else {
            return Ok(());
        };
        let Some(batch) = operations::begin(tx, operation_id, folder.id, 100, self.now)? else {
            return Ok(());
        };
        if self.rng.u8(..4) == 0 {
            operations::fail(tx, &batch, "server_error")?;
        } else if let Change::Flag { .. } = batch.change {
            operations::complete(tx, &batch)?;
        } else {
            let uids: Vec<_> = batch
                .messages
                .iter()
                .map(|(_, uid)| (*uid, self.uid()))
                .collect();
            moves::complete(tx, &batch, &uids)?;
            moves::tidy(tx, folder.id)?;
        }
        Ok(())
    }

    fn write_answer(&mut self, tx: &Transaction<'_>, message: i64) -> Result<()> {
        let (parent, account): (Option<String>, i64) = tx.query_row(
            "SELECT message_id_header, account_id FROM messages WHERE id = ?1",
            [message],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let content = Content {
            account_id: account,
            subject: "answer".to_owned(),
            ..Content::default()
        };
        let start = Import {
            content: content.clone(),
            message_id_header: format!("draft-{}@mail.example", self.uid()),
            in_reply_to: parent,
            ..Import::default()
        };
        if let Some(id) = drafts::answer(tx, &start, self.now)? {
            let summary = Summary {
                from_json: from(if account == 1 {
                    "me@own.example"
                } else {
                    "me@gmail.example"
                }),
                ..Summary::default()
            };
            drafts::save(tx, id, &content, &summary, self.now)?;
            self.drafts.push(id);
        }
        Ok(())
    }

    fn send(&mut self, tx: &Transaction<'_>, draft_id: i64) -> Result<()> {
        let Some(draft) = drafts::get(tx, draft_id)? else {
            return Ok(());
        };
        let entry = NewEntry {
            draft_id,
            version: draft.version,
            blob_key: format!("{}", self.uid()),
            sender: "me@own.example".to_owned(),
            // Seldom, or soon there is nobody left whom the user does not know.
            recipients: vec![
                if self.rng.u8(..3) == 0 {
                    "DEALS@travel.example"
                } else {
                    "x@y.example"
                }
                .to_owned(),
            ],
            bcc: Vec::new(),
            send_at: None,
        };
        if let Some(id) = outbox::add(tx, &entry, self.now)? {
            outbox::begin(tx, id, self.now)?;
            outbox::sent(tx, id, self.now)?;
        }
        Ok(())
    }

    /// Compares, and notes what has happened, so that a run without anything to see is noticed.
    fn audit(&mut self, tx: &Transaction<'_>, seed: u64, before: &mut BTreeMap<i64, Reason>) {
        let from = self.log.len().saturating_sub(6);
        let case = format!(
            "seed {seed}, step {}, {:?}",
            self.log.len(),
            &self.log[from..]
        );
        let now = if self.log.len().is_multiple_of(10) {
            audit(tx, &case)
        } else {
            compare(&World::read(tx), &case).1
        };
        let mut note = |what| *self.seen.entry(what).or_default() += 1;
        for (id, reason) in &now {
            note(match reason {
                Reason::Chosen => "chosen",
                Reason::Sender => "sender",
                Reason::Content => "content",
                Reason::Learned => "learned",
            });
            if !before.contains_key(id) {
                note("moved to the promotions");
            }
        }
        for id in before.keys().filter(|id| !now.contains_key(id)) {
            let is_there = "SELECT EXISTS (SELECT 1 FROM placements
                WHERE message_id = ?1 AND folder_id IN (1, 11))";
            if tx.query_row(is_there, [id], |row| row.get(0)).unwrap() {
                note("back in the inbox");
            }
        }
        *before = now;
    }
}

/// The seeds of the random runs. More of them take minutes, for example `COLIMAIL_SEEDS=0..500`.
fn seeds() -> Range<u64> {
    let Ok(wanted) = env::var("COLIMAIL_SEEDS") else {
        return 0..8;
    };
    let (from, to) = wanted.split_once("..").unwrap();
    from.parse().unwrap()..to.parse().unwrap()
}

/// Everything that can change where a message belongs, in any order.
#[tokio::test(flavor = "multi_thread")]
async fn random_changes_give_the_same_as_starting_over() {
    let mut runs = JoinSet::new();
    for seed in seeds() {
        runs.spawn(random_changes(seed));
    }
    let mut seen: BTreeMap<&str, u32> = BTreeMap::new();
    while let Some(result) = runs.join_next().await {
        for (what, count) in result.unwrap() {
            *seen.entry(what).or_default() += count;
        }
    }
    println!("{seen:?}");
    for what in [
        "chosen",
        "sender",
        "content",
        "learned",
        "moved to the promotions",
        "back in the inbox",
    ] {
        assert!(
            seen.get(what).is_some_and(|count| *count > 20),
            "{what}: {seen:?}"
        );
    }
}

async fn random_changes(seed: u64) -> BTreeMap<&'static str, u32> {
    let mut fixture = fixture().await;
    let mut state = State {
        rng: Rng::with_seed(seed),
        made: Vec::new(),
        next_uid: 0,
        validity: 1,
        undoable: Vec::new(),
        corrections: Vec::new(),
        drafts: Vec::new(),
        now: 1000,
        today: 0,
        log: Vec::new(),
        seen: BTreeMap::new(),
    };
    let mut known = BTreeMap::new();
    for step in 0..150 {
        if step % 60 == 59 {
            fixture = fixture.restarted().await;
        }
        (state, known) = fixture
            .write(move |tx| {
                // Several changes can end up in one transaction.
                for _ in 0..state.rng.usize(1..=3) {
                    if let Err(error) = state.step(tx) {
                        panic!("seed {seed}, {:?}: {error}", state.log.last());
                    }
                }
                Ok((state, known))
            })
            .await;
        let compare = fixture.store.read(move |tx| {
            state.audit(tx, seed, &mut known);
            Ok((state, known))
        });
        (state, known) = compare.await.unwrap();
    }
    fixture.write(|tx| accounts::delete(tx, 1)).await;
    let end = fixture.store.read(move |tx| {
        audit(tx, &format!("seed {seed}, without the first account"));
        Ok(())
    });
    end.await.unwrap();
    state.seen
}

#[tokio::test]
async fn one_message_in_the_inbox_keeps_its_conversation_there() {
    let fixture = fixture().await;
    fixture
        .write(|tx| {
            messages::save(tx, 1, INBOX, &message(1, "shop@store.example"))?;
            messages::save(tx, 1, INBOX, &message(2, "shop@store.example"))?;
            sorting::set_kind(tx, 1, Kind::Promotion, 1)?;
            sorting::set_kind(tx, 2, Kind::Promotion, 1)
        })
        .await;
    let both = BTreeMap::from([(1, Reason::Content), (2, Reason::Content)]);
    assert_eq!(fixture.promotions().await, both);

    // It is not sorted yet, and belongs to the first one.
    let third = answer(3, "shop@store.example", 1);
    fixture
        .write(move |tx| messages::save(tx, 1, INBOX, &third))
        .await;
    let second = BTreeMap::from([(2, Reason::Content)]);
    assert_eq!(fixture.promotions().await, second);
    fixture
        .write(|tx| sorting::set_kind(tx, 3, Kind::Promotion, 1))
        .await;
    assert_eq!(fixture.promotions().await.len(), 3);

    // In the archive, there are no promotions.
    let moved = fixture.write(|tx| moves::move_to(tx, &[1, 3], &[INBOX], ARCHIVE, 0));
    let origins = moved.await.origins;
    assert_eq!(fixture.promotions().await, second);
    fixture.write(move |tx| moves::undo(tx, &origins, 0)).await;
    assert_eq!(fixture.promotions().await.len(), 3);
}

/// What comes first decides: the message, a transaction, the sender, what the user has written, and
/// only then the content.
#[tokio::test]
async fn the_user_knows_better_but_only_offers_follow_a_sender() {
    let fixture = fixture().await;
    const SHOP: &str = "shop@store.example";
    fixture
        .write(|tx| {
            for (number, kind) in (1..).zip(KINDS) {
                messages::save(tx, 1, INBOX, &message(number, "Shop@Store.example"))?;
                sorting::set_kind(tx, number.into(), kind, 1)?;
            }
            // Not known yet.
            messages::save(tx, 1, INBOX, &message(7, SHOP))
        })
        .await;
    assert_eq!(
        fixture.promotions().await,
        BTreeMap::from([(2, Reason::Content)])
    );

    fixture
        .write(|tx| sorting::choose_sender(tx, SHOP, Some(true)))
        .await;
    let offers = BTreeMap::from([(2, Reason::Sender), (3, Reason::Sender)]);
    assert_eq!(fixture.promotions().await, offers);
    // What the user has chosen themselves goes there, whatever it is.
    let all = [1, 2, 3, 4, 5, 6, 7];
    fixture
        .write(move |tx| sorting::choose(tx, &all, Some(true)))
        .await;
    let expected = all.map(|id| (id, Reason::Chosen)).into();
    assert_eq!(fixture.promotions().await, expected);
    fixture
        .write(move |tx| {
            sorting::choose(tx, &all, None)?;
            sorting::choose_sender(tx, SHOP, Some(false))
        })
        .await;
    assert!(fixture.promotions().await.is_empty());
    fixture
        .write(|tx| sorting::choose_sender(tx, SHOP, None))
        .await;
    assert_eq!(
        fixture.promotions().await,
        BTreeMap::from([(2, Reason::Content)])
    );

    // Writing to the shop brings back what it has sent, unless the user has decided about it.
    fixture
        .write(|tx| {
            let sent = NewMessage {
                to_json: from("SHOP@store.example"),
                ..message(8, "me@own.example")
            };
            messages::save(tx, 1, SENT, &sent)
        })
        .await;
    assert!(fixture.promotions().await.is_empty());
    fixture
        .write(|tx| sorting::choose_sender(tx, SHOP, Some(true)))
        .await;
    assert_eq!(fixture.promotions().await, offers);
}

/// Everything that is known about the user counts as soon as it changes.
#[tokio::test]
async fn what_the_user_has_written_stays_in_the_inbox() {
    let fixture = fixture().await;
    fixture
        .write(|tx| {
            for number in 1..=2 {
                messages::save(tx, 1, INBOX, &message(number, "shop@store.example"))?;
                sorting::set_kind(tx, number.into(), Kind::Promotion, 1)?;
            }
            // An answer that was moved away. Somebody else's in the same folder says nothing.
            messages::save(tx, 1, WORK, &answer(3, "Me@Own.example", 1))?;
            messages::save(tx, 1, WORK, &answer(4, "friend@people.example", 2))
        })
        .await;
    let second = BTreeMap::from([(2, Reason::Content)]);
    assert_eq!(fixture.promotions().await, second);
    let delete = |from| fixture.write(move |tx| moves::delete(tx, &[3], &[from], true, 0));
    delete(WORK).await;
    assert_eq!(fixture.promotions().await, second, "it is in the trash");
    delete(TRASH).await;
    assert_eq!(fixture.promotions().await.len(), 2);

    // Another account of the user, which has written to this one.
    fixture
        .write(|tx| add_account(tx, "Friend@people.example"))
        .await;
    assert_eq!(fixture.promotions().await.len(), 1);
    fixture.write(|tx| accounts::delete(tx, 3)).await;
    assert_eq!(fixture.promotions().await.len(), 2);

    let rename = |email: &'static str| {
        fixture.write(move |tx| {
            tx.execute("UPDATE accounts SET email = ?1 WHERE id = 1", [email])?;
            Ok(())
        })
    };
    rename("friend@people.example").await;
    assert_eq!(fixture.promotions().await.len(), 1);
    rename("me@own.example").await;
    assert_eq!(fixture.promotions().await.len(), 2);

    // What is in the folder is something that the user has sent.
    let use_folder =
        |folder| fixture.write(move |tx| folder_roles::choose(tx, 1, FolderRole::Sent, folder));
    use_folder(Some(WORK)).await.unwrap();
    assert_eq!(fixture.promotions().await.len(), 1);
    use_folder(None).await.unwrap();
    assert_eq!(fixture.promotions().await.len(), 2);
}

/// The time says how long a notification may still wait.
#[tokio::test]
async fn new_messages_remember_when_they_were_saved() {
    let fixture = fixture().await;
    fixture
        .write(|tx| {
            let new = [NewMessage {
                received_at: 900,
                ..message(1, "shop@store.example")
            }];
            messages::save_all(tx, 1, INBOX, &new, messages::Batch::Arrived, 1000)?;
            assert_eq!(arrivals::pending(tx, true)?[0].saved_at, 1000);
            Ok(())
        })
        .await;
}

/// Everything that the user has decided, and where that has put the messages.
async fn decisions(fixture: &Fixture) -> (Vec<(i64, Option<bool>)>, Vec<(String, bool)>) {
    let read = fixture.store.read(|tx| {
        let messages = "SELECT id, chosen_promotion FROM messages ORDER BY id";
        let senders = "SELECT address, is_promotion FROM sorted_senders ORDER BY address";
        Ok((
            rows(tx, messages, |row| Ok((row.get(0)?, row.get(1)?))),
            rows(tx, senders, |row| Ok((row.get(0)?, row.get(1)?))),
        ))
    });
    read.await.unwrap()
}

async fn carry_out(fixture: &Fixture) {
    while fixture.write(sorting::step).await {}
}

#[tokio::test]
async fn a_correction_applies_to_the_conversation_and_the_sender_and_can_be_taken_back() {
    let fixture = fixture().await;
    let (shop, friend) = ("shop@store.example", "friend@people.example");
    fixture
        .write(move |tx| {
            // A conversation of two people, a bill, something else of the shop, and an old choice.
            for new in [
                message(1, shop),
                answer(2, friend, 1),
                message(3, shop),
                message(4, shop),
                message(5, shop),
                message(6, friend),
            ] {
                messages::save(tx, 1, INBOX, &new)?;
            }
            sorting::set_kind(tx, 3, Kind::Transaction, 1)?;
            sorting::set_kind(tx, 4, Kind::Offer, 1)?;
            sorting::choose(tx, &[5], Some(false))
        })
        .await;
    let before = decisions(&fixture).await;

    let correct = |ids: &'static [i64], is_promotion| {
        fixture.write(move |tx| {
            let subject = sorting::of_messages(tx, ids, is_promotion)?;
            let (messages, senders) = (&subject.messages, &subject.senders);
            let correction = sorting::correct(tx, messages, senders, is_promotion)?;
            Ok((subject, correction))
        })
    };
    let (subject, first) = correct(&[1], true).await;
    assert_eq!(
        BTreeSet::from_iter(subject.messages),
        BTreeSet::from([1, 2])
    );
    // Not the other one, whom the user did not choose.
    assert_eq!(subject.senders, [shop]);
    let expected = BTreeMap::from([(1, Reason::Chosen), (2, Reason::Chosen)]);
    assert_eq!(fixture.promotions().await, expected, "at once");
    // The rest is not forgotten if the process ends now.
    let fixture = fixture.restarted().await;
    carry_out(&fixture).await;
    let mut expected = expected;
    expected.insert(4, Reason::Sender);
    assert_eq!(fixture.promotions().await, expected);

    let undone = fixture
        .write(move |tx| sorting::take_back(tx, &first))
        .await;
    assert_eq!(BTreeSet::from_iter(undone), BTreeSet::from([1, 2]));
    carry_out(&fixture).await;
    assert_eq!(decisions(&fixture).await, before);
    assert!(fixture.promotions().await.is_empty());
}

#[tokio::test]
async fn taking_back_keeps_what_was_decided_later() {
    let fixture = fixture().await;
    let shop = "shop@store.example";
    fixture
        .write(move |tx| {
            for number in 1..=3 {
                messages::save(tx, 1, INBOX, &message(number, shop))?;
            }
            Ok(())
        })
        .await;
    let correct = |id: i64, is_promotion| {
        fixture.write(move |tx| sorting::correct(tx, &[id], &[shop.to_owned()], is_promotion))
    };
    let first = correct(1, true).await;
    // Nothing was carried out yet, and still each knows what was there before.
    let second = correct(2, false).await;
    let take_back = |correction| fixture.write(move |tx| sorting::take_back(tx, &correction));
    assert_eq!(take_back(first).await, [1]);
    carry_out(&fixture).await;
    let (_, senders) = decisions(&fixture).await;
    assert_eq!(senders, [(shop.to_owned(), false)]);
    assert_eq!(take_back(second).await, [2]);
    carry_out(&fixture).await;
    let (messages, senders) = decisions(&fixture).await;
    assert!(messages.iter().all(|(_, choice)| choice.is_none()));
    // The first one is what was there before the second.
    assert_eq!(senders, [(shop.to_owned(), true)]);
}

#[tokio::test]
async fn whose_messages_follow_a_correction() {
    let fixture = fixture().await;
    let (shop, own) = ("shop@store.example", "me@gmail.example");
    fixture
        .write(move |tx| {
            messages::save(tx, 1, INBOX, &message(1, shop))?;
            sorting::set_kind(tx, 1, Kind::Transaction, 1)?;
            // The user has answered from another account, which has arrived here as well.
            messages::save(tx, 1, INBOX, &message(2, shop))?;
            messages::save(tx, 1, INBOX, &answer(3, own, 2))?;
            messages::save(tx, 1, INBOX, &message(4, own))?;
            messages::save(tx, 1, WORK, &message(5, shop))?;
            let of = |ids: &[i64], is_promotion| {
                let subject = sorting::of_messages(tx, ids, is_promotion).unwrap();
                (subject.messages.len(), subject.senders)
            };
            let shop = || vec![shop.to_owned()];
            // Hiding one bill says nothing about the sender, but wanting to see one does.
            assert_eq!(of(&[1], true), (1, vec![]));
            assert_eq!(of(&[1], false), (1, shop()));
            assert_eq!(of(&[3], true), (2, vec![]));
            assert_eq!(of(&[4], true), (1, vec![]));
            assert_eq!(of(&[5], true), (0, vec![]), "not in an inbox");
            assert_eq!(of(&[1, 2, 3], true), (3, shop()), "each only once");
            let thread = "SELECT thread_id FROM messages WHERE id = 2";
            let thread = tx.query_row(thread, [], |row| row.get(0))?;
            let subject = sorting::of_conversations(tx, &[thread], true)?;
            assert_eq!((subject.messages.len(), subject.senders), (2, shop()));
            Ok(())
        })
        .await;
}

#[tokio::test]
async fn older_messages_are_sorted_from_the_inbox_and_the_newest_on() {
    let fixture = fixture().await;
    fixture
        .write(|tx| {
            for (number, folder) in [(1, INBOX), (2, WORK), (3, INBOX), (4, INBOX), (5, INBOX)] {
                messages::save(tx, 1, folder, &message(number, "shop@store.example"))?;
                if number != 4 {
                    let body = NewBody {
                        blob_key: number.to_string(),
                        kind: (number == 5).then_some((Kind::Other, 2)),
                        ..NewBody::default()
                    };
                    bodies::save(tx, number.into(), &body, 0)?;
                }
            }
            assert_eq!(sorting::outdated(tx, 2)?, [3, 1, 2]);
            assert_eq!(sorting::outdated(tx, 3)?, [5, 3, 1, 2], "other rules");
            assert!(!sorting::is_complete(tx, 2)?);
            sorting::set_complete(tx, 2)?;
            assert!(sorting::is_complete(tx, 2)?);
            assert!(!sorting::is_complete(tx, 3)?);
            Ok(())
        })
        .await;
}
