//! Promotions apart from the inbox, against the fake server: who is told about what, what the lists
//! show, and what the user can correct.

#[path = "support/outbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    time::{Duration, Instant},
};

use mail_engine::{
    api::{Mailbox, Mark, MessageRow, Role, SyncState, Targets},
    arrivals::{NewMail, Pace},
    preferences::Preferences,
    sorting::{PromotionReason, PromotionsView, SortingView},
    undo::UndoKind,
};
use mail_store::{
    Transaction,
    bodies::{self, NewBody},
    messages::{self, NewMessage},
};
use mail_test_server::{Step, pass_time};
use support::{
    mailbox::{FakeFolder, Mail},
    *,
};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    task::JoinHandle,
    time::timeout,
};

const SHOP: &str = "shop@store.example";

fn mail(number: u32, sender: &str, headers: &str, subject: &str, body: &str) -> Mail {
    Mail {
        headers: format!(
            "Subject: {subject}\r\nFrom: Somebody <{sender}>\r\n\
             Message-ID: <{number}@{sender}>\r\n{headers}\r\n"
        ),
        body: format!("{body}\r\n"),
        ..Mail::new(number)
    }
}

const BULK: &str = "List-Unsubscribe: <mailto:leave@store.example>\r\n";

fn promotion(number: u32) -> Mail {
    let body = "Save 30% off all shoes. Use code SPRING30. Buy now, only today.";
    let subject = format!("Promotion {number}: 30% off everything");
    mail(number, SHOP, BULK, &subject, body)
}

/// Bulk mail that sells nothing.
fn news(number: u32) -> Mail {
    let body = "We have read an article about bees.";
    let sender = "news@paper.example";
    mail(number, sender, BULK, &format!("News {number}"), body)
}

/// Bulk mail that may want to sell something.
fn arrivals(number: u32) -> Mail {
    let body = "New arrivals: honey in small jars.";
    let sender = "news@paper.example";
    mail(number, sender, BULK, &format!("News {number}"), body)
}

fn bill(number: u32) -> Mail {
    let body = "Invoice number: 4711. Amount due: 20 EUR.";
    let subject = format!("Your invoice {number}");
    mail(number, SHOP, BULK, &subject, body)
}

fn letter(number: u32) -> Mail {
    let subject = format!("Letter {number}");
    mail(
        number,
        "friend@people.example",
        "",
        &subject,
        "How are you?",
    )
}

/// An account with nothing but these messages in the inbox. They were there before.
async fn fixture(mails: impl IntoIterator<Item = Mail>) -> Fixture {
    let mut inbox = FakeFolder::new([]);
    for mail in mails {
        inbox.add(mail);
    }
    let folders = [
        ("INBOX", inbox),
        ("Sent", folder(r"\Sent")),
        ("Trash", folder(r"\Trash")),
    ];
    let mut fixture = Fixture::with(folders).await;
    fixture.ahead = Duration::ZERO;
    fixture.restart();
    keep_apart(&fixture, true).await;
    fixture
}

async fn keep_apart(fixture: &Fixture, sort_promotions: bool) {
    let preferences = Preferences {
        sort_promotions,
        ..fixture.api().query_preferences().await.unwrap()
    };
    let change = fixture.api().action_change_preferences(preferences);
    change.await.unwrap();
}

/// Nothing is collected, and only a test that lets time pass gives up a text.
const PACE: Pace = Pace {
    collect: Duration::ZERO,
    patience: NEVER,
    gap: Duration::ZERO,
};

/// It keeps the engine running. Like that, it ends with the process, which is when it is dropped.
struct Reports(UnboundedReceiver<Vec<NewMail>>, JoinHandle<()>);

impl Drop for Reports {
    fn drop(&mut self) {
        self.1.abort();
    }
}

impl Reports {
    fn start(fixture: &Fixture, pace: Pace) -> Self {
        let (sender, reports) = mpsc::unbounded_channel();
        let report = move |mails| drop(sender.send(mails));
        Self(reports, fixture.api().arrivals(pace, report))
    }

    /// All subjects until this one is there, in the order in which they came.
    async fn until(&mut self, last: &str) -> Vec<String> {
        let mut subjects: Vec<String> = Vec::new();
        while subjects.last().is_none_or(|subject| subject != last) {
            let next = timeout(PATIENCE, self.0.recv()).await;
            let mails = next
                .unwrap_or_else(|_| panic!("only {subjects:?}"))
                .unwrap();
            subjects.extend(mails.into_iter().map(|mail| mail.subject.unwrap()));
        }
        subjects
    }

    fn is_empty(&mut self) -> bool {
        self.0.try_recv().is_err()
    }
}

fn arrive(fixture: &Fixture, mails: impl IntoIterator<Item = Mail>) {
    for mail in mails {
        fixture.folders.add("INBOX", mail);
    }
    fixture.api().action_sync_now(fixture.account);
}

