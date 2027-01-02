//! Folders that are created, renamed and deleted before the server knows.

use std::collections::{BTreeMap, BTreeSet};

use fastrand::Rng;
use mail_store::{
    MemorySecretStore, Result, Store, Transaction,
    folder_changes::{self, Deletion, Fate, FolderChange, Moved, Place, Problem, Renamed, Target},
    folder_roles::{self, Assignment},
    folders::{self, FolderRole, NewFolder},
    messages::{self, NewMessage},
    moves,
    operations::{self, Change, Flag, Next},
};
use tempfile::TempDir;

const ACCOUNT: i64 = 1;
const MAX_PAUSE: i64 = 300;

struct Fixture {
    store: Store,
    _dir: TempDir,
}

fn new_folder(name: &str) -> NewFolder {
    let role = match name {
        "INBOX" => Some(FolderRole::Inbox),
        "Trash" => Some(FolderRole::Trash),
        _ => None,
    };
    NewFolder {
        remote_name: name.to_owned(),
        display_name: decode(name),
        role,
        delimiter: Some("/".to_owned()),
        selectable: true,
    }
}

/// Stands for modified UTF-7: levels look different on the server.
fn encode(name: &str) -> String {
    name.replace('é', "&e-")
}

fn decode(name: &str) -> String {
    name.replace("&e-", "é")
}

async fn fixture(names: &[&str]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let fixture = Fixture { store, _dir: dir };
    fixture
        .write(|tx| {
            tx.execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);",
            )?;
            Ok(())
        })
        .await;
    fixture.list(names).await;
    fixture
}

impl Fixture {
    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> T {
        self.store.write(work).await.unwrap()
    }

    /// The server lists these folders.
    async fn list(&self, names: &[&str]) -> Vec<Renamed> {
        self.list_moved(names, Vec::new()).await
    }

    /// The same, after somebody else has renamed some of them.
    async fn list_moved(&self, names: &[&str], moved: Vec<Moved>) -> Vec<Renamed> {
        let found: Vec<_> = names.iter().map(|name| new_folder(name)).collect();
        self.write(move |tx| folder_changes::listed(tx, ACCOUNT, &found, true, &moved, encode))
            .await
    }

    /// The names that the user sees.
    async fn shown(&self) -> Vec<String> {
        let shown = self.write(|tx| folder_changes::shown(tx, ACCOUNT)).await;
        let mut names: Vec<_> = shown.iter().map(|item| item.levels.join("/")).collect();
        names.sort();
        names
    }

    async fn id(&self, name: &str) -> i64 {
        let shown = self.write(|tx| folder_changes::shown(tx, ACCOUNT)).await;
        let found = shown.iter().find(|item| item.levels.join("/") == name);
        found.unwrap_or_else(|| panic!("no {name}")).folder.id
    }

    async fn create(&self, parent: Option<i64>, name: &str) -> std::result::Result<i64, Problem> {
        let name = name.to_owned();
        self.write(move |tx| folder_changes::create(tx, ACCOUNT, parent, &name, 0))
            .await
    }

    async fn rename(&self, folder: &str, name: &str) -> std::result::Result<i64, Problem> {
        let (id, name) = (self.id(folder).await, name.to_owned());
        self.write(move |tx| folder_changes::rename(tx, id, &name, 0))
            .await
    }

    /// Moves a folder into another one, or to the top.
    async fn relocate(&self, folder: &str, to: &str) -> std::result::Result<i64, Problem> {
        let id = self.id(folder).await;
        let to = match to {
            "" => None,
            to => Some(self.id(to).await),
        };
        self.write(move |tx| folder_changes::relocate(tx, id, to, 0))
            .await
    }

    async fn delete(&self, folder: &str) -> std::result::Result<i64, Problem> {
        let id = self.id(folder).await;
        self.write(move |tx| folder_changes::delete(tx, id, false, 0))
            .await
    }

    async fn next(&self) -> Next {
        self.write(|tx| operations::next(tx, ACCOUNT, 0, MAX_PAUSE))
            .await
    }

    /// Sends the next change of a folder, and returns it as a command.
    async fn send(&self) -> Option<String> {
        let Next::Folder {
            operation_id,
            change,
            folder,
            ..
        } = self.next().await
        else {
            return None;
        };
        assert!(
            self.write(move |tx| folder_changes::begin(tx, operation_id, 0))
                .await
                .is_some()
        );
        let id = folder.id;
        if matches!(change, FolderChange::Delete { .. }) {
            self.write(move |tx| folder_changes::deleted(tx, id)).await;
            return Some(format!("DELETE {}", folder.remote_name));
        }
        let is_new = matches!(change, FolderChange::Create { .. });
        let target = self
            .write(move |tx| {
                let target = folder_changes::target(tx, id, &change, encode)?.unwrap();
                folder_changes::named(tx, operation_id, id, &target)?;
                Ok(target.remote_name)
            })
            .await;
        Some(if is_new {
            format!("CREATE {target}")
        } else {
            format!("RENAME {} {target}", folder.remote_name)
        })
    }

    async fn send_all(&self) -> Vec<String> {
        let mut commands = Vec::new();
        while let Some(command) = self.send().await {
            commands.push(command);
        }
        assert!(matches!(self.next().await, Next::Nothing));
        commands
    }

    async fn waiting(&self) -> u32 {
        self.write(|tx| operations::count_waiting(tx, ACCOUNT))
            .await
    }

    /// Lets the server refuse the next change.
    async fn refuse(&self) {
        let Next::Folder { operation_id, .. } = self.next().await else {
            panic!("no change of a folder");
        };
        self.write(move |tx| {
            folder_changes::begin(tx, operation_id, 0)?;
            folder_changes::fail(tx, operation_id, "server_error")
        })
        .await;
    }

    async fn failures(&self) -> Vec<folder_changes::FolderFailure> {
        self.write(folder_changes::failures).await
    }

    async fn target(&self, folder: i64, change: &FolderChange) -> Option<Target> {
        let change = change.clone();
        self.write(move |tx| folder_changes::target(tx, folder, &change, encode))
            .await
    }

    /// The names of the folders where one can be moved, with an empty one for the top.
    async fn destinations(&self, folder: &str) -> Vec<String> {
        let id = self.id(folder).await;
        let ask = move |tx: &Transaction<'_>| folder_changes::destinations(tx, id);
        let Ok(found) = self.write(ask).await else {
            return Vec::new();
        };
        let shown = self.write(|tx| folder_changes::shown(tx, ACCOUNT)).await;
        let known = shown
            .iter()
            .filter(|s| found.folders.contains(&s.folder.id));
        let mut names: Vec<_> = known.map(|item| item.levels.join("/")).collect();
        names.extend(found.top.then(String::new));
        names.sort();
        names
    }

    /// Tries to move a folder to a random place. It works exactly where it is offered.
    async fn relocate_anywhere(&self, folder: &str, rng: &mut Rng) {
        // Two can have the same name while somebody else changes them.
        let id = self.id(folder).await;
        let shown = self.write(|tx| folder_changes::shown(tx, ACCOUNT)).await;
        let places = shown
            .iter()
            .map(|item| (Some(item.folder.id), &item.levels[..]));
        let places: Vec<_> = places.chain([(None, &[][..])]).collect();
        let &(to, levels) = rng.choice(&places).unwrap();
        let ask = move |tx: &Transaction<'_>| folder_changes::destinations(tx, id);
        let is_offered = self.write(ask).await.is_ok_and(|offered| match to {
            Some(to) => offered.folders.contains(&to),
            None => offered.top,
        });
        let result = self
            .write(move |tx| folder_changes::relocate(tx, id, to, 0))
            .await;
        let (_, above) = folder
            .rsplit_once('/')
            .map_or((folder, ""), |(a, b)| (b, a));
        if levels.join("/") == above {
            assert!(!is_offered, "{folder} is there already");
        } else {
            assert_eq!(result.is_ok(), is_offered, "{folder} to {levels:?}");
        }
    }
}

#[tokio::test]
async fn changes_are_visible_at_once_and_sent_in_order() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/Old", "Work/Old/2020"]).await;
    let work = fixture.id("Work").await;
    fixture.create(Some(work), " Café ").await.unwrap();
    fixture.rename("Work", "Büro").await.unwrap();
    fixture.rename("Büro/Old", "Older").await.unwrap();
    let cafe = fixture.id("Büro/Café").await;
    fixture.create(Some(cafe), "Menu").await.unwrap();
    fixture.create(None, "New").await.unwrap();
    let expected = [
        "Büro",
        "Büro/Café",
        "Büro/Café/Menu",
        "Büro/Older",
        "Büro/Older/2020",
        "INBOX",
        "New",
        "Trash",
    ];
    assert_eq!(fixture.shown().await, expected);
    assert_eq!(fixture.waiting().await, 5);

    // Listing the old names again does not disturb it.
    let old = ["INBOX", "Trash", "Work", "Work/Old", "Work/Old/2020"];
    assert_eq!(fixture.list(&old).await, []);
    assert_eq!(fixture.shown().await, expected);
    assert_eq!(
        fixture.send_all().await,
        [
            "CREATE Work/Caf&e-",
            "RENAME Work Büro",
            "RENAME Büro/Old Büro/Older",
            "CREATE Büro/Caf&e-/Menu",
            "CREATE New",
        ]
    );
    assert_eq!(fixture.shown().await, expected);
    let server = fixture.write(|tx| folders::list(tx, ACCOUNT)).await;
    assert!(
        server
            .iter()
            .all(|f| decode(&f.remote_name) == f.display_name)
    );
    assert_eq!(server.len(), expected.len());

    // The innermost first.
    fixture.delete("Büro").await.unwrap();
    assert_eq!(fixture.shown().await, ["INBOX", "New", "Trash"]);
    let commands = fixture.send_all().await;
    assert_eq!(commands.len(), 5);
    assert_eq!(commands[4], "DELETE Büro");
}

