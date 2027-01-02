//! Messages that are sent at a time that the user has chosen. The clock can be turned, and what
//! counts is when and how often the outgoing server has accepted a message.

#[path = "support/outbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::{
    fs,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, SystemTime},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::DateTime;
use mail_engine::{
    Error, Intervals, OAuthClients, PasswordAccount, Provider, Server, TlsMode,
    api::{Role, Targets},
    compose::{self, ComposeStart},
    drafts::DraftContent,
    gate::{self, Gate},
    outbox::{OutboxEntry, OutboxState},
};
use mail_render::parse_content;
use mail_test_server::{Fault, GREETING, SmtpStep, Step};
use tokio::{sync::oneshot, task::JoinHandle, time::sleep};

use support::*;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const YEAR: i64 = 365 * DAY;

/// A picture of one pixel.
const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

impl Fixture {
    /// Writes a message that is sent after so many seconds, and returns that time.
    async fn schedule(&self, subject: &str, seconds: i64) -> i64 {
        let time = self.clock.now() + seconds;
        let window = self.api().open_composition(Some(self.account));
        let content = self.content(subject);
        let schedule = self.api().schedule_composition(window, content, time);
        schedule.await.unwrap();
        time
    }

    async fn entry(&self, subject: &str) -> OutboxEntry {
        let outbox = self.outbox().await;
        let entry = outbox.into_iter().find(|entry| entry.subject == subject);
        entry.unwrap_or_else(|| panic!("{subject} is not in the outbox"))
    }

    async fn is_sent(&self, subject: &str) {
        self.until(subject, async || self.times_sent(subject) > 0)
            .await;
    }

    fn times_sent(&self, subject: &str) -> usize {
        self.accepted().iter().filter(|s| *s == subject).count()
    }

    /// Sends another message. Everything that could be sent before is sent then, because the oldest
    /// message goes first.
    async fn others_are_sent(&self) {
        let subject = format!("other {}", self.smtp.accepted().len());
        self.send(self.content(&subject)).await;
        self.is_sent(&subject).await;
        // The server has it a moment before the outbox knows that.
        self.until("recorded", async || {
            let outbox = self.outbox().await;
            outbox.iter().all(|entry| entry.subject != subject)
        })
        .await;
    }

    /// The `Date` of a message that the server has accepted, in Unix seconds.
    fn date_of(&self, subject: &str) -> i64 {
        let index = self.accepted().iter().position(|s| s == subject).unwrap();
        date(&String::from_utf8(self.smtp.accepted()[index].message.clone()).unwrap())
    }

    fn files(&self) -> Vec<PathBuf> {
        let list = |path: PathBuf| {
            fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().path())
        };
        let files = list(self._dir.path().join("blobs")).flat_map(list);
        files.collect()
    }

    /// As if all files had been written so long ago.
    fn age_files(&self, age: Duration) {
        for path in self.files() {
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        }
    }

    /// Lets the account need a login, or not anymore.
    async fn set_login(&self, is_valid: bool) {
        if is_valid {
            let server = |port| Server {
                host: "127.0.0.1".to_owned(),
                port,
                tls: TlsMode::Implicit,
            };
            let (imap, smtp) = (self.server.address().port(), self.smtp.address().port());
            let (imap, smtp) = (server(imap), server(smtp));
            let settings = PasswordAccount::new(Provider::Other, ME, None, None, imap, smtp);
            let accounts = &self.accounts;
            let change = accounts.change_password_account(self.account, settings.unwrap(), None);
            change.await.unwrap();
        } else {
            let sql = "UPDATE accounts SET state = 'login_required'";
            let forget = self.store.write(move |tx| Ok(tx.execute(sql, [])?));
            forget.await.unwrap();
        }
    }
}

fn date(raw: &str) -> i64 {
    let line = raw.lines().find_map(|line| line.strip_prefix("Date: "));
    DateTime::parse_from_rfc2822(line.unwrap())
        .unwrap()
        .timestamp()
}

/// Nothing is written into the database until this is released.
struct Blocked {
    release: mpsc::Sender<()>,
    write: JoinHandle<()>,
}

impl Blocked {
    async fn new(fixture: &Fixture) -> Self {
        let (release, released) = mpsc::channel();
        let (entered, has_entered) = oneshot::channel();
        let store = fixture.store.clone();
        let write = tokio::spawn(async move {
            let block = store.write(move |_| {
                let _ = entered.send(());
                let _ = released.recv();
                Ok(())
            });
            block.await.unwrap();
        });
        has_entered.await.unwrap();
        Self { release, write }
    }