async fn are_sorted(fixture: &Fixture, count: u32) {
    fixture
        .until("sorted", async || {
            fixture
                .count("SELECT count(*) FROM messages WHERE kind IS NOT NULL")
                .await
                == count
        })
        .await;
}

async fn unsettled(fixture: &Fixture) -> u32 {
    let sql = "SELECT count(*) FROM arrivals WHERE is_announced = 0";
    fixture.count(sql).await
}

async fn rows(fixture: &Fixture, mailbox: Mailbox) -> Vec<MessageRow> {
    let slice = fixture.api().query_messages(mailbox, false, 0, 500).await;
    let slice = slice.unwrap();
    assert_eq!(slice.total as usize, slice.rows.len());
    slice.rows
}

async fn subjects(fixture: &Fixture, mailbox: Mailbox) -> BTreeSet<String> {
    let rows = rows(fixture, mailbox).await.into_iter();
    rows.map(|row| row.subject.unwrap()).collect()
}

fn set(subjects: &[&str]) -> BTreeSet<String> {
    subjects.iter().map(|&subject| subject.to_owned()).collect()
}

fn subject_of(mail: &Mail) -> String {
    let line = mail.headers.lines().next().unwrap();
    line.strip_prefix("Subject: ").unwrap().to_owned()
}

/// The server never hands out a whole message.
fn refuse_bodies(fixture: &Fixture) {
    let folders = fixture.folders.clone();
    fixture.server.always_with("UID FETCH", move |command| {
        if command.contains("BODY.PEEK[]") {
            vec![Step::finish("NO [UNAVAILABLE] later")]
        } else {
            folders.fetch(command)
        }
    });
}

#[tokio::test]
async fn promotions_are_not_announced_and_do_not_delay_the_others() {
    let fixture = fixture([letter(1)]).await;
    let mut reports = Reports::start(&fixture, PACE);
    arrive(&fixture, [promotion(2), letter(3), news(4), bill(5)]);
    let mut found = BTreeSet::new();
    while found.len() < 3 {
        let mails = timeout(PATIENCE, reports.0.recv()).await.unwrap().unwrap();
        for mail in mails {
            assert!(found.insert(mail.subject.unwrap()), "twice");
        }
    }
    let expected = set(&["Letter 3", "News 4", "Your invoice 5"]);
    assert_eq!(found, expected);
    are_sorted(&fixture, 5).await;
    fixture
        .until("settled", async || unsettled(&fixture).await == 0)
        .await;
    // What was suppressed does not come later, whatever happens to it.
    let id = rows(&fixture, Mailbox::Promotions).await[0].id;
    let targets = Targets::Messages {
        ids: vec![id],
        mailbox: Some(Mailbox::Promotions),
    };
    fixture.api().action_sort(targets, false).await.unwrap();
    keep_apart(&fixture, false).await;
    arrive(&fixture, [letter(6)]);
    assert_eq!(reports.until("Letter 6").await, ["Letter 6"]);
}

/// Whatever keeps the text away, the user is told once, and only after the time is up.
#[tokio::test]
async fn a_message_without_its_text_is_announced_once_after_a_while() {
    type Fail = fn(&Fixture);
    let failures: [(&str, Fail); 3] = [
        ("refused", refuse_bodies),
        ("offline", |fixture| {
            refuse_bodies(fixture);
            let steps = [Step::Disconnect];
            fixture.server.always("LOGIN", steps.clone());
            fixture.server.always("AUTHENTICATE", steps);
        }),
        ("login", |fixture| {
            refuse_bodies(fixture);
            let steps = [Step::finish("NO [AUTHENTICATIONFAILED] no")];
            fixture.server.always("LOGIN", steps.clone());
            fixture.server.always("AUTHENTICATE", steps);
        }),
    ];
    for (case, fail) in failures {
        let mut fixture = fixture([letter(1)]).await;
        are_sorted(&fixture, 1).await;
        let pace = Pace {
            patience: Pace::default().patience,
            ..PACE
        };
        let mut reports = Reports::start(&fixture, pace);
        // The connection that downloads is made again.
        fixture.api().action_sync_now(fixture.account);
        fail(&fixture);
        arrive(&fixture, [promotion(2), letter(3)]);
        assert_eq!(reports.until("Letter 3").await, ["Letter 3"], "{case}");
        assert_eq!(unsettled(&fixture).await, 1, "{case}");
        assert!(reports.is_empty(), "{case}: too early");
        pass_time(pace.patience).await;
        let late = subject_of(&promotion(2));
        assert_eq!(reports.until(&late).await, [&*late], "{case}");
        assert_eq!(unsettled(&fixture).await, 0, "{case}");

        // Its text comes in the end, also in another process, and changes nothing about that.
        let folders = fixture.folders.clone();
        fixture
            .server
            .always_with("UID FETCH", move |command| folders.fetch(command));
        for command in ["LOGIN", "AUTHENTICATE"] {
            fixture.server.always(command, [Step::finish("OK done")]);
        }
        let set_state = fixture
            .store
            .write(|tx| Ok(tx.execute("UPDATE accounts SET state = 'active'", [])?));
        set_state.await.unwrap();
        drop(reports);
        fixture.restart();
        let mut reports = Reports::start(&fixture, pace);
        fixture
            .until("promotion", async || {
                rows(&fixture, Mailbox::Promotions).await.len() == 1
            })
            .await;
        arrive(&fixture, [letter(4)]);
        assert_eq!(reports.until("Letter 4").await, ["Letter 4"], "{case}");
    }
}

