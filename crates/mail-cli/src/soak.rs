//! Runs the engine for hours and regularly compares the accounts with their servers.
//!
//! The log has one JSON object per line. It only contains IDs, numbers and codes, never addresses,
//! subjects, names of folders or what servers write.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mail_engine::{
    AccountState, Accounts, Bodies, Connector, Engine, Error, Intervals, Result, Status, Statuses,
    Store, Sync,
};
use mail_proto::imap::Flags;
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

use crate::{
    audit::{Difference, Kind, Report, audit},
    samples::{FOLDER, sample},
};

/// Longer than the engine needs to look at every folder again.
const LATE: Duration = Duration::from_mins(25);
/// Without CONDSTORE, old flags are only compared every six hours.
const LATE_FLAGS: Duration = Duration::from_hours(7);
const AUDIT_TIMEOUT: Duration = Duration::from_mins(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(2);
/// How many messages of an account are downloaded after each comparison.
const DOWNLOADS: usize = 25;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub duration: Duration,
    /// The pause between two comparisons.
    pub interval: Duration,
    /// Whether to add a made-up message to the test folder of every account each time.
    pub feed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub audits: usize,
    /// Comparisons that failed, for example because there was no network.
    pub failed_audits: usize,
    /// Differences that did not go away in time.
    pub problems: usize,
    pub downloads: usize,
    pub failed_downloads: usize,
}

/// Where the results go.
#[derive(Clone)]
pub struct Log(Arc<Mutex<File>>);

impl Log {
    /// Starts a new file in `dir`.
    pub fn create(dir: &Path) -> io::Result<(Self, PathBuf)> {
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("soak-{}.jsonl", now().as_secs()));
        let file = File::options().append(true).create_new(true).open(&path)?;
        Ok((Self(Arc::new(Mutex::new(file))), path))
    }

    fn write(&self, event: &str, mut fields: Value) {
        fields["at"] = now().as_secs().into();
        fields["event"] = event.into();
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = writeln!(file, "{fields}") {
            eprintln!("cannot write the log: {error}");
        }
    }
}

fn now() -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default()
}

/// How long the differences of an account have been there.
#[derive(Default)]
struct Tracker {
    last_audit: Option<Duration>,
    ages: BTreeMap<Difference, Duration>,
    reported: BTreeSet<Difference>,
}

impl Tracker {
    /// Returns the differences that are too old now and were not returned before.
    ///
    /// `longest_gap` is how long ago the last comparison can be for the time in between to count.
    /// After a longer one the computer was asleep or offline, and the engine could do nothing.
    fn update(&mut self, now: Duration, longest_gap: Duration, report: &Report) -> Vec<Difference> {
        let gap = self.last_audit.map(|last| now.saturating_sub(last));
        self.last_audit = Some(now);
        let counts = gap.filter(|gap| *gap <= longest_gap);
        let ages = std::mem::take(&mut self.ages);
        for &difference in &report.differences {
            let age = match (ages.get(&difference), counts) {
                (Some(age), Some(gap)) => *age + gap,
                _ => Duration::ZERO,
            };
            self.ages.insert(difference, age);
        }
        let ages = &self.ages;
        self.reported.retain(|known| ages.contains_key(known));
        let limit = |kind| match kind {
            Kind::Flags if !report.has_condstore => LATE_FLAGS,
            _ => LATE,
        };
        let late = ages.iter().filter(|(d, age)| **age >= limit(d.kind));
        let late: Vec<_> = late.map(|(difference, _)| *difference).collect();
        late.into_iter()
            .filter(|difference| self.reported.insert(*difference))
            .collect()
    }
}

struct Soak<'a> {
    store: Arc<Store>,
    accounts: &'a Accounts,
    connector: Connector,
    bodies: Bodies,
    engine: Engine,
    options: Options,
    log: Log,
    trackers: BTreeMap<i64, Tracker>,
    /// Messages that were read, or could not be. They are not tried again.
    checked: BTreeSet<i64>,
    summary: Summary,
    round: u32,
}