    async fn release(self) {
        self.release.send(()).unwrap();
        self.write.await.unwrap();
    }
}

#[tokio::test]
async fn nothing_is_sent_before_its_time() {
    let mut fixture = Fixture::new().await;
    let start = fixture.clock.now();
    let time = fixture.schedule("in a year", YEAR).await;
    let entry = fixture.entry("in a year").await;
    assert_eq!(entry.state, OutboxState::Scheduled);
    assert_eq!((entry.send_at, entry.code), (Some(time), None));
    fixture.others_are_sent().await;

    // The user asks for another attempt.
    let retry = fixture.api().action_retry_sending(entry.id).await;
    retry.unwrap();
    fixture.others_are_sent().await;

    // New connections, and a new process.
    fixture.api().reconnect();
    fixture.others_are_sent().await;
    fixture.restart();
    fixture.others_are_sent().await;

    // Both servers cannot be reached, and then they can again.
    fixture
        .smtp
        .fail(SmtpStep::Greeting, Fault::Drop, 1_000_000);
    fixture.server.always(GREETING, [Step::Disconnect]);
    fixture.restart();
    fixture.send(fixture.content("waiting")).await;
    fixture
        .until("reason", async || {
            fixture.entry("waiting").await.code.is_some()
        })
        .await;
    assert_eq!(fixture.entry("in a year").await.code, None);
    fixture.smtp.recover();
    fixture.server.always(GREETING, [Step::line("* OK ready")]);
    fixture.is_sent("waiting").await;
    fixture.is_synced().await;
    fixture.others_are_sent().await;

    // The clock is set back, and forward to right before the time.
    for now in [start - YEAR, start, time - 60] {
        fixture.clock.turn(now - fixture.clock.now());
        fixture.others_are_sent().await;
    }
    assert_eq!(fixture.times_sent("in a year"), 0);
    let entry = fixture.entry("in a year").await;
    assert_eq!(
        (entry.state, entry.send_at),
        (OutboxState::Scheduled, Some(time))
    );

    fixture.clock.turn(60);
    fixture.is_sent("in a year").await;
    fixture.is_done().await;
    assert_eq!(fixture.times_sent("in a year"), 1);
}

/// Nobody wakes the task that sends it, as after the computer was asleep.
#[tokio::test]
async fn a_message_is_sent_at_its_time_with_the_date_of_that_moment() {
    // The timers may have stood still, so this is how long it can take.
    assert!(Intervals::default().schedule <= Duration::from_mins(1));
    let mut fixture = Fixture::new().await;
    let time = fixture.schedule("one", 10 * HOUR).await;
    let file = fixture.files();
    assert_eq!(file.len(), 1);
    fixture.others_are_sent().await;
    fixture.clock.turn(12 * HOUR);
    fixture.is_sent("one").await;
    let end = fixture.clock.now();
    fixture.is_done().await;

    let date_sent = fixture.date_of("one");
    assert!((time + HOUR..=end).contains(&date_sent), "{date_sent}");
    assert_eq!(fixture.times_sent("one"), 1);
    let copies: Vec<_> = {
        let folders = fixture.folders.all();
        let mails = folders["Sent"].mails.values();
        let copies = mails.filter(|mail| mail.headers.contains("Subject: one"));
        copies.map(|mail| date(&mail.headers)).collect()
    };
    assert_eq!(copies, [date_sent]);

    // Neither the old file nor the new one is left.
    fixture.restart();
    fixture
        .until("no files", async || fixture.files().is_empty())
        .await;
}

/// A connection that fails for hours does not make the date wrong.
#[tokio::test]
async fn the_date_is_set_after_the_server_was_reached() {
    let fixture = Fixture::new().await;
    fixture.schedule("one", HOUR).await;
    let file = fixture.files();
    fixture.smtp.fail(SmtpStep::Auth, Fault::Drop, 1_000_000);
    fixture.clock.turn(HOUR);
    fixture
        .until("reason", async || fixture.entry("one").await.code.is_some())
        .await;
    let unreachable = fixture.entry("one").await.code;
    assert_eq!(fixture.entry("one").await.state, OutboxState::Queued);
    assert_eq!(fixture.api().count_unsent().await.unwrap(), 1);
    assert_eq!(fixture.files(), file, "no attempt has written another one");
    fixture.clock.turn(5 * HOUR);
    let now = fixture.clock.now();
    fixture.smtp.recover();
    fixture.is_done().await;
    assert!(fixture.date_of("one") >= now);

    // The server wants it later. That was certainly not sent, so it gets another date.
    fixture.schedule("two", HOUR).await;
    let hold = "451 4.7.1 greylisted";
    fixture.smtp.reject("a@example.com", hold);
    // One more login, and then none. Otherwise an attempt that has its date already could go on
    // after the clock was turned, and be accepted.
    let go_on = Fault::Delay(Duration::ZERO);
    fixture.smtp.fail(SmtpStep::Auth, go_on, 1);
    fixture.smtp.fail(SmtpStep::Auth, Fault::Drop, 1_000_000);
    let asked = || {
        let commands = fixture.smtp.commands();
        commands.iter().filter(|it| it.starts_with("RCPT")).count()
    };
    let before = asked();
    fixture.clock.turn(HOUR);
    fixture
        .until("no login", async || {
            fixture.entry("two").await.code == unreachable
        })
        .await;
    assert!(asked() > before, "the server has refused it");
    fixture.clock.turn(3 * HOUR);
    let now = fixture.clock.now();
    fixture.smtp.accept_all();
    fixture.smtp.recover();
    fixture.is_done().await;
    assert!(fixture.date_of("two") >= now);
    assert_eq!(fixture.accepted(), ["one", "two"]);
}