#[tokio::test]
async fn what_was_not_sent_yet_is_combined() {
    let fixture = fixture(&["INBOX", "Trash", "A", "B"]).await;
    // There and back again.
    fixture.rename("A", "X").await.unwrap();
    fixture.rename("X", "Y").await.unwrap();
    assert_eq!(fixture.waiting().await, 1);
    fixture.rename("Y", "A").await.unwrap();
    assert_eq!(fixture.waiting().await, 0);

    // A new folder gets its last name, and one that is deleted again never existed.
    fixture.create(None, "New").await.unwrap();
    let id = fixture.id("New").await;
    fixture.create(Some(id), "Inner").await.unwrap();
    fixture.rename("New", "Newer").await.unwrap();
    assert_eq!(
        fixture.shown().await,
        ["A", "B", "INBOX", "Newer", "Newer/Inner", "Trash"]
    );
    fixture.delete("Newer").await.unwrap();
    assert_eq!(fixture.waiting().await, 0);
    assert_eq!(fixture.shown().await, ["A", "B", "INBOX", "Trash"]);

    // Swapping names needs all steps.
    fixture.rename("A", "X").await.unwrap();
    fixture.rename("B", "A").await.unwrap();
    fixture.rename("X", "B").await.unwrap();
    assert_eq!(fixture.shown().await, ["A", "B", "INBOX", "Trash"]);
    assert_eq!(
        fixture.send_all().await,
        ["RENAME A X", "RENAME B A", "RENAME X B"]
    );
}

#[tokio::test]
async fn names_become_free_at_once() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A"]).await;
    fixture.rename("Work", "Old").await.unwrap();
    fixture.create(None, "Work").await.unwrap();
    fixture.delete("Old").await.unwrap();
    fixture.rename("Work", "Old").await.unwrap();
    assert_eq!(fixture.shown().await, ["INBOX", "Old", "Trash"]);
    let expected = [
        "RENAME Work Old",
        "CREATE Work",
        "DELETE Old/A",
        "DELETE Old",
        "RENAME Work Old",
    ];
    assert_eq!(fixture.send_all().await, expected);

    fixture.delete("Old").await.unwrap();
    fixture.create(None, "Old").await.unwrap();
    // The server still lists the one that is about to be deleted.
    fixture.list(&["INBOX", "Trash", "Old"]).await;
    assert_eq!(fixture.waiting().await, 2);
    assert_eq!(fixture.send_all().await, ["DELETE Old", "CREATE Old"]);
    assert_eq!(fixture.shown().await, ["INBOX", "Old", "Trash"]);
}

#[tokio::test]
async fn impossible_changes_are_refused() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Mail/Archive", "Mail"]).await;
    fixture
        .write(|tx| {
            let update = "UPDATE folders SET role = 'archive' WHERE remote_name = 'Mail/Archive'";
            Ok(tx.execute(update, [])?)
        })
        .await;
    for name in ["", "  ", "a/b", "a\nb", "a*", "50%"] {
        let error = fixture.create(None, name).await.unwrap_err();
        assert_eq!(error, Problem::InvalidName, "{name:?}");
        let error = fixture.rename("Work", name).await.unwrap_err();
        assert_eq!(error, Problem::InvalidName, "{name:?}");
    }
    for name in ["Work", "Mail", "inbox"] {
        assert_eq!(fixture.create(None, name).await, Err(Problem::Exists));
    }
    assert_eq!(fixture.rename("Work", "Mail").await, Err(Problem::Exists));
    // They are used, or contain one that is.
    for name in ["INBOX", "Trash", "Mail", "Mail/Archive"] {
        assert_eq!(fixture.rename(name, "X").await, Err(Problem::Protected));
        assert_eq!(fixture.delete(name).await, Err(Problem::Protected));
    }
    assert_eq!(fixture.create(Some(99), "X").await, Err(Problem::NotFound));
    assert_eq!(fixture.waiting().await, 0);
    // The case can change.
    fixture.rename("Work", "WORK").await.unwrap();
}

#[tokio::test]
async fn new_folders_are_in_the_inbox_if_all_others_are() {
    let fixture = fixture(&["INBOX", "INBOX/Trash", "INBOX/Work"]).await;
    fixture.create(None, "New").await.unwrap();
    assert_eq!(fixture.send_all().await, ["CREATE INBOX/New"]);
}

#[tokio::test]
async fn deleting_for_good_needs_a_confirmation() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A"]).await;
    let id = fixture.id("Work").await;
    let ask = move |tx: &Transaction<'_>| folder_changes::deletion(tx, id);
    let deletion = |fate| {
        Ok(Deletion {
            subfolders: 1,
            fate,
        })
    };
    assert_eq!(fixture.write(ask).await, deletion(Fate::Trash));
    fixture.list(&["INBOX", "Work", "Work/A"]).await;
    assert_eq!(fixture.write(ask).await, deletion(Fate::Gone));
    assert_eq!(fixture.delete("Work").await, Err(Problem::NotConfirmed));
    assert_eq!(fixture.waiting().await, 0);
    fixture
        .write(move |tx| folder_changes::delete(tx, id, true, 0))
        .await
        .unwrap();
    assert_eq!(fixture.waiting().await, 2);
}

#[tokio::test]
async fn changes_without_an_answer_are_recognized() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A"]).await;
    let old = fixture.id("Work/A").await;
    let new = fixture.create(None, "New").await.unwrap();
    fixture.rename("Work", "Büro").await.unwrap();
    // Another change waits for the same folder.
    fixture.rename("Büro/A", "B").await.unwrap();
    let renamed = fixture
        .list(&["INBOX", "Trash", "New", "Büro", "Büro/A"])
        .await;
    let expected = [
        (None, "New"),
        (Some("Work"), "Büro"),
        (Some("Work/A"), "Büro/A"),
    ];
    let expected = expected.map(|(from, to)| Renamed {
        from: from.map(str::to_owned),
        to: to.to_owned(),
    });
    assert_eq!(renamed, expected);
    assert_eq!(fixture.id("New").await, new, "the same folder");
    assert_eq!(fixture.id("Büro/B").await, old);
    assert_eq!(fixture.send_all().await, ["RENAME Büro/A Büro/B"]);

    // Somebody else deletes the folder.
    fixture.rename("New", "Newer").await.unwrap();
    fixture.list(&["INBOX", "Trash", "Büro", "Büro/B"]).await;
    assert_eq!(fixture.waiting().await, 0);
    assert!(fixture.failures().await.is_empty());
}

#[tokio::test]
async fn refused_changes_are_undone_and_can_be_repeated() {
    let names = ["INBOX", "Trash", "Work"];
    let fixture = fixture(&names).await;
    let id = fixture.create(None, "New").await.unwrap();
    fixture.create(Some(id), "Inner").await.unwrap();
    fixture.refuse().await;
    assert_eq!(fixture.shown().await, names);
    assert_eq!(
        fixture.waiting().await,
        0,
        "nothing is left of the inner one"
    );

    fixture.rename("Work", "Büro").await.unwrap();
    fixture.refuse().await;
    assert_eq!(fixture.shown().await, names);
    fixture.delete("Work").await.unwrap();
    fixture.refuse().await;
    assert_eq!(fixture.shown().await, names);

    let failures = fixture.failures().await;
    let changes: Vec<_> = failures
        .iter()
        .map(|f| (f.change.clone(), f.name.as_str(), f.error.as_deref()))
        .collect();
    let error = Some("server_error");
    let create = FolderChange::Create {
        parent: None,
        name: "New".to_owned(),
    };
    let rename = FolderChange::Rename {
        place: Place::Same,
        name: Some("Büro".to_owned()),
    };
    let delete = FolderChange::Delete { for_good: false };
    assert_eq!(
        changes,
        [
            (create, "New", error),
            (rename, "Work", error),
            (delete, "Work", error)
        ]
    );
    assert!(fixture.write(operations::failures).await.is_empty());

    for failure in &failures[..2] {
        let id = failure.id;
        let account = fixture
            .write(move |tx| folder_changes::retry(tx, id, 0))
            .await;
        assert_eq!(account, Some(Ok(ACCOUNT)));
    }
    assert_eq!(fixture.send_all().await, ["CREATE New", "RENAME Work Büro"]);
    let left = fixture.failures().await;
    assert_eq!((left.len(), left[0].name.as_str()), (1, "Büro"));

    // Trying something that has become impossible keeps the failure.
    fixture.create(None, "Other").await.unwrap();
    fixture.refuse().await;
    fixture.create(None, "Other").await.unwrap();
    assert_eq!(
        fixture.failures().await.len(),
        1,
        "replaced by the new attempt"
    );
    let dismissed = left[0].id;
    fixture
        .write(move |tx| operations::dismiss(tx, dismissed))
        .await;
    assert!(fixture.failures().await.is_empty());
}

