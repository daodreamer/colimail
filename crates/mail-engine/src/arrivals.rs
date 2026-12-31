//! Tells the application about new messages. Which messages are new is decided when they are saved,
//! see [`mail_store::arrivals`].

use std::{
    collections::{HashMap, HashSet},
    fmt,
    future::pending,
    time::{Duration, SystemTime},
};

use mail_store::{
    Transaction, accounts,
    arrivals::{self as stored, Pending, Standing},
    messages,
};
use serde::Serialize;
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use tracing::{debug, warn};
use ts_rs::TS;

use crate::{
    Result,
    accounts::unix_seconds,
    api::{Api, Mailbox, Person, rows},
    preferences::Preferences,
};

/// A message that has just arrived in an inbox.
#[derive(Clone, PartialEq, Eq)]
pub struct NewMail {
    pub message_id: i64,
    pub account_id: i64,
    pub from: Option<Person>,
    pub subject: Option<String>,
}

/// Without the content, so that it cannot get into a log by accident.
impl fmt::Debug for NewMail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewMail")
            .field("message_id", &self.message_id)
            .finish_non_exhaustive()
    }
}

/// How new messages are put together. The defaults are for users, others are for tests.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// How long to wait for more after the first one.
    pub collect: Duration,
    /// How long after it was saved a message may wait for its text, if that decides whether it is a
    /// promotion. After that it is reported like any other.
    pub patience: Duration,
    /// The shortest time from the end of one notification to the next one.
    pub gap: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            collect: Duration::from_secs(3),
            patience: Duration::from_secs(10),
            gap: Duration::from_secs(30),
        }
    }
}

/// Decides when to report what. It gets the time from outside, and has none of its own.
struct Schedule {
    pace: Pace,
    /// No report before this.
    next: Instant,
    seen: HashMap<i64, Seen>,
}

/// The times of one message, which do not depend on later changes of the clock.
struct Seen {
    /// When it is collected.
    ready: Instant,
    /// When its text is no longer waited for.
    given_up: Instant,
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Nothing before something changes.
    Nothing,
    /// Look again at this time, or when something changes.
    Wait(Instant),
    /// Report everything that is ready, and these that are not.
    Report(HashSet<i64>),
}

impl Schedule {
    fn new(pace: Pace, now: Instant) -> Self {
        Self {
            pace,
            next: now,
            seen: HashMap::new(),
        }
    }

    /// `time` is the time of day in Unix seconds at `now`.
    fn plan(&mut self, pending: &[Pending], now: Instant, time: i64) -> Plan {
        let ids: HashSet<_> = pending.iter().map(|new| new.message_id).collect();
        self.seen.retain(|id, _| ids.contains(id));
        let pace = self.pace;
        let mut first = None;
        let mut given_up = HashSet::new();
        for new in pending {
            let seen = self.seen.entry(new.message_id).or_insert_with(|| {
                // It may have been saved before the last start. The clock may be wrong.
                let age = u64::try_from(time.saturating_sub(new.saved_at)).unwrap_or(0);
                let left = pace.patience.saturating_sub(Duration::from_secs(age));
                Seen {
                    ready: now + pace.collect,
                    given_up: now + left,
                }
            });
            let due = match new.standing {
                Standing::Ready => seen.ready,
                Standing::Unsorted => seen.ready.max(seen.given_up),
                Standing::Promotion => continue,
            };
            if new.standing == Standing::Unsorted && due <= now {
                given_up.insert(new.message_id);
            }
            first = Some(first.map_or(due, |first: Instant| first.min(due)));
        }
        match first.map(|first| first.max(self.next)) {
            None => Plan::Nothing,
            Some(due) if due <= now => Plan::Report(given_up),
            Some(due) => Plan::Wait(due),
        }
    }

    /// Call this after a report has reached the user, or the time that this takes would shorten the
    /// gap.
    fn reported(&mut self, now: Instant) {
        self.next = now + self.pace.gap;
    }
}

/// What the main window should show after a click on a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailTarget {
    /// The account whose inbox to open, or `null` for all inboxes.
    pub account_id: Option<i64>,
    /// The message to open there, if there is only one.
    pub message_id: Option<i64>,
}

impl MailTarget {
    pub fn of(mails: &[NewMail]) -> Self {
        let first = mails.first().map(|mail| mail.account_id);
        Self {
            account_id: first.filter(|id| mails.iter().all(|mail| mail.account_id == *id)),
            message_id: match mails {
                [mail] => Some(mail.message_id),
                _ => None,
            },
        }
    }
}