#[tokio::test]
async fn a_time_that_was_missed_by_more_than_a_day_is_left_to_the_user() {
    let mut fixture = Fixture::new().await;
    // The application does not run.
    fixture.schedule("a bit late", HOUR).await;
    fixture.kill();
    fixture.clock.turn(HOUR + DAY - 60);
    fixture.start();
    fixture.is_sent("a bit late").await;
    fixture.is_done().await;

    for subject in ["now", "another time", "change"] {
        fixture.schedule(subject, HOUR).await;
    }
    fixture.kill();
    fixture.clock.turn(HOUR + DAY + 60);
    fixture.start();
    let is_overdue = |entry: &OutboxEntry| {
        entry.state == OutboxState::Failed
            && entry.code.as_deref() == Some("overdue")
            && !entry.may_have_arrived
    };
    fixture
        .until("overdue", async || {
            fixture.outbox().await.iter().all(is_overdue)
        })
        .await;
    fixture.others_are_sent().await;
    assert_eq!(fixture.outbox().await.len(), 3);
    assert_eq!(fixture.api().count_unsent().await.unwrap(), 0);

    let now = fixture.clock.now();
    let id = fixture.entry("now").await.id;
    fixture.api().action_send_now(id).await.unwrap();
    fixture.is_sent("now").await;
    assert!(fixture.date_of("now") >= now);

    let id = fixture.entry("another time").await.id;
    let past = fixture.api().action_schedule(id, now - HOUR).await;
    assert!(matches!(past, Err(Error::TimePassed)), "{past:?}");
    let time = fixture.clock.now() + HOUR;
    fixture.api().action_schedule(id, time).await.unwrap();
    let entry = fixture.entry("another time").await;
    assert_eq!((entry.state, entry.code), (OutboxState::Scheduled, None));
    fixture.others_are_sent().await;
    assert_eq!(fixture.times_sent("another time"), 0);
    fixture.clock.turn(HOUR);
    fixture.is_sent("another time").await;

    let id = fixture.entry("change").await.id;
    let draft = fixture.api().take_back(id).await.unwrap();
    let (window, _) = fixture.api().open_draft(draft).await.unwrap();
    let content = fixture.content("changed");
    let send = fixture.api().send_composition(window, content);
    send.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.times_sent("change"), 0);
    for subject in ["a bit late", "now", "another time", "changed"] {
        assert_eq!(fixture.times_sent(subject), 1, "{subject}");
    }
}