impl Fixture {
    async fn message(&self, folder: i64, number: u32) -> i64 {
        self.write(move |tx| {
            folders::open(tx, folder, 1)?;
            let message = NewMessage {
                uid: number,
                message_id_header: Some(format!("{number}@example.com")),
                ..NewMessage::default()
            };
            messages::save(tx, ACCOUNT, folder, &message)?;
            Ok(tx.query_row("SELECT max(id) FROM messages", [], |row| row.get(0))?)
        })
        .await
    }

    async fn move_to(&self, message: i64, to: i64) -> moves::Outcome {
        self.write(move |tx| moves::move_to(tx, &[message], &[], to, 0))
            .await
    }

    async fn begin_messages(&self) -> operations::Batch {
        let Next::Now {
            operation_id,
            folder,
            ..
        } = self.next().await
        else {
            panic!("no change of messages");
        };
        let begin =
            move |tx: &Transaction<'_>| operations::begin(tx, operation_id, folder.id, 9, 0);
        self.write(begin).await.unwrap()
    }
}

#[tokio::test]
async fn messages_can_be_moved_to_folders_that_are_new() {
    let fixture = fixture(&["INBOX", "Trash"]).await;
    let inbox = fixture.id("INBOX").await;
    let message = fixture.message(inbox, 1).await;
    let new = fixture.create(None, "New").await.unwrap();
    assert_eq!(fixture.move_to(message, new).await.impossible, 0);
    fixture.rename("New", "Newer").await.unwrap();
    assert_eq!(fixture.send().await.unwrap(), "CREATE Newer");
    let batch = fixture.begin_messages().await;
    let change = Change::Move {
        from: inbox,
        to: new,
    };
    assert_eq!(batch.change, change);
    fixture
        .write(move |tx| moves::complete(tx, &batch, &[(1, 7)]))
        .await;

    // It was used, so the server has to know both.
    let other = fixture.message(inbox, 2).await;
    let unused = fixture.create(None, "Used").await.unwrap();
    fixture.move_to(other, unused).await;
    fixture.delete("Used").await.unwrap();
    assert_eq!(fixture.send().await.unwrap(), "CREATE Used");
    let batch = fixture.begin_messages().await;
    fixture
        .write(move |tx| moves::complete(tx, &batch, &[(2, 1)]))
        .await;
    assert_eq!(fixture.send_all().await, ["DELETE Used"]);
}

/// The server needs the outer folder for the inner one, which was used, although both are deleted
/// again. Otherwise, the changes of the inner one would wait forever.
#[tokio::test]
async fn new_folder_is_created_if_the_one_in_it_was_used() {
    let fixture = fixture(&["INBOX", "Trash"]).await;
    let inbox = fixture.id("INBOX").await;
    let message = fixture.message(inbox, 1).await;
    let outer = fixture.create(None, "New").await.unwrap();
    let inner = fixture.create(Some(outer), "Inner").await.unwrap();
    fixture.move_to(message, inner).await;
    fixture.delete("New").await.unwrap();
    assert_eq!(fixture.shown().await, ["INBOX", "Trash"]);
    assert_eq!(fixture.send().await.as_deref(), Some("CREATE New"));
    assert_eq!(fixture.send().await.as_deref(), Some("CREATE New/Inner"));
    let batch = fixture.begin_messages().await;
    fixture
        .write(move |tx| moves::complete(tx, &batch, &[(1, 1)]))
        .await;
    assert_eq!(fixture.send_all().await, ["DELETE New/Inner", "DELETE New"]);
    assert_eq!(fixture.waiting().await, 0);
}

#[tokio::test]
async fn messages_return_if_the_folder_is_refused() {
    let fixture = fixture(&["INBOX", "Trash"]).await;
    let inbox = fixture.id("INBOX").await;
    let message = fixture.message(inbox, 1).await;
    let new = fixture.create(None, "New").await.unwrap();
    fixture.move_to(message, new).await;
    fixture.refuse().await;
    let batch = fixture.begin_messages().await;
    let destination = fixture.write(move |tx| moves::destination(tx, new)).await;
    assert!(destination.is_none());
    let distrusted = fixture
        .write(move |tx| operations::fail(tx, &batch, "folder_unavailable"))
        .await;
    assert_eq!(distrusted[0].id, inbox);
    fixture.message(inbox, 1).await;
    let count = "SELECT count(*) FROM placements WHERE folder_id = ?1 AND uid = 1";
    let count: u32 = fixture
        .write(move |tx| Ok(tx.query_row(count, [inbox], |row| row.get(0))?))
        .await;
    assert_eq!(count, 1);
}

/// Moves that wait for sync must not be overtaken by deleting their folder.
#[tokio::test]
async fn folder_is_deleted_after_its_messages_were_moved_out() {
    let fixture = fixture(&["INBOX", "Trash", "Work"]).await;
    let (inbox, work) = (fixture.id("INBOX").await, fixture.id("Work").await);
    let message = fixture.message(work, 1).await;
    fixture.move_to(message, inbox).await;
    // The server has given the folder new UIDs, so the message has to be found again.
    fixture.write(move |tx| folders::open(tx, work, 2)).await;
    fixture.delete("Work").await.unwrap();
    assert!(matches!(fixture.next().await, Next::Nothing));
    fixture
        .write(move |tx| {
            let message = NewMessage {
                uid: 5,
                message_id_header: Some("1@example.com".to_owned()),
                ..NewMessage::default()
            };
            messages::save(tx, ACCOUNT, work, &message)
        })
        .await;
    let batch = fixture.begin_messages().await;
    assert_eq!(batch.messages, [(message, 5)]);
    fixture
        .write(move |tx| moves::complete(tx, &batch, &[(5, 9)]))
        .await;
    assert_eq!(fixture.send_all().await, ["DELETE Work"]);
}

#[tokio::test]
async fn messages_in_a_deleted_folder_are_left_alone() {
    let fixture = fixture(&["INBOX", "Trash", "Work"]).await;
    let (inbox, work) = (fixture.id("INBOX").await, fixture.id("Work").await);
    let (inner, outer) = (
        fixture.message(work, 1).await,
        fixture.message(inbox, 2).await,
    );
    fixture.delete("Work").await.unwrap();
    assert_eq!(fixture.move_to(inner, inbox).await.impossible, 1);
    assert_eq!(fixture.move_to(outer, work).await.impossible, 1);
    // It can still be marked, wherever it is afterwards.
    let mark = |tx: &Transaction<'_>| operations::set_flag(tx, &[1], Flag::Seen, true, 0);
    fixture.write(mark).await;
    assert_eq!(fixture.send().await.unwrap(), "DELETE Work");
    assert_eq!(fixture.waiting().await, 1);
}

#[tokio::test]
async fn changes_of_folders_are_reported() {
    let fixture = fixture(&["INBOX", "Trash", "Work"]).await;
    let subscription = fixture.store.subscribe();
    let work = fixture.id("Work").await;
    let only = BTreeSet::from([work]);
    fixture.rename("Work", "A").await.unwrap();
    assert_eq!(subscription.next().await.folders, only);
    fixture.rename("A", "B").await.unwrap();
    assert_eq!(subscription.next().await.folders, only);
    fixture.refuse().await;
    let changes = subscription.next().await;
    assert_eq!(changes.folders, only);
    assert_eq!(changes.accounts, BTreeSet::from([ACCOUNT]));
}

/// A server that only knows names. Every folder has a number, to tell folders with the same name
/// apart.
#[derive(Default)]
struct Server {
    folders: BTreeMap<String, u32>,
    created: u32,
}

impl Server {
    fn inside(&self, name: &str) -> Vec<String> {
        let inner = format!("{name}/");
        let names = self.folders.keys();
        names
            .filter(|other| *other == name || other.starts_with(&inner))
            .cloned()
            .collect()
    }

    /// Returns whether it is accepted.
    fn create(&mut self, name: &str) -> bool {
        assert!(!name.contains('\n'), "{name:?}");
        if self.folders.contains_key(name) {
            return false;
        }
        self.created += 1;
        self.folders.insert(name.to_owned(), self.created);
        true
    }

    fn rename(&mut self, from: &str, to: &str) -> bool {
        assert!(!from.contains('\n') && !to.contains('\n'));
        if self.folders.contains_key(to) || !self.folders.contains_key(from) {
            return false;
        }
        for name in self.inside(from) {
            let folder = self.folders.remove(&name).unwrap();
            let new = format!("{to}{}", &name[from.len()..]);
            self.folders.insert(new, folder);
        }
        true
    }
}