/// Keeps the accounts in sync until the time is over or `stop` finishes.
pub async fn soak(
    store: Arc<Store>,
    accounts: &Accounts,
    connector: Connector,
    options: Options,
    log: Log,
    stop: impl Future<Output = ()>,
) -> Result<Summary> {
    let sync = Sync::new(Arc::clone(&store), accounts.clone(), connector.clone());
    let bodies = Bodies::new(Arc::clone(&store));
    let engine = Engine::start(accounts.clone(), sync, bodies.clone(), Intervals::default());
    log.write("started", json!({ "feed": options.feed }));
    let watcher = tokio::spawn(log_statuses(engine.statuses(), log.clone()));
    let mut soak = Soak {
        store,
        accounts,
        connector,
        bodies,
        engine,
        options,
        log: log.clone(),
        trackers: BTreeMap::new(),
        checked: BTreeSet::new(),
        summary: Summary::default(),
        round: 0,
    };
    let result = tokio::select! {
        result = soak.run() => result,
        () = stop => Ok(()),
    };
    watcher.abort();
    let summary = soak.summary;
    soak.engine.stop().await;
    log.write(
        "ended",
        json!({
            "audits": summary.audits,
            "failed_audits": summary.failed_audits,
            "problems": summary.problems,
            "downloads": summary.downloads,
            "failed_downloads": summary.failed_downloads,
            "error": result.as_ref().err().map(Error::code),
        }),
    );
    result.map(|()| summary)
}

async fn log_statuses(mut statuses: tokio::sync::watch::Receiver<Statuses>, log: Log) {
    let mut known = Statuses::new();
    loop {
        let current = statuses.borrow_and_update().clone();
        for (id, status) in &current {
            if known.get(id) != Some(status) {
                let (state, code) = match status {
                    Status::Syncing => ("syncing", None),
                    Status::UpToDate => ("up_to_date", None),
                    Status::Retrying(code) => ("retrying", Some(code)),
                    Status::LoginRequired => ("login_required", None),
                    Status::Failed(code) => ("failed", Some(code)),
                };
                let fields = json!({ "account": id, "state": state, "code": code });
                log.write("status", fields);
            }
        }
        known = current;
        if statuses.changed().await.is_err() {
            return;
        }
    }
}

impl Soak<'_> {
    async fn run(&mut self) -> Result<()> {
        let start = now();
        while now().saturating_sub(start) < self.options.duration {
            sleep(self.options.interval).await;
            self.round += 1;
            for account in self.accounts.list().await? {
                if account.state != AccountState::Active {
                    // The status is in the log already.
                    self.summary.failed_audits += 1;
                    continue;
                }
                self.check(account.id).await;
                self.download(account.id).await?;
                if self.options.feed {
                    self.feed(account.id).await;
                }
            }
        }
        Ok(())
    }

    async fn check(&mut self, account: i64) {
        let work = audit(&self.store, self.accounts, &self.connector, account);
        let report = match timeout(AUDIT_TIMEOUT, work).await {
            Ok(Ok(report)) => report,
            failed => {
                let code = failed.map_or("timed_out", |result| {
                    result.err().map_or("", |error| error.code())
                });
                self.summary.failed_audits += 1;
                let fields = json!({ "account": account, "code": code });
                self.log.write("audit_failed", fields);
                return;
            }
        };
        self.summary.audits += 1;
        self.log.write("audit", describe(account, &report));
        let longest_gap = self.options.interval * 3 / 2 + AUDIT_TIMEOUT;
        let tracker = self.trackers.entry(account).or_default();
        for late in tracker.update(now(), longest_gap, &report) {
            self.summary.problems += 1;
            self.log.write(
                "problem",
                json!({
                    "account": account,
                    "kind": format!("{:?}", late.kind),
                    "folder": late.folder,
                    "uid": late.uid,
                }),
            );
        }
    }

    /// Reads the newest messages that were not read yet. The engine downloads messages by itself,
    /// but this does not wait for it.
    async fn download(&mut self, account: i64) -> Result<()> {
        let read = self.store.read(move |tx| {
            let mut statement = tx.prepare(
                "SELECT id, body_state = 'missing', has_attachments FROM messages
                 WHERE account_id = ?1
                     AND EXISTS (SELECT 1 FROM placements WHERE message_id = messages.id)
                 ORDER BY received_at DESC, id DESC",
            )?;
            let rows = statement
                .query_map([account], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<mail_store::rusqlite::Result<Vec<(i64, bool, Option<bool>)>>>()?)
        });
        let mut messages = read.await?;
        let missing = messages.iter().filter(|(_, is_missing, _)| *is_missing);
        let fields = json!({ "account": account, "missing": missing.count() });
        self.log.write("bodies", fields);
        messages.retain(|(id, ..)| !self.checked.contains(id));
        messages.truncate(DOWNLOADS);
        for (id, is_missing, expects_files) in messages {
            let work = timeout(DOWNLOAD_TIMEOUT, async {
                self.engine.download(id).await?;
                self.bodies.open(id).await
            });
            let code = match work.await {
                Ok(Ok(Some(body))) => {
                    self.summary.downloads += 1;
                    self.checked.insert(id);
                    let has_files = body.attachments.iter().any(|file| !file.is_inline);
                    // Not an error: servers and the parser can see odd messages differently.
                    // Once a message was downloaded, the database only knows what the parser found.
                    if is_missing && expects_files.is_some_and(|expected| expected != has_files) {
                        let fields = json!({ "message": id, "found": has_files });
                        self.log.write("attachments_differ", fields);
                    }
                    continue;
                }
                Ok(Ok(None)) => "not_downloaded",
                Ok(Err(error)) => error.code(),
                Err(_) => "timed_out",
            };
            self.summary.failed_downloads += 1;
            let fields = json!({ "account": account, "message": id, "code": code });
            self.log.write("download_failed", fields);
            if code == "server_unreachable" || code == "server_unavailable" {
                // The others would fail too.
                break;
            }
            self.checked.insert(id);
        }
        Ok(())
    }

    async fn feed(&self, account: i64) {
        let run = format!("feed-{account}-{}", now().as_secs());
        let added = add_samples(self.accounts, &self.connector, account, &run, self.round, 1);
        match timeout(AUDIT_TIMEOUT, added).await {
            Ok(Ok(())) => self.log.write("fed", json!({ "account": account })),
            failed => {
                let error = failed.ok().and_then(Result::err);
                let code = error.map_or("timed_out", |error| error.code());
                let fields = json!({ "account": account, "code": code });
                self.log.write("feed_failed", fields);
            }
        }
    }
}