/// The same while the application runs, but cannot send anything.
#[tokio::test]
async fn being_offline_or_without_a_login_for_more_than_a_day_is_too_late_as_well() {
    let mut fixture = Fixture::new().await;
    fixture
        .smtp
        .fail(SmtpStep::Greeting, Fault::Drop, 1_000_000);
    fixture.schedule("offline", HOUR).await;
    fixture.clock.turn(2 * HOUR);
    fixture
        .until("reason", async || {
            fixture.entry("offline").await.code.as_deref() == Some("outgoing_unreachable")
        })
        .await;
    fixture.clock.turn(DAY);
    let overdue = fixture.is(OutboxState::Failed).await;
    assert_eq!(overdue.code.as_deref(), Some("overdue"));
    fixture.smtp.recover();
    fixture.others_are_sent().await;
    assert_eq!(fixture.times_sent("offline"), 0);
    // The existing button for what has failed means now.
    let retry = fixture.api().action_retry_sending(overdue.id);
    retry.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.times_sent("offline"), 1);

    for (subject, missed, is_sent) in [("in time", HOUR, true), ("too late", 2 * DAY, false)] {
        fixture.schedule(subject, HOUR).await;
        // Without a connection from before.
        fixture.kill();
        fixture.set_login(false).await;
        fixture.start();
        fixture.clock.turn(HOUR);
        let code = async || fixture.entry(subject).await.code;
        fixture
            .until("needs login", async || {
                code().await.as_deref() == Some("login_required")
            })
            .await;
        // Another one cannot be added, because the user should learn now that it would not be sent.
        let window = fixture.api().open_composition(Some(fixture.account));
        let time = fixture.clock.now() + HOUR;
        let content = fixture.content("another");
        let schedule = fixture.api().schedule_composition(window, content, time);
        assert!(matches!(schedule.await, Err(Error::LoginRequired)));
        fixture.api().discard_composition(window).await.unwrap();

        fixture.clock.turn(missed);
        fixture.set_login(true).await;
        if is_sent {
            fixture.is_sent(subject).await;
        } else {
            fixture
                .until("overdue", async || {
                    code().await.as_deref() == Some("overdue")
                })
                .await;
        }
        fixture.others_are_sent().await;
        assert_eq!(fixture.times_sent(subject), usize::from(is_sent));
    }
}

#[tokio::test]
async fn a_refused_login_does_not_touch_messages_for_later() {
    let fixture = Fixture::new().await;
    let time = fixture.schedule("later", 30 * DAY).await;
    fixture.schedule("due", HOUR).await;
    fixture.smtp.answer_logins("535 5.7.139 SMTP is turned off");
    fixture.send(fixture.content("at once")).await;
    let has_failed = async |subject: &str| {
        let failed = async || {
            let entry = fixture.entry(subject).await;
            entry.state == OutboxState::Failed
                && entry.code.as_deref() == Some("outgoing_login_refused")
        };
        fixture.until(subject, failed).await;
    };
    has_failed("at once").await;
    let is_waiting = async |subject: &str| {
        let entry = fixture.entry(subject).await;
        assert_eq!((entry.state, entry.code), (OutboxState::Scheduled, None));
    };
    is_waiting("due").await;
    is_waiting("later").await;
    fixture.clock.turn(HOUR);
    has_failed("due").await;
    is_waiting("later").await;

    fixture.smtp.answer_logins("235 2.7.0 welcome");
    fixture.clock.turn(time - fixture.clock.now());
    fixture.is_sent("later").await;
    assert_eq!(fixture.accepted(), ["later"]);
}

/// Ends the process at every step between the moment when the time has come and the answer of the
/// server.
#[tokio::test]
async fn wherever_the_process_ends_a_scheduled_message_is_sent_once() {
    let mut fixture = Fixture::new().await;
    let steps = [
        (SmtpStep::Greeting, false),
        (SmtpStep::Auth, false),
        (SmtpStep::Mail, true),
        (SmtpStep::Rcpt, true),
        (SmtpStep::Data, true),
        (SmtpStep::Body, true),
        (SmtpStep::End, true),
    ];
    let mut expected = Vec::new();
    for (step, has_new_date) in steps {
        let subject = format!("{step:?}");
        // Without a connection from before.
        fixture.restart();
        fixture.schedule(&subject, HOUR).await;
        let files = fixture.files();
        fixture.smtp.fail(step, Fault::Delay(NEVER), 1);
        fixture.clock.turn(HOUR);
        fixture.smtp.is_waiting().await;
        let new_files = fixture.files().into_iter().filter(|f| !files.contains(f));
        assert_eq!(new_files.count(), usize::from(has_new_date), "{subject}");
        // What had begun to leave is for the user to decide.
        let has_begun = matches!(step, SmtpStep::Body | SmtpStep::End);
        if has_begun {
            // The server waits for the message before the outbox has recorded that it leaves. If
            // the process ends between that, it is the same as in the step before.
            fixture.is(OutboxState::Sending).await;
        }
        fixture.kill();
        fixture.smtp.go_on();
        fixture.start();
        if has_begun {
            let entry = fixture.is(OutboxState::Unknown).await;
            let is_idle = async || !fixture.smtp.is_receiving();
            fixture.until("the server is done", is_idle).await;
            fixture.others_are_sent().await;
            assert!(fixture.times_sent(&subject) <= 1);
            if fixture.times_sent(&subject) == 0 {
                fixture.api().action_retry_sending(entry.id).await.unwrap();
            } else {
                fixture.api().action_confirm_sent(entry.id).await.unwrap();
            }
        }
        fixture.is_done().await;
        assert_eq!(fixture.times_sent(&subject), 1, "{subject}");
        expected.push(subject);
    }

    // The new file is there, but the database does not know it yet.
    fixture.restart();
    let time = fixture.schedule("between", HOUR).await;
    let old = fixture.files();
    let announced = |fixture: &Fixture| {
        let commands = fixture.smtp.commands().into_iter();
        commands
            .filter(|command| command.starts_with("MAIL"))
            .count()
    };
    let before = announced(&fixture);
    fixture.smtp.fail(SmtpStep::Auth, Fault::Delay(NEVER), 1);
    fixture.clock.turn(HOUR);
    fixture.smtp.is_waiting().await;
    let blocked = Blocked::new(&fixture).await;
    fixture.smtp.go_on();
    fixture
        .until("the new file", async || fixture.files().len() > old.len())
        .await;
    assert!(old.iter().all(|file| file.exists()));
    assert_eq!(announced(&fixture), before, "the database comes first");
    fixture.kill();
    blocked.release().await;
    fixture.start();
    fixture.is_done().await;
    assert!(fixture.date_of("between") >= time);
    expected.push("between".to_owned());

    for subject in &expected {
        assert_eq!(fixture.times_sent(subject), 1, "{subject}");
        let copies = fixture.subjects("Sent");
        assert_eq!(copies.iter().filter(|s| *s == subject).count(), 1);
    }
    // If the process ended before the database could learn of the last new file, nobody knows what
    // that is. It could belong to something that is just being saved, so it stays for an hour.
    fixture.restart();
    fixture
        .until("no old files", async || fixture.files().len() <= 1)
        .await;
    fixture.kill();
    fixture.age_files(Duration::from_hours(2));
    fixture.start();
    fixture
        .until("no files", async || fixture.files().is_empty())
        .await;
}