/// Whatever the user does, and whenever answers are lost, the server ends up with what the user
/// sees.
#[tokio::test]
async fn random_changes_arrive() {
    for seed in 0..20 {
        let mut rng = Rng::with_seed(seed);
        let mut server = Server::default();
        for name in ["INBOX", "Trash", "a", "a/b", "a/b/c", "b", "c", "c/a"] {
            server.create(name);
        }
        let names: Vec<_> = server.folders.keys().cloned().collect();
        let fixture = fixture(&names.iter().map(String::as_str).collect::<Vec<_>>()).await;
        let list = |tx: &Transaction<'_>| folders::list(tx, ACCOUNT);
        let numbers: BTreeMap<_, _> = fixture
            .write(list)
            .await
            .iter()
            .map(|folder| (folder.id, server.folders[&folder.remote_name]))
            .collect();
        for _ in 0..60 {
            let shown = fixture.shown().await;
            let folder = rng.choice(&shown).unwrap().clone();
            let name = ["a", "b", "c", "d", "é"][rng.usize(..5)];
            match rng.u8(..12) {
                0 | 1 => {
                    let parent = match rng.bool() {
                        true => Some(fixture.id(&folder).await),
                        false => None,
                    };
                    let _ = fixture.create(parent, name).await;
                }
                2..=4 => drop(fixture.rename(&folder, name).await),
                9..=11 => fixture.relocate_anywhere(&folder, &mut rng).await,
                5 if rng.bool() => drop(fixture.delete(&folder).await),
                6 => server.list(&fixture).await,
                _ => server.answer(&fixture, &mut rng, true).await,
            }
            assert!(fixture.failures().await.is_empty(), "seed {seed}");
        }
        let expected = fixture.shown().await;
        for _ in 0..500 {
            if fixture.waiting().await == 0 {
                break;
            }
            server.answer(&fixture, &mut rng, false).await;
        }
        let mut names: Vec<_> = server.folders.keys().map(|name| decode(name)).collect();
        names.sort();
        assert_eq!(names, expected, "seed {seed}");
        server.list(&fixture).await;
        assert_eq!(fixture.shown().await, expected, "seed {seed}");
        assert_eq!(fixture.waiting().await, 0, "seed {seed}");
        for folder in fixture.write(list).await {
            let number = server.folders[&folder.remote_name];
            assert_eq!(*numbers.get(&folder.id).unwrap_or(&number), number);
        }
    }
}

impl Server {
    async fn list(&self, fixture: &Fixture) {
        let names: Vec<_> = self.folders.keys().map(String::as_str).collect();
        fixture.list(&names).await;
    }

    /// Does what the engine asks for, and may lose the answer.
    async fn answer(&mut self, fixture: &Fixture, rng: &mut Rng, may_fail: bool) {
        let Next::Folder {
            operation_id,
            change,
            folder,
            ..
        } = fixture.next().await
        else {
            return;
        };
        fixture
            .write(move |tx| folder_changes::begin(tx, operation_id, 0))
            .await;
        if may_fail && rng.u8(..4) == 0 {
            return; // Lost before it arrived.
        }
        let (id, from) = (folder.id, folder.remote_name.clone());
        let named = fixture.target(id, &change).await;
        let is_deleted = matches!(change, FolderChange::Delete { .. });
        assert_eq!(named.is_none(), is_deleted, "{change:?} {from}");
        let is_accepted = match (&change, &named) {
            (FolderChange::Create { .. }, Some(to)) => self.create(&to.remote_name),
            (_, Some(to)) => to.remote_name == from || self.rename(&from, &to.remote_name),
            (_, None) => self.folders.remove(&from).is_some(),
        };
        if may_fail && rng.u8(..4) == 0 {
            return; // Lost on the way back.
        }
        if !is_accepted {
            // It must be because the answer was lost before.
            self.list(fixture).await;
            let is_waiting = fixture
                .write(move |tx| folder_changes::is_waiting(tx, operation_id))
                .await;
            assert!(!is_waiting, "{change:?} {from}");
            return;
        }
        match named {
            Some(target) => {
                let named = move |tx: &Transaction<'_>| {
                    folder_changes::named(tx, operation_id, id, &target)
                };
                fixture.write(named).await;
            }
            None => {
                fixture
                    .write(move |tx| folder_changes::deleted(tx, id))
                    .await;
            }
        }
    }
}

fn moved(folder_id: i64, name: &str) -> Moved {
    Moved {
        folder_id,
        remote_name: name.to_owned(),
        display_name: decode(name),
    }
}

/// Somebody else renames a folder that the user is changing as well.
#[tokio::test]
async fn changes_follow_a_folder_that_somebody_else_has_renamed() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A", "Work/A/B", "Other"]).await;
    let (work, inner) = (fixture.id("Work").await, fixture.id("Work/A/B").await);
    let new = fixture.create(Some(work), "New").await.unwrap();
    fixture.create(Some(new), "Newer").await.unwrap();
    fixture.rename("Work/A", "C").await.unwrap();
    fixture.delete("Work/C/B").await.unwrap();

    // It is in another folder, and there is a new one with the old name.
    let names = [
        "INBOX",
        "Trash",
        "Other",
        "Other/&e-",
        "Other/&e-/A",
        "Other/&e-/A/B",
        "Work",
    ];
    let renamed = fixture
        .list_moved(&names, vec![moved(work, "Other/&e-")])
        .await;
    assert_eq!(renamed, [], "others take care of what they do");
    assert_eq!(fixture.id("Other/é").await, work);
    let expected = [
        "INBOX",
        "Other",
        "Other/é",
        "Other/é/C",
        "Other/é/New",
        "Other/é/New/Newer",
        "Trash",
        "Work",
    ];
    assert_eq!(fixture.shown().await, expected);
    let all = fixture.write(|tx| folder_changes::names(tx, ACCOUNT)).await;
    assert_eq!(all[&inner], "Other/&e-/A/B");
    assert_eq!(
        fixture.send_all().await,
        [
            "CREATE Other/&e-/New",
            "CREATE Other/&e-/New/Newer",
            "RENAME Other/&e-/A Other/&e-/C",
            "DELETE Other/&e-/C/B",
        ]
    );
    assert_eq!(fixture.shown().await, expected);
}

/// The user's name is the last one, also if it is not clear who came first.
#[tokio::test]
async fn both_can_rename_a_folder() {
    let fixture = fixture(&["INBOX", "Trash", "Work"]).await;
    let work = fixture.id("Work").await;
    fixture.rename("Work", "Mine").await.unwrap();
    let names = ["INBOX", "Theirs", "Trash"];
    fixture
        .list_moved(&names, vec![moved(work, "Theirs")])
        .await;
    assert_eq!(fixture.shown().await, ["INBOX", "Mine", "Trash"]);
    assert_eq!(fixture.send_all().await, ["RENAME Theirs Mine"]);

    // Only the answer was lost. Then the subscription still has to follow.
    fixture.rename("Mine", "Last").await.unwrap();
    let names = ["INBOX", "Last", "Trash"];
    let renamed = fixture.list_moved(&names, vec![moved(work, "Last")]).await;
    assert_eq!((renamed.len(), renamed[0].to.as_str()), (1, "Last"));
    assert_eq!(fixture.waiting().await, 0);

    // Somebody else gives another folder the name of one that is new here. They are not the same.
    let new = fixture.create(None, "New").await.unwrap();
    let names = ["INBOX", "New", "Trash"];
    fixture.list_moved(&names, vec![moved(work, "New")]).await;
    assert_eq!(fixture.waiting().await, 1);
    let all = fixture.write(|tx| folder_changes::names(tx, ACCOUNT)).await;
    assert_eq!(all[&work], "New");
    assert_ne!(all[&new], "New");
}

/// Folders that only contain others cannot be compared, but what is in them can.
#[tokio::test]
async fn folder_is_recognized_by_what_is_in_it() {
    let fixture = fixture(&["INBOX", "Trash", "A", "A/B", "A/B/C", "A/D"]).await;
    let (a, b, c) = (
        fixture.id("A").await,
        fixture.id("A/B").await,
        fixture.id("A/B/C").await,
    );
    fixture.create(Some(a), "New").await.unwrap();
    let names = ["INBOX", "Trash", "X", "X/B", "X/B/C", "X/D"];
    fixture.list_moved(&names, vec![moved(c, "X/B/C")]).await;
    assert_eq!((fixture.id("X").await, fixture.id("X/B").await), (a, b));
    assert_eq!(fixture.send_all().await, ["CREATE X/New"]);

    // Here, only the inner one was moved.
    let names = ["INBOX", "Trash", "X", "X/B", "X/D", "X/New", "Y", "Y/C"];
    fixture.list_moved(&names, vec![moved(c, "Y/C")]).await;
    assert_eq!((fixture.id("X").await, fixture.id("X/B").await), (a, b));
    assert_eq!(fixture.id("Y/C").await, c);
}

/// Like the test above, while somebody else renames folders and moves them into others.
#[tokio::test]
async fn random_changes_follow_renamed_folders() {
    for seed in 0..20 {
        let mut rng = Rng::with_seed(seed);
        let mut server = Server::default();
        for name in ["INBOX", "Trash", "a", "a/b", "a/b/c", "b", "c", "c/a"] {
            server.create(name);
        }
        let names: Vec<_> = server.folders.keys().cloned().collect();
        let fixture = fixture(&names.iter().map(String::as_str).collect::<Vec<_>>()).await;
        let list = |tx: &Transaction<'_>| folders::list(tx, ACCOUNT);
        let mut numbers: BTreeMap<_, _> = fixture
            .write(list)
            .await
            .iter()
            .map(|folder| (folder.id, server.folders[&folder.remote_name]))
            .collect();
        for step in 0..60 {
            let shown = fixture.shown().await;
            let folder = rng.choice(&shown).unwrap().clone();
            let name = ["a", "b", "c", "d", "é"][rng.usize(..5)];
            match rng.u8(..11) {
                0 | 1 => {
                    let parent = match rng.bool() {
                        true => Some(fixture.id(&folder).await),
                        false => None,
                    };
                    let _ = fixture.create(parent, name).await;
                }
                9 | 10 => fixture.relocate_anywhere(&folder, &mut rng).await,
                2 | 3 => drop(fixture.rename(&folder, name).await),
                4 if rng.bool() => drop(fixture.delete(&folder).await),
                5 | 6 => {
                    let names: Vec<_> = server.folders.keys().cloned().collect();
                    let from = rng.choice(&names).unwrap();
                    let above = rng.choice(&names).unwrap();
                    let is_inside = above == from || above.starts_with(&format!("{from}/"));
                    if !matches!(&**from, "INBOX" | "Trash") {
                        let to = match rng.bool() || is_inside {
                            true => format!("x{step}"),
                            false => format!("{above}/x{step}"),
                        };
                        assert!(server.rename(from, &to));
                    }
                }
                _ => server.answer_after_list(&fixture, &mut numbers).await,
            }
        }
        for _ in 0..500 {
            if fixture.waiting().await == 0 {
                break;
            }
            server.answer_after_list(&fixture, &mut numbers).await;
        }
        assert_eq!(fixture.waiting().await, 0, "seed {seed}");
        server.list_all(&fixture, &numbers).await;
        let mut names: Vec<_> = server.folders.keys().map(|name| decode(name)).collect();
        names.sort();
        assert_eq!(fixture.shown().await, names, "seed {seed}");
        for folder in fixture.write(list).await {
            let number = server.folders[&folder.remote_name];
            assert_eq!(numbers[&folder.id], number, "seed {seed}");
        }
        // Only a few changes meet a folder that has the name already.
        let conflicts = fixture.failures().await.len();
        assert!(conflicts <= 6, "{conflicts} conflicts with seed {seed}");
    }
}