/// The other folders can take hours, or not work at all.
#[tokio::test]
async fn a_text_comes_in_time_although_the_account_is_not_up_to_date() {
    let fixture = fixture([letter(1)]).await;
    are_sorted(&fixture, 1).await;
    let mut reports = Reports::start(&fixture, PACE);
    // More often than this is ever tried.
    for _ in 0..1000 {
        fixture.server.once(r#"SELECT "Sent""#, [Step::Disconnect]);
    }
    arrive(&fixture, [promotion(2), news(3)]);
    assert_eq!(reports.until("News 3").await, ["News 3"]);
    are_sorted(&fixture, 3).await;
    let accounts = fixture.api().query_accounts().await.unwrap();
    assert_ne!(accounts[0].status.state, SyncState::UpToDate);
}

/// The process ends while a message waits for its text.
#[tokio::test]
async fn the_time_goes_on_while_the_application_is_closed() {
    let mut fixture = fixture([letter(1)]).await;
    are_sorted(&fixture, 1).await;
    refuse_bodies(&fixture);
    let mut reports = Reports::start(&fixture, Pace { gap: NEVER, ..PACE });
    arrive(&fixture, [promotion(2), news(3)]);
    fixture
        .until("arrivals", async || unsettled(&fixture).await == 2)
        .await;
    assert!(reports.is_empty());
    drop(reports);
    fixture.kill();
    let later = "UPDATE arrivals SET saved_at = saved_at - 10";
    let wait = fixture.store.write(move |tx| Ok(tx.execute(later, [])?));
    wait.await.unwrap();

    // No more time passes for them now.
    let pace = Pace {
        patience: Pace::default().patience,
        ..PACE
    };
    fixture.start();
    let mut reports = Reports::start(&fixture, pace);
    let mails = timeout(PATIENCE, reports.0.recv()).await.unwrap().unwrap();
    assert_eq!(mails.len(), 2, "both together");
    drop(reports);
    fixture.restart();
    let mut reports = Reports::start(&fixture, pace);
    arrive(&fixture, [letter(4)]);
    assert_eq!(reports.until("Letter 4").await, ["Letter 4"]);
}

#[tokio::test]
async fn nothing_is_different_while_promotions_are_not_apart() {
    let fixture = fixture([promotion(1), letter(2)]).await;
    // Nobody waits for texts.
    refuse_bodies(&fixture);
    assert!(Preferences::default().sort_promotions);
    keep_apart(&fixture, false).await;
    let mut reports = Reports::start(&fixture, PACE);
    arrive(&fixture, [promotion(3)]);
    let expected = subject_of(&promotion(3));
    assert_eq!(reports.until(&expected).await, [&*expected]);
}

#[tokio::test]
async fn the_inbox_and_the_promotions_share_the_messages() {
    let mut fixture = fixture([promotion(1), letter(2), promotion(3), bill(4)]).await;
    are_sorted(&fixture, 4).await;
    let inbox = {
        let folders = fixture.api().query_folders(fixture.account).await.unwrap();
        let folder = folders.iter().find(|f| f.role == Some(Role::Inbox));
        let id = folder.unwrap().id;
        Mailbox::Folder { id }
    };
    let main = set(&["Letter 2", "Your invoice 4"]);
    let promotions: BTreeSet<_> = [1, 3].map(|n| subject_of(&promotion(n))).into();
    let all = &main | &promotions;
    let numbers = async |fixture: &Fixture| {
        let api = fixture.api();
        let folders = api.query_folders(fixture.account).await.unwrap();
        let folder = folders.iter().find(|f| f.role == Some(Role::Inbox));
        let folder = folder.unwrap();
        (folder.messages, folder.unread)
    };
    let promotion_id = rows(&fixture, Mailbox::Promotions).await[0].id;
    for is_apart in [true, false, true] {
        keep_apart(&fixture, is_apart).await;
        let api = fixture.api();
        let expected = if is_apart { &main } else { &all };
        for mailbox in [inbox, Mailbox::Inboxes] {
            assert_eq!(subjects(&fixture, mailbox).await, *expected);
            let ids = api.query_message_ids(mailbox, false, 0, 500).await;
            assert_eq!(ids.unwrap().len(), expected.len());
            let unread = api.query_read_all(mailbox).await.unwrap().messages;
            assert_eq!(unread as usize, expected.len());
            let position = api.query_position(mailbox, false, promotion_id).await;
            assert_eq!(position.unwrap().is_none(), is_apart);
            let missing = api.query_missing(Some(mailbox), false, vec![promotion_id]);
            assert_eq!(missing.await.unwrap().len(), usize::from(is_apart));
        }
        let count = u32::try_from(expected.len()).unwrap();
        assert_eq!(numbers(&fixture).await, (count, count));
        assert_eq!(api.query_unread().await.unwrap(), count);
        let view = PromotionsView {
            messages: 2,
            unread: 2,
        };
        let view = if is_apart { view } else { <_>::default() };
        assert_eq!(api.query_promotions().await.unwrap(), view);
        let found = api.query_rows(vec![promotion_id], String::new()).await;
        assert_eq!(found.unwrap()[0].is_promotion, is_apart);
    }

    // Reading the inbox leaves the promotions alone, and the other way round.
    let ask = fixture.api().query_read_all(inbox).await.unwrap();
    fixture.api().action_read_all(ask.id).await.unwrap();
    fixture
        .until("read", async || numbers(&fixture).await == (2, 0))
        .await;
    let view = fixture.api().query_promotions().await.unwrap();
    assert_eq!(view.unread, 2);
    let ask = fixture.api().query_read_all(Mailbox::Promotions).await;
    let ask = ask.unwrap();
    assert_eq!(ask.messages, 2);
    fixture.api().action_read_all(ask.id).await.unwrap();
    fixture
        .until("read", async || {
            fixture.api().query_promotions().await.unwrap().unread == 0
        })
        .await;

    // Actions work there as in any other list.
    let targets = || Targets::Messages {
        ids: vec![promotion_id],
        mailbox: Some(Mailbox::Promotions),
    };
    let api = fixture.api();
    api.action_mark(targets(), Mark::Seen, false).await.unwrap();
    assert_eq!(api.query_promotions().await.unwrap().unread, 1);
    api.action_delete(targets(), false).await.unwrap();
    assert_eq!(rows(&fixture, Mailbox::Promotions).await.len(), 1);
    api.action_undo(None).await.unwrap().unwrap();
    assert_eq!(rows(&fixture, Mailbox::Promotions).await.len(), 2);
    fixture.kill();
}

/// The number on the icons follows the switch without anything else happening.
#[tokio::test]
async fn the_number_of_unread_messages_follows_the_switch() {
    let fixture = fixture([promotion(1), letter(2)]).await;
    are_sorted(&fixture, 2).await;
    let (sender, mut numbers) = mpsc::unbounded_channel();
    fixture.api().unread(Duration::ZERO, move |count| {
        let _ = sender.send(count);
    });
    let mut next = async || timeout(PATIENCE, numbers.recv()).await.unwrap().unwrap();
    assert_eq!(next().await, 1);
    keep_apart(&fixture, false).await;
    assert_eq!(next().await, 2);
    keep_apart(&fixture, true).await;
    assert_eq!(next().await, 1);
}

#[tokio::test]
async fn a_correction_moves_the_other_messages_of_the_sender_too() {
    let mut other = promotion(5);
    other.headers = other.headers.replace(SHOP, "other@store.example");
    let mails = [promotion(1), promotion(2), bill(3), letter(4), other];
    let fixture = fixture(mails).await;
    are_sorted(&fixture, 5).await;
    let api = fixture.api();
    let before = subjects(&fixture, Mailbox::Promotions).await;
    assert_eq!(before.len(), 3);
    let find = async |subject: String| {
        let all = [Mailbox::Promotions, Mailbox::Inboxes];
        for mailbox in all {
            let rows = rows(&fixture, mailbox).await;
            if let Some(row) = rows
                .iter()
                .find(|row| row.subject.as_ref() == Some(&subject))
            {
                return (row.id, row.thread_id);
            }
        }
        panic!("{subject}");
    };
    let (id, thread) = find(subject_of(&promotion(1))).await;
    let is = async |expected: &BTreeSet<String>| {
        fixture
            .until("moved", async || {
                subjects(&fixture, Mailbox::Promotions).await == *expected
            })
            .await;
    };

    // The same from a list of messages and of conversations.
    for targets in [
        Targets::Messages {
            ids: vec![id],
            mailbox: None,
        },
        Targets::Conversations {
            ids: vec![thread],
            mailbox: Mailbox::Promotions,
        },
    ] {
        let done = api.action_sort(targets, false).await.unwrap();
        let expected = SortingView {
            messages: 1,
            senders: vec![SHOP.to_owned()],
        };
        assert_eq!(done, expected);
        is(&set(&[&subject_of(&promotion(5))])).await;
        let step = api.query_undo().await.unwrap();
        assert_eq!((step.kind, step.messages), (UndoKind::NotPromotion, 1));
        let undone = api.action_undo(Some(step.id)).await.unwrap().unwrap();
        assert_eq!((undone.messages, undone.left), (vec![id], 0));
        is(&before).await;
    }

    // Bills stay in the inbox, unless the user moves one of them.
    let (letter_id, _) = find("Letter 4".to_owned()).await;
    let (bill_id, _) = find("Your invoice 3".to_owned()).await;
    let targets = |id| Targets::Messages {
        ids: vec![id],
        mailbox: Some(Mailbox::Inboxes),
    };
    let done = api.action_sort(targets(bill_id), true).await.unwrap();
    assert!(done.senders.is_empty());
    let done = api.action_sort(targets(letter_id), true).await.unwrap();
    assert_eq!(done.senders, ["friend@people.example"]);
    let mut all = before.clone();
    all.extend(set(&["Letter 4", "Your invoice 3"]));
    is(&all).await;
    // What comes later from there goes the same way if it wants to sell something, and only then.
    fixture
        .until("sender", async || {
            fixture.count("SELECT count(*) FROM sorted_senders").await == 1
        })
        .await;
    let sale = mail(
        6,
        "friend@people.example",
        "",
        "Sale: 30% off my books",
        "Use code BOOK30. Buy now.",
    );
    arrive(&fixture, [sale, bill(7), letter(8)]);
    all.extend(set(&["Sale: 30% off my books"]));
    is(&all).await;
    are_sorted(&fixture, 8).await;
    let inbox = subjects(&fixture, Mailbox::Inboxes).await;
    for subject in ["Your invoice 7", "Letter 8"] {
        assert!(inbox.contains(subject), "{subject}: {inbox:?}");
    }

    // Nothing changes when the folder is fetched again, except that the server has the last word
    // about which messages there are.
    fixture.folders.all().get_mut("INBOX").unwrap().uid_validity += 1;
    api.action_sync_now(fixture.account);
    fixture
        .until("fetched again", async || {
            let sql = "SELECT count(*) FROM folders WHERE role = 'inbox' AND uidvalidity = 2
                AND message_count = 8";
            fixture.count(sql).await == 1
        })
        .await;
    is(&all).await;
}

/// The user deletes without looking, here and on a phone, on different days.
#[tokio::test]
async fn a_sender_that_nobody_reads_is_learned_and_forgotten_again() {
    let fixture = fixture((1..=6).map(arrivals).chain([letter(7), news(10)])).await;
    are_sorted(&fixture, 8).await;
    let api = fixture.api();
    let all = rows(&fixture, Mailbox::Inboxes).await;
    let id_of = |number: u32| {
        let is_it = |row: &&MessageRow| row.subject == Some(format!("News {number}"));
        all.iter().find(is_it).unwrap().id
    };
    let targets = |id| Targets::Messages {
        ids: vec![id],
        mailbox: Some(Mailbox::Inboxes),
    };
    // The next one was only shown because the one before it was deleted.
    for number in 1..=3 {
        let id = id_of(number);
        api.action_mark(targets(id), Mark::Seen, true)
            .await
            .unwrap();
        api.action_shown(id, 1200, true, true).await.unwrap();
        api.action_delete(targets(id), false).await.unwrap();
        let earlier = "UPDATE dealings SET at = at - 86400";
        let pass_a_day = move |tx: &Transaction<'_>| Ok(tx.execute(earlier, [])?);
        fixture.store.write(pass_a_day).await.unwrap();
    }
    assert!(subjects(&fixture, Mailbox::Promotions).await.is_empty());

    // Now on the phone.
    {
        let mut folders = fixture.folders.all();
        let deleted = folders.get_mut("INBOX").unwrap().mails.remove(&4).unwrap();
        assert_eq!(subject_of(&deleted), "News 4");
        folders.get_mut("Trash").unwrap().add(deleted);
    }
    api.action_sync_now(fixture.account);
    let is = async |expected: &[&str]| {
        fixture
            .until("moved", async || {
                subjects(&fixture, Mailbox::Promotions).await == set(expected)
            })
            .await;
    };
    is(&["News 5", "News 6"]).await;
    let view = api.query_promotion_reason(id_of(5)).await.unwrap().unwrap();
    assert_eq!(view.reason, PromotionReason::Learned);
    assert_eq!(view.sender.as_deref(), Some("news@paper.example"));
    // Those that come later are not announced.
    let mut reports = Reports::start(&fixture, PACE);
    arrive(&fixture, [arrivals(8)]);
    is(&["News 5", "News 6", "News 8"]).await;
    arrive(&fixture, [letter(9)]);
    assert_eq!(reports.until("Letter 9").await, ["Letter 9"]);

    // The user wants them after all.
    let done = api.action_sort(targets(id_of(5)), false).await.unwrap();
    assert_eq!(done.senders, ["news@paper.example"]);
    is(&[]).await;
    assert_eq!(api.query_promotion_reason(id_of(5)).await.unwrap(), None);
    fixture
        .until("forgotten", async || {
            let sql = "SELECT count(*) FROM learned_senders";
            fixture.count(sql).await == 0
        })
        .await;
}

/// The messages of shops with one address for everything, by sender, with whether each one is
/// advertising. Some of the others use no words that the rules know.
fn shops() -> BTreeMap<String, Vec<(bool, Mail)>> {
    let samples =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../mail-render/tests/samples/sorting");
    let mut shops: BTreeMap<String, Vec<(bool, Mail)>> = BTreeMap::new();
    for kind in ["transaction", "promotion"] {
        for entry in fs::read_dir(samples.join(kind).join("tuning")).unwrap() {
            let file = entry.unwrap().path();
            if !file.to_str().unwrap().contains("-mixed-") {
                continue;
            }
            let raw = fs::read_to_string(file).unwrap();
            let end = raw.find("\r\n\r\n").unwrap() + 4;
            let sender = raw.lines().find(|line| line.starts_with("From: ")).unwrap();
            let mail = Mail {
                headers: raw[..end].to_owned(),
                body: raw[end..].to_owned(),
                ..Mail::new(0)
            };
            let shop = shops.entry(sender.to_owned()).or_default();
            shop.push((kind == "promotion", mail));
        }
    }
    shops
}

/// Whether the user has said it or it was learned: only the advertising of a sender follows, both of
/// what is there already and of what comes later.
#[tokio::test]
async fn bills_and_deliveries_stay_when_their_sender_goes_to_the_promotions() {
    let shops = shops();
    assert_eq!(shops.len(), 3);
    for (shop, mails) in shops {
        assert_eq!(mails.len(), 7, "{shop}");
        for is_learned in [false, true] {
            let fixture = fixture(mails.iter().map(|(_, mail)| mail.clone())).await;
            are_sorted(&fixture, 7).await;
            let ids = async |sql: &'static str| {
                let read = fixture.store.read(move |tx| {
                    let mut statement = tx.prepare(sql)?;
                    let ids = statement.query_map([], |row| row.get::<_, u32>(0))?;
                    Ok(ids.collect::<Result<BTreeSet<_>, _>>()?)
                });
                read.await.unwrap()
            };
            const PROMOTIONS: &str = "SELECT uid FROM placements WHERE is_promotion = 1";
            let before = ids(PROMOTIONS).await;
            // Their UIDs follow the order of the samples.
            let advertising = |first: u32| {
                let uids = (first..).zip(&mails);
                uids.filter(|(_, (is_promotion, _))| *is_promotion)
                    .map(|(uid, _)| uid)
                    .collect::<BTreeSet<_>>()
            };
            assert!(
                !before.is_empty() && before.is_subset(&advertising(1)),
                "{shop}"
            );
            let is = async |expected: &BTreeSet<u32>| {
                fixture
                    .until("moved", async || {
                        ids(PROMOTIONS).await == *expected
                            && fixture.count("SELECT count(*) FROM settings WHERE key LIKE 'sorting.sender.%'").await == 0
                    })
                    .await;
            };
            if is_learned {
                let learn = |tx: &Transaction<'_>| {
                    Ok(tx.execute_batch(
                        "INSERT INTO learned_senders SELECT DISTINCT sender_address FROM messages",
                    )?)
                };
                fixture.store.write(learn).await.unwrap();
            } else {
                let sale = rows(&fixture, Mailbox::Promotions).await[0].id;
                let targets = Targets::Messages {
                    ids: vec![sale],
                    mailbox: Some(Mailbox::Promotions),
                };
                let done = fixture.api().action_sort(targets, true).await.unwrap();
                assert_eq!(done.senders.len(), 1);
            }
            is(&advertising(1)).await;
            let later = (101..).zip(&mails).map(|(number, (_, mail))| Mail {
                // They are other messages.
                headers: mail.headers.replacen(
                    "Message-ID: <",
                    &format!("Message-ID: <{number}."),
                    1,
                ),
                ..mail.clone()
            });
            arrive(&fixture, later);
            are_sorted(&fixture, 14).await;
            let mut all = advertising(1);
            all.extend(advertising(8));
            is(&all).await;
            if !is_learned {
                fixture.api().action_undo(None).await.unwrap().unwrap();
                let mut as_before = before.clone();
                as_before.extend(before.iter().map(|uid| uid + 7));
                is(&as_before).await;
            }
        }
    }
}