/// A message can wait for weeks, and its file is then older than those that nobody needs.
#[tokio::test]
async fn only_files_that_nobody_needs_are_deleted() {
    let mut fixture = Fixture::new().await;
    fixture.schedule("one", 30 * DAY).await;
    let needed = fixture.files();
    let unknown = fixture.store.blobs().write(b"unknown").unwrap();
    assert_eq!(fixture.files().len(), 2);
    fixture.kill();
    fixture.age_files(Duration::from_hours(24 * 29));
    fixture.start();
    fixture
        .until("the unknown file", async || {
            !fixture.files().iter().any(|file| file.ends_with(&unknown))
        })
        .await;
    assert_eq!(fixture.files(), needed);
    fixture.clock.turn(30 * DAY);
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one"]);
}

/// Ends everything at random moments around the time.
#[tokio::test]
async fn a_scheduled_message_survives_any_end_of_the_process() {
    let mut fixture = Fixture::new().await;
    let rounds = 30;
    for round in 0..rounds {
        let subject = format!("m{round}");
        let time = fixture.schedule(&subject, HOUR).await;
        let step = [SmtpStep::Auth, SmtpStep::Mail, SmtpStep::End][round % 3];
        let slow = Duration::from_millis(10);
        fixture.smtp.fail(step, Fault::Delay(slow), 1);
        fixture.clock.turn(HOUR);
        for _ in 0..3 {
            sleep(Duration::from_millis(fastrand::u64(0..40))).await;
            fixture.kill();
            let drafts = fixture.count("SELECT count(*) FROM drafts").await as usize;
            assert!(
                drafts + fixture.accepted().len() > round,
                "{subject} is lost"
            );
            fixture.start();
        }
        let is_over = async || {
            let entries = fixture.outbox().await;
            entries.iter().all(|e| e.state == OutboxState::Unknown)
        };
        fixture.until("over", is_over).await;
        let is_idle = async || !fixture.smtp.is_receiving();
        fixture.until("the server is done", is_idle).await;
        assert!(
            fixture.times_sent(&subject) <= 1,
            "{subject} was sent twice"
        );
        for entry in fixture.outbox().await {
            if fixture.times_sent(&entry.subject) == 0 {
                fixture.api().action_retry_sending(entry.id).await.unwrap();
            } else {
                fixture.api().action_confirm_sent(entry.id).await.unwrap();
            }
        }
        fixture.is_sent(&subject).await;
        assert!(fixture.date_of(&subject) >= time);
    }
    // Every search for a copy that was interrupted has doubled the pause before the next one, which
    // can be longer than this test waits. The server has the last message a moment before the outbox
    // knows that.
    fixture
        .until("recorded", async || fixture.outbox().await.is_empty())
        .await;
    fixture.kill();
    fixture.clock.turn(HOUR);
    fixture.start();
    fixture.is_done().await;
    let number = |subject: &String| subject[1..].parse::<usize>().unwrap();
    for mut all in [fixture.accepted(), fixture.subjects("Sent")] {
        all.sort_by_key(number);
        let expected: Vec<_> = (0..rounds).map(|round| format!("m{round}")).collect();
        assert_eq!(all, expected);
    }
}