impl Server {
    /// Lists the folders, and tells which have another name than before.
    async fn list_all(&self, fixture: &Fixture, numbers: &BTreeMap<i64, u32>) {
        let known = fixture.write(|tx| folders::list(tx, ACCOUNT)).await;
        let mut changed = Vec::new();
        for folder in known {
            let number = numbers[&folder.id];
            let name = self.folders.iter().find(|(_, other)| **other == number);
            if let Some((name, _)) = name.filter(|(name, _)| **name != folder.remote_name) {
                changed.push(moved(folder.id, name));
            }
        }
        let names: Vec<_> = self.folders.keys().map(String::as_str).collect();
        fixture.list_moved(&names, changed).await;
    }

    async fn answer_after_list(&mut self, fixture: &Fixture, numbers: &mut BTreeMap<i64, u32>) {
        self.list_all(fixture, numbers).await;
        let Next::Folder {
            operation_id,
            change,
            folder,
            ..
        } = fixture.next().await
        else {
            return;
        };
        let (id, from) = (folder.id, folder.remote_name.clone());
        if matches!(change, FolderChange::Delete { .. }) {
            assert!(self.folders.remove(&from).is_some());
            return fixture
                .write(move |tx| folder_changes::deleted(tx, id))
                .await;
        }
        let is_new = matches!(change, FolderChange::Create { .. });
        let named = fixture.target(id, &change).await;
        // The place is gone or in the folder itself, or it has one with the same name.
        let is_possible = |name: &String| *name == from || !self.folders.contains_key(name);
        let Some(named) = named.filter(|named| is_possible(&named.remote_name)) else {
            let fail = move |tx: &Transaction<'_>| folder_changes::fail(tx, operation_id, "x");
            fixture.write(fail).await;
            return;
        };
        let target = named.remote_name.clone();
        if is_new {
            assert!(self.create(&target));
            numbers.insert(id, self.created);
        } else {
            assert!(target == from || self.rename(&from, &target), "{from}");
        }
        fixture
            .write(move |tx| folder_changes::named(tx, operation_id, id, &named))
            .await;
    }
}

impl Fixture {
    async fn choose(
        &self,
        role: FolderRole,
        folder: Option<i64>,
    ) -> std::result::Result<(), Problem> {
        self.write(move |tx| folder_roles::choose(tx, ACCOUNT, role, folder))
            .await
    }

    /// The name of the folder that is used for something.
    async fn used(&self, role: FolderRole) -> Option<String> {
        let shown = self.write(|tx| folder_changes::shown(tx, ACCOUNT)).await;
        let mut used = shown.iter().filter(|item| item.folder.role == Some(role));
        let name = used.next().map(|item| item.levels.join("/"));
        assert!(used.next().is_none(), "{role:?} is there twice");
        name
    }

    async fn assignment(&self, role: FolderRole) -> Assignment {
        let all = self.write(|tx| folder_roles::assignments(tx, ACCOUNT));
        all.await.into_iter().find(|a| a.role == role).unwrap()
    }
}

#[tokio::test]
async fn chosen_folder_is_used_until_it_is_gone() {
    let names = ["INBOX", "Trash", "Old", "Paper"];
    let fixture = fixture(&names).await;
    let (trash, old) = (fixture.id("Trash").await, fixture.id("Old").await);
    let paper = fixture.id("Paper").await;
    fixture
        .choose(FolderRole::Archive, Some(old))
        .await
        .unwrap();
    fixture
        .choose(FolderRole::Trash, Some(paper))
        .await
        .unwrap();
    let assignment = Assignment {
        role: FolderRole::Trash,
        chosen: Some(paper),
        found: Some(trash),
    };
    assert_eq!(fixture.assignment(FolderRole::Trash).await, assignment);
    // They are protected, and the other one is an ordinary folder.
    assert_eq!(fixture.rename("Old", "X").await, Err(Problem::Protected));
    assert_eq!(fixture.delete("Paper").await, Err(Problem::Protected));
    fixture.rename("Trash", "Rubbish").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME Trash Rubbish"]);

    // The choice stays with the folder, whatever it is called.
    let names = ["INBOX", "Trash", "Attic", "Paper"];
    fixture.list_moved(&names, vec![moved(old, "Attic")]).await;
    let archive = fixture.used(FolderRole::Archive).await;
    assert_eq!(archive.as_deref(), Some("Attic"));
    let used = fixture.used(FolderRole::Trash).await;
    assert_eq!(
        used.as_deref(),
        Some("Paper"),
        "although there is a new trash"
    );

    // Somebody else deletes them.
    fixture.list(&["INBOX", "Trash"]).await;
    assert_eq!(fixture.used(FolderRole::Archive).await, None);
    let used = fixture.used(FolderRole::Trash).await;
    assert_eq!(used.as_deref(), Some("Trash"));
    assert_eq!(fixture.assignment(FolderRole::Trash).await.chosen, None);
}

#[tokio::test]
async fn choice_can_change_and_be_taken_back() {
    let fixture = fixture(&["INBOX", "Trash", "A", "B"]).await;
    let (a, b) = (fixture.id("A").await, fixture.id("B").await);
    for (folder, expected) in [
        (Some(a), Some("A")),
        (Some(b), Some("B")),
        (Some(b), Some("B")),
        (None, None),
    ] {
        fixture.choose(FolderRole::Archive, folder).await.unwrap();
        let used = fixture.used(FolderRole::Archive).await;
        assert_eq!(used.as_deref(), expected);
    }
    // The found one can also be fixed, so that it stays if the server changes its mind.
    let trash = fixture.id("Trash").await;
    fixture
        .choose(FolderRole::Trash, Some(trash))
        .await
        .unwrap();
    assert_eq!(
        fixture.used(FolderRole::Trash).await.as_deref(),
        Some("Trash")
    );
}

/// It can be chosen as soon as it was created. If that fails, so does the choice.
#[tokio::test]
async fn new_folder_can_be_chosen() {
    let fixture = fixture(&["INBOX", "Trash"]).await;
    let new = fixture.create(None, "New").await.unwrap();
    fixture.choose(FolderRole::Trash, Some(new)).await.unwrap();
    assert_eq!(
        fixture.used(FolderRole::Trash).await.as_deref(),
        Some("New")
    );
    fixture.refuse().await;
    assert_eq!(
        fixture.used(FolderRole::Trash).await.as_deref(),
        Some("Trash")
    );

    let new = fixture.create(None, "New").await.unwrap();
    fixture
        .choose(FolderRole::Archive, Some(new))
        .await
        .unwrap();
    assert_eq!(fixture.send_all().await, ["CREATE New"]);
    fixture.list(&["INBOX", "New", "Trash"]).await;
    assert_eq!(
        fixture.used(FolderRole::Archive).await.as_deref(),
        Some("New")
    );
}

#[tokio::test]
async fn impossible_choices_are_refused() {
    let fixture = fixture(&["INBOX", "Trash", "A", "B"]).await;
    let (inbox, trash) = (fixture.id("INBOX").await, fixture.id("Trash").await);
    let (a, b) = (fixture.id("A").await, fixture.id("B").await);
    fixture.delete("B").await.unwrap();
    for (role, folder, problem) in [
        (FolderRole::Trash, inbox, Problem::Protected),
        // Deleting would be for good then.
        (FolderRole::Archive, trash, Problem::Protected),
        (FolderRole::Inbox, a, Problem::Protected),
        (FolderRole::All, a, Problem::Protected),
        (FolderRole::Archive, b, Problem::NotFound),
        (FolderRole::Archive, 99, Problem::NotFound),
    ] {
        assert_eq!(fixture.choose(role, Some(folder)).await, Err(problem));
    }
    assert_eq!(
        fixture.used(FolderRole::Trash).await.as_deref(),
        Some("Trash")
    );
    fixture
        .write(|tx| {
            Ok(tx.execute(
                "UPDATE folders SET selectable = 0 WHERE remote_name = 'A'",
                [],
            )?)
        })
        .await;
    let choose = fixture.choose(FolderRole::Archive, Some(a));
    assert_eq!(choose.await, Err(Problem::Protected));

    fixture
        .write(|tx| Ok(tx.execute("UPDATE accounts SET provider = 'gmail'", [])?))
        .await;
    let all = |tx: &Transaction<'_>| folder_roles::assignments(tx, ACCOUNT);
    assert!(fixture.write(all).await.is_empty());
    let choose = fixture.choose(FolderRole::Archive, None);
    assert_eq!(choose.await, Err(Problem::Protected));
}