const COUNT: u32 = 450;

/// Messages that an earlier version has downloaded: every third is a promotion, and one is
/// unreadable. The newest is the first.
async fn older(fixture: &Fixture) {
    let mut all = Vec::new();
    for number in 1..=COUNT {
        let mail = if number % 3 == 0 {
            promotion(number)
        } else {
            letter(number)
        };
        let raw = format!("{}{}", mail.headers, mail.body).into_bytes();
        let key = if number == 7 {
            "0".repeat(32)
        } else {
            fixture.store.blobs().write(&raw).unwrap()
        };
        all.push((number, subject_of(&mail), key));
    }
    let save = move |tx: &Transaction<'_>| {
        let inbox = "SELECT id FROM folders WHERE role = 'inbox'";
        let inbox: i64 = tx.query_row(inbox, [], |row| row.get(0))?;
        for (number, subject, blob_key) in all {
            let message = NewMessage {
                uid: number,
                subject: Some(subject),
                received_at: 1_700_000_000 - i64::from(number),
                ..NewMessage::default()
            };
            messages::save(tx, 1, inbox, &message)?;
            let id = tx.query_row("SELECT max(id) FROM messages", [], |row| row.get(0))?;
            let body = NewBody {
                blob_key,
                blob_size: 1,
                ..NewBody::default()
            };
            bodies::save(tx, id, &body, i64::from(number))?;
        }
        // Sorted by nobody, and nothing after the first batch works yet.
        tx.execute_batch(
            "DELETE FROM settings WHERE key = 'sorting.rules';
             CREATE TRIGGER stuck BEFORE UPDATE OF kind ON messages WHEN new.id > 200
             BEGIN SELECT RAISE(ABORT, 'stuck'); END;",
        )?;
        Ok(())
    };
    fixture.store.write(save).await.unwrap();
}