/// The user must never see a different message sent again than the one that may have arrived.
#[tokio::test]
async fn a_message_that_may_have_arrived_is_sent_again_as_it_was() {
    let fixture = Fixture::new().await;
    fixture.schedule("one", HOUR).await;
    fixture.smtp.fail(SmtpStep::End, Fault::LoseAnswer, 1);
    fixture.clock.turn(HOUR);
    let entry = fixture.is(OutboxState::Unknown).await;
    fixture.clock.turn(3 * DAY);
    fixture.others_are_sent().await;
    // What the list for later offers is not for this one, also if the window does not know yet.
    let now = fixture.api().action_send_now(entry.id).await;
    assert!(matches!(now, Err(Error::OutboxChanged)), "{now:?}");
    let time = fixture.clock.now() + HOUR;
    let later = fixture.api().action_schedule(entry.id, time).await;
    assert!(matches!(later, Err(Error::OutboxChanged)), "{later:?}");
    assert_eq!(fixture.times_sent("one"), 1);

    fixture.api().action_retry_sending(entry.id).await.unwrap();
    fixture.is_done().await;
    let accepted = fixture.smtp.accepted();
    let all = accepted.iter().filter(|mail| {
        let raw = String::from_utf8_lossy(&mail.message);
        raw.contains("Subject: one\r\n")
    });
    let all: Vec<_> = all.collect();
    assert_eq!(all.len(), 2);
    assert!(all[0] == all[1]);
}

/// What the user does while the server is asked wins until the message begins to leave. From then
/// on, it is too late.
#[tokio::test]
async fn the_user_can_change_their_mind_until_the_message_leaves() {
    let fixture = Fixture::new().await;
    for step in [SmtpStep::Auth, SmtpStep::Mail, SmtpStep::Data] {
        for action in ["another time", "take back"] {
            let subject = format!("{step:?} {action}");
            fixture.api().reconnect();
            fixture.is_synced().await;
            fixture.schedule(&subject, HOUR).await;
            fixture.smtp.fail(step, Fault::Delay(NEVER), 1);
            fixture.clock.turn(HOUR);
            fixture.smtp.is_waiting().await;
            let id = fixture.entry(&subject).await.id;
            if action == "take back" {
                let draft = fixture.api().take_back(id).await.unwrap();
                fixture.smtp.go_on();
                fixture.others_are_sent().await;
                let (window, _) = fixture.api().open_draft(draft).await.unwrap();
                fixture.api().discard_composition(window).await.unwrap();
                assert_eq!(fixture.times_sent(&subject), 0, "{subject}");
            } else {
                let time = fixture.clock.now() + HOUR;
                fixture.api().action_schedule(id, time).await.unwrap();
                fixture.smtp.go_on();
                fixture.others_are_sent().await;
                assert_eq!(fixture.times_sent(&subject), 0, "{subject}");
                let entry = fixture.entry(&subject).await;
                assert_eq!(
                    (entry.state, entry.send_at),
                    (OutboxState::Scheduled, Some(time))
                );
                fixture.clock.turn(HOUR);
                fixture.is_sent(&subject).await;
                assert!(fixture.date_of(&subject) >= time);
            }
            fixture.is_done().await;
        }
    }

    fixture.schedule("leaving", HOUR).await;
    fixture.smtp.fail(SmtpStep::End, Fault::Delay(NEVER), 1);
    fixture.clock.turn(HOUR);
    fixture.smtp.is_waiting().await;
    let (api, id) = (fixture.api(), fixture.entry("leaving").await.id);
    let time = fixture.clock.now() + HOUR;
    let results = [
        api.action_schedule(id, time).await,
        api.action_send_now(id).await,
        api.action_retry_sending(id).await,
        api.take_back(id).await.map(|_| ()),
    ];
    for result in results {
        assert!(matches!(result, Err(Error::OutboxChanged)), "{result:?}");
    }
    fixture.smtp.go_on();
    fixture.is_done().await;
    assert_eq!(fixture.times_sent("leaving"), 1);
}