#[tokio::test]
async fn folders_move_with_everything_in_them() {
    let names = ["INBOX", "Trash", "é", "é/b.c", "é/b.c/d", "Work", "Work/A"];
    let fixture = fixture(&names.map(encode).each_ref().map(String::as_str)).await;
    let (outer, inner) = (fixture.id("é").await, fixture.id("é/b.c/d").await);
    let message = fixture.message(inner, 1).await;
    fixture.relocate("é", "Work/A").await.unwrap();
    let expected = [
        "INBOX",
        "Trash",
        "Work",
        "Work/A",
        "Work/A/é",
        "Work/A/é/b.c",
        "Work/A/é/b.c/d",
    ];
    assert_eq!(fixture.shown().await, expected);
    fixture
        .list(&names.map(encode).each_ref().map(String::as_str))
        .await;
    assert_eq!(
        fixture.shown().await,
        expected,
        "the server has the old names"
    );
    assert_eq!(fixture.send_all().await, ["RENAME &e- Work/A/&e-"]);
    assert_eq!(fixture.shown().await, expected);
    assert_eq!(fixture.id("Work/A/é").await, outer);
    assert_eq!(fixture.id("Work/A/é/b.c/d").await, inner);
    let placement = "SELECT folder_id, uid FROM placements WHERE message_id = ?1";
    let placement = fixture
        .write(move |tx| Ok(tx.query_row(placement, [message], |r| Ok((r.get(0)?, r.get(1)?)))?))
        .await;
    assert_eq!(placement, (inner, 1), "nothing has to be fetched again");

    // And out of all others. What was in between stays.
    fixture.relocate("Work/A/é/b.c", "").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME Work/A/&e-/b.c b.c"]);
    assert_eq!(
        fixture.shown().await,
        [
            "INBOX",
            "Trash",
            "Work",
            "Work/A",
            "Work/A/é",
            "b.c",
            "b.c/d"
        ]
    );
}

#[tokio::test]
async fn impossible_places_are_neither_offered_nor_accepted() {
    let names = [
        "INBOX",
        "Trash",
        "Mail",
        "Mail/Archive",
        "Work",
        "Work/A",
        "Work/A/B",
        "Other",
        "Other/A",
        "Other/Work",
    ];
    let fixture = fixture(&names).await;
    fixture
        .write(|tx| {
            tx.execute(
                "UPDATE folders SET role = 'archive' WHERE remote_name = 'Mail/Archive'",
                [],
            )?;
            Ok(tx.execute(
                "UPDATE folders SET selectable = 0 WHERE remote_name = 'Mail'",
                [],
            )?)
        })
        .await;
    for (folder, expected) in [
        // They are needed, or contain one that is.
        ("INBOX", &[][..]),
        ("Trash", &[]),
        ("Mail", &[]),
        ("Mail/Archive", &[]),
        // Not where it is, nor into itself, nor next to another `Work`, nor into the trash or what
        // only holds the folders of the provider.
        ("Work", &["INBOX", "Mail/Archive", "Other/A", "Other/Work"]),
        (
            "Work/A",
            &["", "INBOX", "Mail/Archive", "Other/A", "Other/Work"],
        ),
        (
            "Work/A/B",
            &[
                "",
                "INBOX",
                "Mail/Archive",
                "Other",
                "Other/A",
                "Other/Work",
                "Work",
            ],
        ),
    ] {
        assert_eq!(fixture.destinations(folder).await, expected, "{folder}");
        let above = folder.rsplit_once('/').map_or("", |(above, _)| above);
        for place in names.iter().copied().chain([""]) {
            if place == above || expected.contains(&place) {
                continue;
            }
            let problem = fixture.relocate(folder, place).await.unwrap_err();
            let is_taken = matches!((folder, place), ("Work", "Other") | ("Work/A", "Other"));
            let expected = if is_taken {
                Problem::Exists
            } else {
                Problem::Protected
            };
            assert_eq!(problem, expected, "{folder} to {place:?}");
        }
    }
    let id = fixture.id("Work").await;
    let unknown = fixture
        .write(move |tx| folder_changes::relocate(tx, id, Some(99), 0))
        .await;
    assert_eq!(unknown, Err(Problem::NotFound));

    // A folder of another account.
    let other = fixture
        .write(|tx| {
            tx.execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES (2, 'b', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);",
            )?;
            folders::save(tx, 2, &new_folder("Theirs"))?;
            Ok(tx.query_row("SELECT max(id) FROM folders", [], |row| row.get(0))?)
        })
        .await;
    let result = fixture
        .write(move |tx| folder_changes::relocate(tx, id, Some(other), 0))
        .await;
    assert_eq!(result, Err(Problem::NotFound));
    assert_eq!(fixture.waiting().await, 0);

    // A place where it is already is nothing to do.
    fixture.relocate("Work/A", "Work").await.unwrap();
    fixture.relocate("Work", "").await.unwrap();
    assert_eq!(fixture.waiting().await, 0);
    // Names that are about to be free or used count as the user sees them.
    fixture.rename("Other/Work", "X").await.unwrap();
    fixture.rename("Other/X", "B").await.unwrap();
    fixture.relocate("Work", "Other").await.unwrap();
    assert_eq!(
        fixture.relocate("Other/Work/A/B", "Other").await,
        Err(Problem::Exists)
    );
    assert_eq!(
        fixture.send_all().await,
        ["RENAME Other/Work Other/B", "RENAME Work Other/Work"]
    );
}

/// Where all folders are in the inbox, that is the top.
#[tokio::test]
async fn top_is_in_the_inbox_if_all_folders_are() {
    let fixture = fixture(&["INBOX", "INBOX/Trash", "INBOX/A", "INBOX/A/B"]).await;
    assert_eq!(fixture.destinations("INBOX/A").await, ["INBOX/Trash"]);
    assert_eq!(
        fixture.destinations("INBOX/A/B").await,
        ["", "INBOX", "INBOX/Trash"]
    );
    let (inner, inbox) = (fixture.id("INBOX/A/B").await, fixture.id("INBOX").await);
    let top_folder = async || {
        let ask = move |tx: &Transaction<'_>| folder_changes::destinations(tx, inner);
        fixture.write(ask).await.unwrap().top_folder
    };
    assert_eq!(top_folder().await, Some(inbox));
    fixture.relocate("INBOX/A", "").await.unwrap();
    assert_eq!(fixture.waiting().await, 0);
    fixture.relocate("INBOX/A/B", "").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME INBOX/A/B INBOX/B"]);
    fixture.relocate("INBOX/A", "INBOX/B").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME INBOX/A INBOX/B/A"]);

    // Without a delimiter, there is no other place.
    let write = "UPDATE folders SET delimiter = NULL";
    fixture.write(move |tx| Ok(tx.execute(write, [])?)).await;
    assert_eq!(fixture.destinations("INBOX/B").await, [""; 0]);
}

/// What an older version has left in the queue only says the name.
#[tokio::test]
async fn changes_of_older_versions_are_still_sent() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A"]).await;
    let inner = fixture.id("Work/A").await;
    fixture
        .write(move |tx| {
            let insert = "INSERT INTO operations
                     (account_id, folder_id, kind, payload_json, state, created_at)
                 VALUES (1, ?1, 'rename_folder', '{\"name\":\"é\"}', 'queued', 0)";
            Ok(tx.execute(insert, [inner])?)
        })
        .await;
    assert_eq!(fixture.shown().await, ["INBOX", "Trash", "Work", "Work/é"]);
    assert_eq!(fixture.send_all().await, ["RENAME Work/A Work/&e-"]);

    fixture
        .write(move |tx| {
            let insert = "INSERT INTO operations
                     (account_id, folder_id, kind, payload_json, state, created_at, last_error)
                 VALUES (1, ?1, 'rename_folder', '{\"name\":\"B\"}', 'failed', 0, 'x')";
            Ok(tx.execute(insert, [inner])?)
        })
        .await;
    let failures = fixture.failures().await;
    let change = FolderChange::Rename {
        place: Place::Same,
        name: Some("B".to_owned()),
    };
    assert_eq!((&failures[0].change, &*failures[0].name), (&change, "é"));
    let id = failures[0].id;
    let retry = move |tx: &Transaction<'_>| folder_changes::retry(tx, id, 0);
    assert_eq!(fixture.write(retry).await, Some(Ok(ACCOUNT)));
    fixture.relocate("Work/B", "").await.unwrap();
    assert_eq!(fixture.waiting().await, 1);
    assert_eq!(fixture.send_all().await, ["RENAME Work/&e- B"]);
}