fn describe(account: i64, report: &Report) -> Value {
    json!({
        "account": account,
        "folders": report.folders,
        "incomplete": report.incomplete,
        "refused": report.refused,
        "on_server": report.on_server,
        "local": report.local,
        "largest": report.largest,
        "condstore": report.has_condstore,
        "waiting": report.waiting,
        "missing": report.count(Kind::Missing),
        "extra": report.count(Kind::Extra),
        "flags": report.count(Kind::Flags),
        "folders_differ": report.count(Kind::FolderMissing)
            + report.count(Kind::FolderExtra)
            + report.count(Kind::FolderReset),
    })
}

/// Adds made-up messages to the folder [`FOLDER`], which must exist, and to no other.
pub async fn add_samples(
    accounts: &Accounts,
    connector: &Connector,
    account: i64,
    run: &str,
    first: u32,
    count: u32,
) -> Result<()> {
    let mut connection = accounts.connect(account, connector).await?;
    let time = i64::try_from(now().as_secs()).unwrap_or_default();
    for number in first..first + count {
        let message = sample(run, number, time);
        connection
            .append(FOLDER, Flags::default(), None, &message.text)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_mins(30);

    fn report(kind: Kind, has_condstore: bool) -> Report {
        let difference = Difference {
            kind,
            folder: 1,
            uid: 5,
        };
        Report {
            has_condstore,
            differences: [difference].into(),
            ..Report::default()
        }
    }

    /// Compares at these minutes, and returns when a problem was reported.
    fn problems(report: &Report, minutes: &[u64]) -> Vec<u64> {
        let mut tracker = Tracker::default();
        let mut found = Vec::new();
        for &minute in minutes {
            let late = tracker.update(Duration::from_mins(minute), INTERVAL * 3 / 2, report);
            found.extend(late.iter().map(|_| minute));
        }
        found
    }

    #[test]
    fn differences_that_stay_are_reported_once() {
        let missing = report(Kind::Missing, false);
        assert_eq!(problems(&missing, &[0, 30, 60, 90]), [30]);
    }

    #[test]
    fn differences_that_go_away_start_again() {
        let mut tracker = Tracker::default();
        let missing = report(Kind::Missing, true);
        let mut update = |minute, report: &Report| {
            tracker.update(Duration::from_mins(minute), INTERVAL * 3 / 2, report)
        };
        assert!(update(0, &missing).is_empty());
        assert!(update(30, &Report::default()).is_empty());
        assert!(update(60, &missing).is_empty());
        assert_eq!(update(90, &missing).len(), 1);
    }

    #[test]
    fn time_without_comparisons_does_not_count() {
        let missing = report(Kind::Missing, true);
        assert_eq!(problems(&missing, &[0, 600, 630]), [630]);
    }

    #[test]
    fn old_flags_may_take_hours_without_condstore() {
        let minutes: Vec<_> = (0..20).map(|n| n * 30).collect();
        assert_eq!(problems(&report(Kind::Flags, true), &minutes), [30]);
        assert_eq!(problems(&report(Kind::Flags, false), &minutes), [420]);
    }
}