/// The same at random moments: an action either works completely or not at all.
#[tokio::test]
async fn whatever_happens_at_the_same_time_has_one_result() {
    let fixture = Fixture::new().await;
    let mut counts = [[0; 2]; 4];
    for round in 0..60 {
        let subject = format!("m{round}");
        fixture.schedule(&subject, HOUR).await;
        let id = fixture.entry(&subject).await.id;
        let action = round % 4;
        let slow = Duration::from_millis(3);
        fixture.smtp.fail(SmtpStep::Mail, Fault::Delay(slow), 1);
        fixture.clock.turn(HOUR);
        sleep(Duration::from_millis(fastrand::u64(0..60))).await;
        let time = fixture.clock.now() + HOUR;
        let api = fixture.api();
        let draft = match action {
            0 => api.take_back(id).await.map(Some),
            1 => api.action_schedule(id, time).await.map(|()| None),
            2 => api.action_send_now(id).await.map(|()| None),
            _ => api.action_retry_sending(id).await.map(|()| None),
        };
        let has_worked = draft.is_ok();
        counts[action][usize::from(has_worked)] += 1;
        if !has_worked {
            assert!(matches!(draft, Err(Error::OutboxChanged)), "{draft:?}");
        } else if action < 2 {
            fixture.others_are_sent().await;
            assert_eq!(fixture.times_sent(&subject), 0, "{subject}");
            if let Ok(Some(draft)) = draft {
                let outbox = fixture.outbox().await;
                assert!(outbox.iter().all(|entry| entry.subject != subject));
                let (window, _) = api.open_draft(draft).await.unwrap();
                api.discard_composition(window).await.unwrap();
            } else {
                fixture.clock.turn(HOUR);
            }
        }
        fixture
            .until("over", async || fixture.outbox().await.is_empty())
            .await;
        let expected = usize::from(action != 0 || !has_worked);
        assert_eq!(fixture.times_sent(&subject), expected, "{subject}");
    }
    fixture.is_done().await;
    println!("refused and done: {counts:?}");
}

#[tokio::test]
async fn what_would_go_wrong_is_found_out_before() {
    let fixture = Fixture::new().await;
    let api = fixture.api();
    let (now, picture) = (fixture.clock.now(), STANDARD.decode(PICTURE).unwrap());
    let window = api.open_composition(Some(fixture.account));
    let id = api.add_picture(window, picture.clone()).await.unwrap();
    let content = DraftContent {
        html: format!("<p>Text<img src=\"cid:{id}\"></p>"),
        ..fixture.content("one")
    };
    for time in [now - HOUR, now, i64::MIN] {
        let past = api
            .schedule_composition(window, content.clone(), time)
            .await;
        assert!(matches!(past, Err(Error::TimePassed)), "{past:?}");
    }
    let nobody = DraftContent {
        to: recipients(&[]),
        ..content.clone()
    };
    let nobody = api.schedule_composition(window, nobody, now + HOUR).await;
    assert!(matches!(nobody, Err(Error::NoRecipients)));
    let limit = async |size: Option<i64>| {
        let sql = "UPDATE accounts SET max_message_size = ?1";
        let set = fixture.store.write(move |tx| Ok(tx.execute(sql, [size])?));
        set.await.unwrap();
    };
    limit(Some(100)).await;
    let large = api
        .schedule_composition(window, content.clone(), now + HOUR)
        .await;
    assert!(matches!(large, Err(Error::MessageTooLarge)), "{large:?}");
    limit(None).await;

    // The file of the picture is gone.
    let files = fixture.files();
    assert_eq!(files.len(), 1);
    let hidden = files[0].with_extension("hidden");
    fs::rename(&files[0], &hidden).unwrap();
    let missing = api
        .schedule_composition(window, content.clone(), now + HOUR)
        .await;
    assert_eq!(missing.unwrap_err().code(), "store_failed");
    assert!(fixture.outbox().await.is_empty());
    fs::rename(&hidden, &files[0]).unwrap();

    // The window has gone on all the time. Afterwards, everything is in one file.
    let schedule = api.schedule_composition(window, content.clone(), now + HOUR);
    schedule.await.unwrap();
    assert!(api.query_composition(window).await.is_err(), "it is over");

    // It can be taken back with its picture.
    let id = fixture.entry("one").await.id;
    let draft = api.take_back(id).await.unwrap();
    let (window, _) = api.open_draft(draft).await.unwrap();
    let ComposeStart::Draft { content: again, .. } = api.query_composition(window).await.unwrap()
    else {
        panic!();
    };
    assert_eq!(*again, content);
    let schedule = api.schedule_composition(window, content, now + HOUR);
    schedule.await.unwrap();
    fixture.clock.turn(HOUR);
    fixture.is_done().await;
    let raw = &fixture.smtp.accepted()[0].message;
    assert!(String::from_utf8_lossy(raw).contains(&PICTURE[..60]));
    assert!(parse_content(raw).text.contains("Text"));
}