#[tokio::test]
async fn moves_that_were_not_sent_yet_are_combined() {
    let fixture = fixture(&["INBOX", "Trash", "A", "A/X", "B", "B/Y", "C"]).await;
    // A new name and a new place, in both orders.
    fixture.relocate("A/X", "B").await.unwrap();
    fixture.rename("B/X", "Z").await.unwrap();
    fixture.rename("B/Y", "é").await.unwrap();
    fixture.relocate("B/é", "").await.unwrap();
    assert_eq!(fixture.waiting().await, 2);
    assert_eq!(
        fixture.send_all().await,
        ["RENAME A/X B/Z", "RENAME B/Y &e-"]
    );

    // Only the last place counts, and back again is nothing.
    fixture.relocate("C", "A").await.unwrap();
    fixture.relocate("A/C", "B").await.unwrap();
    assert_eq!(fixture.waiting().await, 1);
    fixture.relocate("B/C", "").await.unwrap();
    assert_eq!(fixture.waiting().await, 0);
    fixture.relocate("B/Z", "C").await.unwrap();
    fixture.rename("C/Z", "Q").await.unwrap();
    fixture.relocate("C/Q", "B").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME B/Z B/Q"]);

    // A new folder is created where it is in the end.
    let new = fixture.create(None, "New").await.unwrap();
    fixture.relocate("New", "A").await.unwrap();
    assert_eq!(fixture.id("A/New").await, new);
    assert_eq!(fixture.send_all().await, ["CREATE A/New"]);

    // Two with subfolders, one after the other, while the first answer is missing.
    fixture.relocate("A", "B").await.unwrap();
    let Next::Folder { operation_id, .. } = fixture.next().await else {
        panic!("nothing to send");
    };
    fixture
        .write(move |tx| folder_changes::begin(tx, operation_id, 0))
        .await;
    fixture.relocate("B/A", "C").await.unwrap();
    assert_eq!(fixture.waiting().await, 2);
    assert_eq!(fixture.id("C/A/New").await, new);
    assert_eq!(fixture.send_all().await, ["RENAME A B/A", "RENAME B/A C/A"]);
}

#[tokio::test]
async fn folders_wait_for_the_place_where_they_go() {
    // It is new, and so is the one around it.
    let fixture = fixture(&["INBOX", "Trash", "A", "A/B", "A/B/C", "D"]).await;
    let new = fixture.create(None, "New").await.unwrap();
    fixture.create(Some(new), "é").await.unwrap();
    fixture.relocate("A", "New/é").await.unwrap();
    fixture.rename("New", "Newer").await.unwrap();
    assert_eq!(
        fixture.send_all().await,
        ["CREATE Newer", "CREATE Newer/&e-", "RENAME A Newer/&e-/A"]
    );

    // Around what was in it.
    fixture.relocate("Newer/é/A/B", "").await.unwrap();
    fixture.relocate("Newer/é/A", "B/C").await.unwrap();
    fixture.relocate("Newer", "B").await.unwrap();
    let expected = [
        "B",
        "B/C",
        "B/C/A",
        "B/Newer",
        "B/Newer/é",
        "D",
        "INBOX",
        "Trash",
    ];
    assert_eq!(fixture.shown().await, expected);
    assert_eq!(
        fixture.send_all().await,
        [
            "RENAME Newer/&e-/A/B B",
            "RENAME Newer/&e-/A B/C/A",
            "RENAME Newer B/Newer",
        ]
    );
    assert_eq!(fixture.shown().await, expected);

    // Two change places with each other, which takes a name in between.
    fixture.rename("B/Newer", "X").await.unwrap();
    fixture.rename("B/C", "Newer").await.unwrap();
    fixture.relocate("B/Newer", "").await.unwrap();
    fixture.rename("B/X", "C").await.unwrap();
    fixture.relocate("B/C", "D").await.unwrap();
    let expected = [
        "B", "D", "D/C", "D/C/é", "INBOX", "Newer", "Newer/A", "Trash",
    ];
    assert_eq!(fixture.shown().await, expected);
    fixture.send_all().await;
    assert_eq!(fixture.shown().await, expected);
}

/// A new folder is refused after others were put into it. They are where they were.
#[tokio::test]
async fn folders_return_if_their_new_place_is_refused() {
    let names = ["INBOX", "Trash", "A", "A/B"];
    let fixture = fixture(&names).await;
    fixture.create(None, "New").await.unwrap();
    fixture.relocate("A", "New").await.unwrap();
    fixture.rename("New/A", "X").await.unwrap();
    fixture.refuse().await;
    assert_eq!(fixture.shown().await, ["A", "A/B", "INBOX", "Trash"]);
    assert_eq!(fixture.next_target().await, None);
    fixture.refuse().await;
    assert_eq!(fixture.waiting().await, 0);
    let failures = fixture.failures().await;
    let names: Vec<_> = failures.iter().map(|f| &*f.name).collect();
    assert_eq!(names, ["New", "A"]);
    // It cannot be repeated as long as the place is missing.
    let id = failures[1].id;
    let retry = move |tx: &Transaction<'_>| folder_changes::retry(tx, id, 0);
    assert_eq!(fixture.write(retry).await, Some(Err(Problem::NotFound)));
    assert_eq!(fixture.failures().await.len(), 2);
}

#[tokio::test]
async fn refused_moves_of_folders_are_undone_and_can_be_repeated() {
    let names = ["A", "A/B", "INBOX", "Trash", "Work"];
    let fixture = fixture(&names).await;
    let work = fixture.id("Work").await;
    fixture.relocate("A", "Work").await.unwrap();
    fixture
        .create(Some(fixture.id("Work/A").await), "New")
        .await
        .unwrap();
    fixture.refuse().await;
    assert_eq!(fixture.send_all().await, ["CREATE A/New"]);
    let failures = fixture.failures().await;
    let change = FolderChange::Rename {
        place: Place::In(work),
        name: None,
    };
    assert_eq!((&failures[0].change, &*failures[0].name), (&change, "A"));
    let id = failures[0].id;
    let retry = move |tx: &Transaction<'_>| folder_changes::retry(tx, id, 0);
    assert_eq!(fixture.write(retry).await, Some(Ok(ACCOUNT)));
    assert!(fixture.failures().await.is_empty());
    assert_eq!(fixture.send_all().await, ["RENAME A Work/A"]);

    fixture.relocate("Work/A", "").await.unwrap();
    fixture.refuse().await;
    let failures = fixture.failures().await;
    let (id, change) = (failures[0].id, &failures[0].change);
    let place = Place::Top;
    assert_eq!(*change, FolderChange::Rename { place, name: None });
    let retry = move |tx: &Transaction<'_>| folder_changes::retry(tx, id, 0);
    assert_eq!(fixture.write(retry).await, Some(Ok(ACCOUNT)));
    assert_eq!(fixture.send_all().await, ["RENAME Work/A A"]);
}

/// Deleting a folder deletes what the user sees in it, and nothing else.
#[tokio::test]
async fn deleted_folders_take_along_what_was_moved_into_them() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A", "Work/A/B", "Other"]).await;
    fixture.relocate("Work/A", "").await.unwrap();
    fixture.relocate("Other", "Work").await.unwrap();
    let id = fixture.id("Work").await;
    let ask = move |tx: &Transaction<'_>| folder_changes::deletion(tx, id);
    assert_eq!(fixture.write(ask).await.unwrap().subfolders, 1);
    fixture.delete("Work").await.unwrap();
    assert_eq!(fixture.shown().await, ["A", "A/B", "INBOX", "Trash"]);
    // Nothing can be put there any more.
    assert_eq!(fixture.destinations("A").await, ["INBOX"]);
    let id = fixture.id("A").await;
    let work = "SELECT id FROM folders WHERE remote_name = 'Work'";
    let result = fixture
        .write(move |tx| {
            let work = tx.query_row(work, [], |row| row.get(0))?;
            folder_changes::relocate(tx, id, Some(work), 0)
        })
        .await;
    assert_eq!(result, Err(Problem::NotFound));
    assert_eq!(
        fixture.send_all().await,
        [
            "RENAME Work/A A",
            "RENAME Other Work/Other",
            "DELETE Work/Other",
            "DELETE Work",
        ]
    );

    // A new one is created for what was moved into it, and not only for a while.
    let new = fixture.create(None, "New").await.unwrap();
    fixture.create(Some(new), "Inner").await.unwrap();
    fixture.relocate("A/B", "New/Inner").await.unwrap();
    fixture.delete("New").await.unwrap();
    assert_eq!(fixture.shown().await, ["A", "INBOX", "Trash"]);
    assert_eq!(
        fixture.send_all().await,
        [
            "CREATE New",
            "CREATE New/Inner",
            "RENAME A/B New/Inner/B",
            "DELETE New/Inner/B",
            "DELETE New/Inner",
            "DELETE New",
        ]
    );
}

/// Before a folder is deleted, what was moved out of it has to be gone, even if that has to wait.
#[tokio::test]
async fn folder_is_deleted_after_its_folders_were_moved_out() {
    let fixture = fixture(&["INBOX", "Trash", "Work", "Work/A", "A"]).await;
    let (inbox, old) = (fixture.id("INBOX").await, fixture.id("A").await);
    let message = fixture.message(old, 1).await;
    fixture.move_to(message, inbox).await;
    // The message has to be found again before its folder can be deleted.
    fixture.write(move |tx| folders::open(tx, old, 2)).await;
    fixture.delete("A").await.unwrap();
    fixture.relocate("Work/A", "").await.unwrap();
    fixture.delete("Work").await.unwrap();
    assert!(matches!(fixture.next().await, Next::Nothing));
    assert_eq!(fixture.shown().await, ["A", "INBOX", "Trash"]);
    fixture
        .write(move |tx| {
            let message = NewMessage {
                uid: 5,
                message_id_header: Some("1@example.com".to_owned()),
                ..NewMessage::default()
            };
            messages::save(tx, ACCOUNT, old, &message)
        })
        .await;
    let batch = fixture.begin_messages().await;
    fixture
        .write(move |tx| moves::complete(tx, &batch, &[(5, 9)]))
        .await;
    assert_eq!(
        fixture.send_all().await,
        ["DELETE A", "RENAME Work/A A", "DELETE Work"]
    );
}