impl Api {
    /// Calls `send` with the messages that have arrived, several at once if they come shortly after
    /// each other. Every message is only reported once, also if this process ends before the user
    /// has seen it. Promotions are not reported while they are kept apart.
    ///
    /// Call this only once, in a tokio runtime. It ends with the engine. Keep it running while
    /// notifications are off, or everything would be reported later.
    pub fn arrivals(
        &self,
        pace: Pace,
        mut send: impl Fn(Vec<NewMail>) + Send + 'static,
    ) -> JoinHandle<()> {
        let this = self.clone();
        let changes = self.store().subscribe();
        let mut statuses = self.engine().statuses();
        tokio::spawn(async move {
            let mut schedule = Schedule::new(pace, Instant::now());
            loop {
                let wake = match this.report_arrivals(&mut schedule, &mut send).await {
                    Ok(wake) => wake,
                    Err(error) => {
                        warn!(%error, "cannot look for new messages");
                        Some(Instant::now() + pace.gap)
                    }
                };
                let wait = async {
                    match wake {
                        Some(time) => sleep_until(time).await,
                        None => pending().await,
                    }
                };
                tokio::select! {
                    _ = changes.next() => {}
                    () = wait => {}
                    _ = statuses.wait_for(|_| false) => return,
                }
            }
        })
    }