#[tokio::test]
async fn a_message_whose_file_is_gone_fails_and_can_be_written_again() {
    let fixture = Fixture::new().await;
    fixture.schedule("one", HOUR).await;
    fs::remove_file(&fixture.files()[0]).unwrap();
    let id = fixture.entry("one").await.id;
    let time = fixture.clock.now() + 2 * HOUR;
    let later = fixture.api().action_schedule(id, time).await;
    assert_eq!(later.unwrap_err().code(), "store_failed");
    fixture.clock.turn(HOUR);
    let entry = fixture.is(OutboxState::Failed).await;
    assert_eq!(entry.code.as_deref(), Some("store_failed"));
    assert!(!entry.may_have_arrived);
    let draft = fixture.api().take_back(entry.id).await.unwrap();
    let (window, _) = fixture.api().open_draft(draft).await.unwrap();
    let content = fixture.content("one");
    let send = fixture.api().send_composition(window, content);
    send.await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["one"]);
}

/// Until it is sent, nobody can change its draft or remove the account.
#[tokio::test]
async fn a_scheduled_message_is_protected_like_any_other() {
    let fixture = Fixture::new().await;
    fixture.schedule("one", 30 * DAY).await;
    let draft = fixture.listed(Role::Drafts).await[0].id;
    let open = fixture.api().open_draft(draft).await;
    assert!(matches!(open, Err(Error::DraftSending)), "{open:?}");
    let targets = Targets::Messages {
        ids: vec![draft],
        mailbox: None,
    };
    let delete = fixture.api().action_delete(targets, true).await;
    assert!(matches!(delete, Err(Error::DraftSending)), "{delete:?}");
    let remove = fixture.api().action_remove_account(fixture.account).await;
    assert!(matches!(remove, Err(Error::OutboxInUse)), "{remove:?}");

    let id = fixture.entry("one").await.id;
    fixture.api().take_back(id).await.unwrap();
    let remove = fixture.api().action_remove_account(fixture.account).await;
    remove.unwrap();
    assert!(fixture.files().is_empty());
    assert!(fixture.accepted().is_empty());
}

#[tokio::test]
async fn quitting_is_only_worth_a_question_if_something_is_due_soon() {
    let fixture = Fixture::new().await;
    let counts = async || {
        let api = fixture.api();
        let unsent = api.count_unsent().await.unwrap();
        (unsent, api.count_scheduled_soon().await.unwrap())
    };
    fixture.schedule("later", 2 * DAY).await;
    assert_eq!(counts().await, (0, 0));
    fixture.clock.turn(DAY + HOUR);
    assert_eq!(counts().await, (0, 1));
    fixture.smtp.fail(SmtpStep::End, Fault::Delay(NEVER), 1);
    fixture.clock.turn(DAY);
    fixture.smtp.is_waiting().await;
    assert_eq!(counts().await, (1, 0));
    assert!(fixture.api().is_sending().await.unwrap());
    fixture.smtp.go_on();
    fixture.is_done().await;
    assert_eq!(counts().await, (0, 0));
}

/// Without the password, nothing can be read, so nothing is sent.
#[tokio::test]
async fn messages_wait_while_the_data_is_locked() {
    for (subject, missed, is_sent) in [("in time", HOUR, true), ("too late", 2 * DAY, false)] {
        let mut fixture = Fixture::new().await;
        let (dir, secrets) = (fixture._dir.path().to_owned(), fixture.secrets.clone());
        let gate = Gate::new(dir.clone(), secrets.clone()).await.unwrap();
        let password = "a long password";
        let set = gate.set_password(&fixture.accounts, password.into());
        set.await.unwrap();
        fixture.schedule(subject, HOUR).await;
        fixture.kill();
        fixture.store.close();
        drop(gate);

        fixture.clock.turn(HOUR + missed);
        let gate = Gate::new(dir, secrets).await.unwrap();
        assert!(gate.protection().unwrap().locked && gate.vault().is_none());
        let unlock = gate.unlock(password.into(), async |vault| {
            let (store, accounts) = gate::open(vault, OAuthClients::default()).await?;
            compose::recover(&store).await?;
            (fixture.store, fixture.accounts) = (store, accounts);
            Ok(())
        });
        unlock.await.unwrap();
        assert!(fixture.accepted().is_empty());
        fixture.start();
        if is_sent {
            fixture.is_done().await;
        } else {
            let entry = fixture.is(OutboxState::Failed).await;
            assert_eq!(entry.code.as_deref(), Some("overdue"));
            fixture.others_are_sent().await;
        }
        assert_eq!(fixture.times_sent(subject), usize::from(is_sent));
    }
}