async fn is_complete(fixture: &Fixture) {
    let sql = "SELECT count(*) FROM settings WHERE key = 'sorting.rules'";
    fixture
        .until("complete", async || fixture.count(sql).await == 1)
        .await;
}

const SORTED: &str = "SELECT count(*) FROM messages WHERE kind IS NOT NULL";

#[tokio::test]
async fn older_messages_are_sorted_without_disturbing_the_list() {
    let mut fixture = fixture([]).await;
    is_complete(&fixture).await;
    // The server is out of reach from now on, which does not matter.
    for command in ["LOGIN", "AUTHENTICATE"] {
        fixture.server.always(command, [Step::Disconnect]);
    }
    fixture.kill();
    older(&fixture).await;
    let used = "SELECT sum(blob_used_at * id) FROM messages";
    let used_before = fixture.count(used).await;

    fixture.start();
    // The first page changes once at most, however many batches there are.
    let page = async |fixture: &Fixture| {
        let slice = fixture.api().query_messages(Mailbox::Inboxes, false, 0, 30);
        let rows = slice.await.unwrap().rows.into_iter();
        rows.map(|row| row.id).collect::<Vec<_>>()
    };
    let mut pages = vec![page(&fixture).await];
    let changes = fixture.store.subscribe();
    // The process ends in the middle, after the newest ones.
    while fixture.count(SORTED).await == 0 {
        changes.next().await;
    }
    pages.push(page(&fixture).await);
    fixture.kill();
    assert_eq!(fixture.count(SORTED).await, 199);
    let repair = fixture
        .store
        .write(|tx| Ok(tx.execute_batch("DROP TRIGGER stuck")?));
    repair.await.unwrap();

    fixture.start();
    while fixture.count(SORTED).await < COUNT - 1 {
        changes.next().await;
        pages.push(page(&fixture).await);
    }
    is_complete(&fixture).await;
    pages.push(page(&fixture).await);
    pages.dedup();
    assert!(pages.len() <= 2, "{pages:?}");
    let view = fixture.api().query_promotions().await.unwrap();
    assert_eq!(view.messages, COUNT / 3);
    assert_eq!(
        fixture.count(used).await,
        used_before,
        "nobody has read them"
    );
    let readable = "SELECT count(*) FROM messages WHERE blob_key IS NOT NULL";
    assert_eq!(fixture.count(readable).await, COUNT);
}