#[tokio::test]
async fn moves_of_folders_without_an_answer_are_recognized() {
    let fixture = fixture(&["INBOX", "Trash", "A", "A/B", "Work", "Work/C"]).await;
    let (a, b) = (fixture.id("A").await, fixture.id("A/B").await);
    fixture.relocate("A", "Work/C").await.unwrap();
    // Another one waits for the same folder.
    fixture.rename("Work/C/A/B", "D").await.unwrap();
    let names = ["INBOX", "Trash", "Work", "Work/C", "Work/C/A", "Work/C/A/B"];
    let renamed = fixture.list(&names).await;
    let expected = [("A", "Work/C/A"), ("A/B", "Work/C/A/B")];
    let expected = expected.map(|(from, to)| Renamed {
        from: Some(from.to_owned()),
        to: to.to_owned(),
    });
    assert_eq!(renamed, expected, "the subscriptions follow");
    assert_eq!(fixture.id("Work/C/A").await, a);
    assert_eq!(fixture.id("Work/C/A/D").await, b);
    assert_eq!(fixture.send_all().await, ["RENAME Work/C/A/B Work/C/A/D"]);

    // To the top, where only what is in the folder could be compared.
    fixture.relocate("Work/C/A", "").await.unwrap();
    let names = ["INBOX", "Trash", "Work", "Work/C", "A", "A/D"];
    let renamed = fixture.list_moved(&names, vec![moved(b, "A/D")]).await;
    assert_eq!(renamed.len(), 2);
    assert_eq!((fixture.id("A").await, fixture.id("A/D").await), (a, b));
    assert_eq!(fixture.waiting().await, 0);
}

/// The place is the one of the user, and the name is the one of whoever has changed it.
#[tokio::test]
async fn moves_follow_folders_that_somebody_else_has_renamed() {
    let fixture = fixture(&["INBOX", "Trash", "A", "A/B", "Work"]).await;
    let (a, work) = (fixture.id("A").await, fixture.id("Work").await);
    fixture.relocate("A", "Work").await.unwrap();
    let names = ["INBOX", "Trash", "&e-", "&e-/B", "Else", "Else/Work"];
    let changed = vec![moved(a, "&e-"), moved(work, "Else/Work")];
    // Only the folder in between is new.
    fixture.list_moved(&names, changed).await;
    assert_eq!(
        fixture.shown().await,
        [
            "Else",
            "Else/Work",
            "Else/Work/é",
            "Else/Work/é/B",
            "INBOX",
            "Trash"
        ]
    );
    assert_eq!(fixture.send_all().await, ["RENAME &e- Else/Work/&e-"]);

    // Both have moved it.
    fixture.relocate("Else/Work/é", "INBOX").await.unwrap();
    let names = [
        "INBOX",
        "Trash",
        "Else",
        "Else/Work",
        "Else/&e-",
        "Else/&e-/B",
    ];
    fixture.list_moved(&names, vec![moved(a, "Else/&e-")]).await;
    assert_eq!(fixture.send_all().await, ["RENAME Else/&e- INBOX/&e-"]);

    // Both have moved it to the same place.
    fixture.relocate("INBOX/é", "").await.unwrap();
    let names = ["INBOX", "Trash", "Else", "Else/Work", "&e-", "&e-/B"];
    fixture.list_moved(&names, vec![moved(a, "&e-")]).await;
    assert_eq!(fixture.waiting().await, 0);

    // The folder is gone.
    fixture.relocate("é", "Else").await.unwrap();
    fixture.list(&["INBOX", "Trash", "Else", "Else/Work"]).await;
    assert_eq!(fixture.waiting().await, 0);
    assert!(fixture.failures().await.is_empty());
}

/// The place is gone, or it is in the folder itself because somebody else has moved that.
#[tokio::test]
async fn moves_to_a_place_that_has_become_impossible_are_undone() {
    let fixture = fixture(&["INBOX", "Trash", "A", "A/X", "B"]).await;
    let (a, b) = (fixture.id("A").await, fixture.id("B").await);
    fixture.relocate("A", "B").await.unwrap();
    fixture.create(Some(a), "New").await.unwrap();
    let names = ["INBOX", "Trash", "A", "A/X", "A/B"];
    fixture.list_moved(&names, vec![moved(b, "A/B")]).await;
    let expected = ["A", "A/B", "A/New", "A/X", "INBOX", "Trash"];
    assert_eq!(fixture.shown().await, expected);
    assert_eq!(fixture.next_target().await, None);
    fixture.refuse().await;
    assert_eq!(fixture.send_all().await, ["CREATE A/New"]);
    assert_eq!(fixture.shown().await, expected);
    assert_eq!(fixture.failures().await.len(), 1);

    fixture.relocate("A/X", "A/B").await.unwrap();
    fixture.list(&["INBOX", "Trash", "A", "A/X", "A/New"]).await;
    assert_eq!(
        fixture.shown().await,
        ["A", "A/New", "A/X", "INBOX", "Trash"]
    );
    assert_eq!(fixture.next_target().await, None);
}

/// The user changes something while it is about to be sent.
#[tokio::test]
async fn the_last_change_counts_when_it_is_sent() {
    let fixture = fixture(&["INBOX", "Trash", "A", "B"]).await;
    fixture.rename("A", "X").await.unwrap();
    let Next::Folder { operation_id, .. } = fixture.next().await else {
        panic!("nothing to send");
    };
    fixture.relocate("X", "B").await.unwrap();
    let begun = fixture
        .write(move |tx| folder_changes::begin(tx, operation_id, 0))
        .await
        .unwrap();
    let b = fixture.id("B").await;
    let change = FolderChange::Rename {
        place: Place::In(b),
        name: Some("X".to_owned()),
    };
    assert_eq!((begun.change, begun.is_repeated), (change, false));

    // By now, it has to wait for another one.
    fixture.send_all().await;
    fixture.create(None, "New").await.unwrap();
    let Next::Folder { operation_id, .. } = fixture.next().await else {
        panic!("nothing to send");
    };
    fixture.delete("New").await.unwrap();
    let begun = fixture
        .write(move |tx| folder_changes::begin(tx, operation_id, 0))
        .await;
    assert_eq!(begun, None);
}

/// A server can write the delimiter inside of a level, and names that cannot be read.
#[tokio::test]
async fn a_level_keeps_the_name_that_the_server_has_for_it() {
    let fixture = fixture(&["INBOX", "Trash", "Work"]).await;
    fixture
        .write(|tx| {
            for (remote_name, display_name) in [("a&AC8-b", "a/b"), ("a&AC8-b/c", "a/b/c")] {
                let folder = NewFolder {
                    remote_name: remote_name.to_owned(),
                    display_name: display_name.to_owned(),
                    ..new_folder("x")
                };
                folders::save(tx, ACCOUNT, &folder)?;
            }
            Ok(())
        })
        .await;
    let levels = async || {
        let shown = fixture.write(|tx| folder_changes::shown(tx, ACCOUNT)).await;
        let inner = shown
            .into_iter()
            .find(|s| s.folder.remote_name.ends_with("/c"));
        inner.unwrap().levels
    };
    assert_eq!(levels().await, ["a/b", "c"]);
    fixture.relocate("a/b", "Work").await.unwrap();
    assert_eq!(levels().await, ["Work", "a/b", "c"]);
    assert_eq!(fixture.send_all().await, ["RENAME a&AC8-b Work/a&AC8-b"]);
    assert_eq!(levels().await, ["Work", "a/b", "c"]);
}

/// A folder takes the name that the one around it has had.
#[tokio::test]
async fn folder_can_replace_the_one_around_it() {
    let fixture = fixture(&["INBOX", "Trash", "a", "a/a/a/a", "a/a/a", "a/a"]).await;
    let ids = [
        fixture.id("a/a").await,
        fixture.id("a/a/a").await,
        fixture.id("a/a/a/a").await,
    ];
    fixture.rename("a", "b").await.unwrap();
    fixture.relocate("b/a", "").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME a b", "RENAME b/a a"]);
    for (name, id) in ["a", "a/a", "a/a/a"].into_iter().zip(ids) {
        assert_eq!(fixture.id(name).await, id, "{name}");
    }

    // Its old name is in the way, although the server has no folder with it.
    fixture.list(&["INBOX", "Trash", "x/x", "x/x/x"]).await;
    let (outer, inner) = (fixture.id("x/x").await, fixture.id("x/x/x").await);
    fixture.relocate("x/x", "INBOX").await.unwrap();
    fixture.relocate("INBOX/x", "").await.unwrap();
    assert_eq!(fixture.send_all().await, ["RENAME x/x x"]);
    assert_eq!(fixture.id("x").await, outer);
    assert_eq!(fixture.id("x/x").await, inner);
}

impl Fixture {
    /// The name that the next change would give to a folder on the server, if that is possible.
    async fn next_target(&self) -> Option<String> {
        let Next::Folder { change, folder, .. } = self.next().await else {
            panic!("no change of a folder");
        };
        let target = self.target(folder.id, &change).await;
        target.map(|target| target.remote_name)
    }
}