    /// Reports what is due. Returns when something else will be, if nothing changes until then.
    async fn report_arrivals(
        &self,
        schedule: &mut Schedule,
        send: &mut impl Fn(Vec<NewMail>),
    ) -> Result<Option<Instant>> {
        loop {
            let look = |tx: &Transaction<'_>| {
                let has_promotions = Preferences::read(tx)?.sort_promotions;
                stored::pending(tx, has_promotions)
            };
            let pending = self.store().read(look).await?;
            let is_promotion = |new: &Pending| new.standing == Standing::Promotion;
            let promotions = pending.iter().filter(|new| is_promotion(new)).count();
            if promotions > 0 {
                self.store().write(stored::dismiss_promotions).await?;
                debug!(messages = promotions, "new promotions are not reported");
            }
            let time = unix_seconds(SystemTime::now());
            match schedule.plan(&pending, Instant::now(), time) {
                Plan::Nothing => return Ok(None),
                Plan::Wait(time) => return Ok(Some(time)),
                Plan::Report(given_up) => {
                    let mails = self.take_arrivals(given_up).await?;
                    if !mails.is_empty() {
                        send(mails);
                        schedule.reported(Instant::now());
                    }
                }
            }
        }
    }

    async fn take_arrivals(&self, given_up: HashSet<i64>) -> Result<Vec<NewMail>> {
        let take = move |tx: &Transaction<'_>| {
            let has_promotions = Preferences::read(tx)?.sort_promotions;
            let arrivals = stored::take(tx, has_promotions, &given_up)?;
            Ok((arrivals, accounts::list(tx)?))
        };
        let (arrivals, accounts) = self.store().write(take).await?;
        let own: HashSet<_> = accounts
            .iter()
            .flat_map(|account| {
                [
                    account.email.to_lowercase(),
                    account.login_name().to_lowercase(),
                ]
            })
            .collect();
        let mails = arrivals.into_iter().map(|arrival| {
            let from: Option<Vec<Person>> = arrival
                .from_json
                .and_then(|json| serde_json::from_str(&json).ok());
            NewMail {
                message_id: arrival.message_id,
                account_id: arrival.account_id,
                from: from.and_then(|from| from.into_iter().next()),
                subject: arrival.subject,
            }
        });
        let is_own = |mail: &NewMail| {
            let from = mail.from.as_ref();
            from.is_some_and(|from| own.contains(&from.email.to_lowercase()))
        };
        Ok(mails.filter(|mail| !is_own(mail)).collect())
    }

    /// Where a message is in the list of a mailbox, or `None` if it is not there. In a list of
    /// conversations, that is the row of its conversation.
    pub async fn query_position(
        &self,
        mailbox: Mailbox,
        conversations: bool,
        message_id: i64,
    ) -> Result<Option<u32>> {
        let find = move |tx: &Transaction<'_>| {
            let folders = mailbox.folders(tx)?;
            messages::position(
                tx,
                &folders,
                mailbox.section(tx)?,
                rows(conversations),
                message_id,
            )
        };
        Ok(self.store().read(find).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When the messages were saved, in Unix seconds.
    const SAVED: i64 = 1_700_000_000;

    struct Clock(Instant);

    impl Clock {
        fn at(&self, seconds: u64) -> Instant {
            self.0 + Duration::from_secs(seconds)
        }
    }

    fn new(message_id: i64, standing: Standing) -> Pending {
        Pending {
            message_id,
            saved_at: SAVED,
            standing,
        }
    }

    fn start() -> (Clock, Schedule) {
        let clock = Clock(Instant::now());
        let schedule = Schedule::new(Pace::default(), clock.at(0));
        (clock, schedule)
    }

    fn report(ids: &[i64]) -> Plan {
        Plan::Report(ids.iter().copied().collect())
    }

    use Standing::{Promotion, Ready, Unsorted};

    #[test]
    fn what_has_to_wait_does_not_delay_the_others() {
        let (clock, mut schedule) = start();
        let both = [new(1, Unsorted), new(2, Ready)];
        let mut plan = |pending: &[Pending], seconds| {
            schedule.plan(pending, clock.at(seconds), SAVED + seconds.cast_signed())
        };
        assert_eq!(plan(&both, 0), Plan::Wait(clock.at(3)));
        assert_eq!(plan(&both, 2), Plan::Wait(clock.at(3)));
        // The other one is not among those that are given up.
        assert_eq!(plan(&both, 3), report(&[]));
        schedule.reported(clock.at(3));

        // The gap to the next report stays, also for what was given up long before its end.
        let mut plan = |pending: &[Pending], seconds| {
            schedule.plan(pending, clock.at(seconds), SAVED + seconds.cast_signed())
        };
        let left = [new(1, Unsorted)];
        assert_eq!(plan(&left, 4), Plan::Wait(clock.at(33)));
        assert_eq!(plan(&left, 32), Plan::Wait(clock.at(33)));
        assert_eq!(plan(&left, 33), report(&[1]));
        // Its text can still come in that time.
        assert_eq!(plan(&[new(1, Promotion)], 33), Plan::Nothing);
    }

    #[test]
    fn a_text_that_does_not_come_is_given_up_after_ten_seconds() {
        let (clock, mut schedule) = start();
        let mut plan = |standing, seconds: u64| {
            let now = clock.at(seconds);
            schedule.plan(&[new(1, standing)], now, SAVED + seconds.cast_signed())
        };
        for seconds in [0, 3, 9] {
            assert_eq!(plan(Unsorted, seconds), Plan::Wait(clock.at(10)));
        }
        assert_eq!(plan(Unsorted, 10), report(&[1]));
        assert_eq!(
            plan(Ready, 11),
            report(&[]),
            "at once when it is no promotion"
        );
    }

    #[test]
    fn what_turns_out_to_be_no_promotion_is_reported_like_any_other() {
        for sorted_at in [1, 3, 5] {
            let (clock, mut schedule) = start();
            schedule.plan(&[new(1, Unsorted)], clock.at(0), SAVED);
            let (now, time) = (clock.at(sorted_at), SAVED + sorted_at.cast_signed());
            let expected = if sorted_at < 3 {
                Plan::Wait(clock.at(3))
            } else {
                report(&[])
            };
            assert_eq!(schedule.plan(&[new(1, Ready)], now, time), expected);
        }
    }

    #[test]
    fn a_promotion_is_as_if_it_were_not_there() {
        let (clock, mut schedule) = start();
        let promotion = new(1, Promotion);
        assert_eq!(
            schedule.plan(&[promotion], clock.at(0), SAVED),
            Plan::Nothing
        );
        // It does not shorten the time to collect others.
        let pending = [promotion, new(2, Ready)];
        let plan = schedule.plan(&pending, clock.at(2), SAVED + 2);
        assert_eq!(plan, Plan::Wait(clock.at(5)));
    }

    /// The process may have ended before the report, or the computer was asleep.
    #[test]
    fn the_time_before_the_start_counts() {
        for (age, expected) in [(0, 10), (4, 6), (9, 3), (10, 3), (100_000, 3)] {
            let (clock, mut schedule) = start();
            let mut plan = |seconds: u64| {
                let time = SAVED + age + seconds.cast_signed();
                schedule.plan(&[new(1, Unsorted)], clock.at(seconds), time)
            };
            assert_eq!(plan(0), Plan::Wait(clock.at(expected)), "{age}");
            assert_eq!(plan(expected), report(&[1]), "{age}");
        }
        // Saved before there was a time.
        let (clock, mut schedule) = start();
        let old = Pending {
            saved_at: 0,
            ..new(1, Unsorted)
        };
        let plan = schedule.plan(&[old], clock.at(0), SAVED);
        assert_eq!(plan, Plan::Wait(clock.at(3)));
    }

    #[test]
    fn a_clock_that_is_changed_neither_delays_nor_hurries_a_report() {
        for changed in [-1_000_000, 1_000_000] {
            let (clock, mut schedule) = start();
            let pending = [new(1, Unsorted)];
            schedule.plan(&pending, clock.at(0), SAVED);
            let plan = schedule.plan(&pending, clock.at(5), SAVED + changed);
            assert_eq!(plan, Plan::Wait(clock.at(10)));
        }
        let (clock, mut schedule) = start();
        let plan = schedule.plan(&[new(1, Unsorted)], clock.at(0), i64::MIN);
        assert_eq!(plan, Plan::Wait(clock.at(10)), "never longer than that");
    }
}