#[tokio::test]
async fn other_rules_sort_again_but_do_not_overrule_the_user() {
    let mut fixture = fixture([promotion(1), promotion(2), letter(3)]).await;
    are_sorted(&fixture, 3).await;
    is_complete(&fixture).await;
    let id = rows(&fixture, Mailbox::Promotions).await[0].id;
    let set = fixture.store.write(move |tx| {
        mail_store::sorting::choose(tx, &[id], Some(false))?;
        // Other rules have said the opposite about everything.
        tx.execute_batch(
            "UPDATE messages SET kind_rules = 0,
                 kind = iif(kind = 'promotion', 'other', 'promotion');
             UPDATE settings SET value = '0' WHERE key = 'sorting.rules';",
        )?;
        Ok(())
    });
    set.await.unwrap();
    assert_eq!(subjects(&fixture, Mailbox::Promotions).await.len(), 1);
    fixture.restart();
    fixture
        .until("sorted again", async || {
            let sql = "SELECT count(*) FROM messages WHERE kind_rules = 0";
            fixture.count(sql).await == 0
        })
        .await;
    let promotions = rows(&fixture, Mailbox::Promotions).await;
    assert_eq!(promotions.len(), 1);
    assert_ne!(promotions[0].id, id);
}

/// Every server is asked for the same headers, whatever it is capable of.
#[tokio::test]
async fn servers_are_asked_for_what_shows_bulk_mail() {
    for (capabilities, is_gmail) in [
        ("IMAP4rev1 IDLE X-GM-EXT-1 CONDSTORE MOVE UIDPLUS", true),
        ("IMAP4rev1 IDLE MOVE UIDPLUS LITERAL+", false),
    ] {
        let fixture = fixture([]).await;
        fixture.server.set_capabilities(capabilities);
        let gmail = |number: u32, mail: Mail| Mail {
            gmail_id: is_gmail.then_some(number.into()),
            ..mail
        };
        fixture.api().reconnect();
        arrive(&fixture, [gmail(1, news(1)), gmail(2, letter(2))]);
        are_sorted(&fixture, 2).await;
        let commands = fixture.server.commands();
        let fetch = commands.iter().rfind(|c| c.contains("HEADER.FIELDS"));
        let fetch = fetch.unwrap();
        for name in mail_render::BULK_HEADERS {
            assert!(
                fetch.contains(&name.to_ascii_uppercase()),
                "{name}: {fetch}"
            );
        }
        assert_eq!(fetch.contains("X-GM-MSGID"), is_gmail);
        let bulk = "SELECT sum(is_bulk) * 10 + count(is_bulk) FROM messages";
        assert_eq!(fixture.count(bulk).await, 12);
    }
}

/// How long others wait while older messages are sorted. Run it alone, with the parser, the rules and
/// the encryption of the files optimized.
#[tokio::test]
#[ignore = "takes a minute"]
async fn measure_sorting_many_older_messages() {
    let many: u32 = env::var("COLIMAIL_COUNT").map_or(50_000, |count| count.parse().unwrap());
    /// Different files, so that not all of them are the same.
    const FILES: u32 = 2000;
    let mut fixture = fixture([]).await;
    is_complete(&fixture).await;
    fixture.kill();
    // As long as advertising usually is.
    let filler = "<p>Shoes for everybody, in every size and every colour.</p>\r\n".repeat(800);
    let blobs = fixture.store.blobs().clone();
    let write = move |number: u32| {
        let mail = if number.is_multiple_of(2) {
            promotion(number)
        } else {
            letter(number)
        };
        let headers = mail.headers.trim_end();
        let raw = format!(
            "{headers}\r\nContent-Type: text/html\r\n\r\n{}{filler}",
            mail.body
        );
        blobs.write(raw.as_bytes()).unwrap()
    };
    let keys: Vec<_> = (0..FILES).map(write).collect();
    for start in (0..many).step_by(1000) {
        let keys = keys.clone();
        let save = move |tx: &Transaction<'_>| {
            let inbox = "SELECT id FROM folders WHERE role = 'inbox'";
            let inbox: i64 = tx.query_row(inbox, [], |row| row.get(0))?;
            for number in start..start + 1000 {
                let message = NewMessage {
                    uid: number + 1,
                    subject: Some(format!("Message {number}")),
                    from_json: Some(format!(
                        r#"[{{"name":null,"email":"{}@store.example"}}]"#,
                        number % 700
                    )),
                    received_at: 1_700_000_000 - i64::from(number),
                    ..NewMessage::default()
                };
                messages::save(tx, 1, inbox, &message)?;
                let id = tx.query_row("SELECT max(id) FROM messages", [], |row| row.get(0))?;
                let body = NewBody {
                    blob_key: keys[(number % FILES) as usize].clone(),
                    blob_size: 1,
                    ..NewBody::default()
                };
                bodies::save(tx, id, &body, 0)?;
            }
            Ok(())
        };
        fixture.store.write(save).await.unwrap();
    }
    // As if they had been synced.
    let mails = (1..=many).map(|uid| (uid, Mail::new(uid)));
    fixture.folders.all().get_mut("INBOX").unwrap().mails = mails.collect();
    let forget = move |tx: &Transaction<'_>| {
        let synced = "UPDATE folders SET synced_uid_high = ?1 WHERE role = 'inbox'";
        tx.execute(synced, [many])?;
        Ok(tx.execute("DELETE FROM settings WHERE key = 'sorting.rules'", [])?)
    };
    fixture.store.write(forget).await.unwrap();

    let started = Instant::now();
    fixture.start();
    println!("started after {:?}", started.elapsed());
    let (mut reads, mut writes) = (Vec::new(), Vec::new());
    let mut number = 0;
    loop {
        let time = Instant::now();
        let page = fixture.api().query_messages(Mailbox::Inboxes, true, 0, 100);
        page.await.unwrap();
        reads.push(time.elapsed());
        let time = Instant::now();
        number += 1;
        let ids = move |tx: &Transaction<'_>| {
            Ok(tx.execute(
                "UPDATE placements SET flagged = NOT flagged WHERE message_id = ?1",
                [number % 1000 + 1],
            )?)
        };
        fixture.store.write(ids).await.unwrap();
        writes.push(time.elapsed());
        let sql = "SELECT count(*) FROM settings WHERE key = 'sorting.rules'";
        if fixture.count(sql).await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    println!("{many} messages after {:?}", started.elapsed());
    for (what, mut times) in [("reading a page", reads), ("writing", writes)] {
        times.sort_unstable();
        let at = |part: usize| times[(times.len() - 1) * part / 100];
        println!(
            "{what}: {} times, p50 {:?}, p95 {:?}, max {:?}",
            times.len(),
            at(50),
            at(95),
            at(100)
        );
    }
    let view = fixture.api().query_promotions().await.unwrap();
    assert_eq!(view.messages, many / 2);
}
