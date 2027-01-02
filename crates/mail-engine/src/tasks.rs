//! Keeps the accounts in sync for as long as the application runs.
//!
//! Every account has a task with up to three connections, and a fourth one to the outgoing server
//! while there are messages to send. The worker sends changes and does the sync. The watcher waits
//! in IDLE and only wakes the worker, so both can fail and recover independently. Without a
//! watcher, the worker asks for new mail regularly. The downloader gets whole messages when the
//! user opens them, and the others when nothing else is left to do.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    mem,
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use futures_util::FutureExt;
use mail_proto::{ErrorKind, imap::ImapSession};
use mail_store::{
    Error as StoreError, Transaction,
    bodies::BodyState,
    drafts::Sizes,
    emptying::Contents,
    habits::{self, Showing},
    moves::Outcome,
    operations::Flag,
    outbox,
    sorting::{self, Subject},
};
use tokio::{
    sync::{Notify, OnceCell, oneshot, watch},
    task::{AbortHandle, JoinHandle},
    time::{Instant, sleep, sleep_until, timeout},
};
use tracing::{debug, info, warn};

use crate::{
    Accounts, Bodies, Error, Result, Sync,
    api::Mailbox,
    bodies::{Downloader, Reason, blocking},
    sender::{Progress, Sender},
    sorting::{keep_sorting, sort_older, sort_planned},
    sync::{Pushed, Run, Step, Way},
    undo::{History, UndoKind, Undoable, Undone},
};

/// How long the downloader stays connected, in case the user opens another message.
const DOWNLOADER_IDLE: Duration = Duration::from_mins(5);
/// Downloads of this size are given up if nobody waits for them. Smaller ones are faster than
/// connecting again.
const LARGE_MESSAGE: u32 = 1 << 20;
/// How long a message is left alone after it could not be downloaded ahead of time. Some never
/// work, and must not keep the others waiting.
const AHEAD_AGAIN: Duration = Duration::from_hours(1);
/// How long a download waits for the task of its account, right after the start.
const START_TIMEOUT: Duration = Duration::from_secs(10);
const CLEANING_INTERVAL: Duration = Duration::from_hours(1);
/// Between two parts of counting the people in older messages.
const COUNTING_PAUSE: Duration = Duration::from_millis(100);
/// How many messages are changed at once, so that other writes do not have to wait long.
const CHANGE_BATCH: usize = 1000;

/// How often things happen. The defaults are for real servers, others are for tests.
#[derive(Clone, Copy, Debug)]
pub struct Intervals {
    /// How long one IDLE command lasts. Servers may end a session after 30 minutes.
    pub idle: Duration,
    /// How often the inbox is checked while the server does not report changes.
    pub poll: Duration,
    /// How often all folders are checked. Also the pause after errors that retrying hardly helps.
    pub pass: Duration,
    /// The pause after the first failure. It doubles with every further one.
    pub retry_first: Duration,
    pub retry_max: Duration,
    /// The pause before every message that is downloaded ahead of time. It leaves room for
    /// everything else.
    pub ahead: Duration,
    /// How often the clock is checked to find out whether the computer was asleep.
    pub clock: Duration,
    /// How often the clock is checked while messages wait for their time. Timers alone would be
    /// late after the computer was asleep or the clock was set.
    pub schedule: Duration,
}

impl Default for Intervals {
    fn default() -> Self {
        Self {
            idle: Duration::from_mins(25),
            poll: Duration::from_mins(2),
            pass: Duration::from_mins(10),
            retry_first: Duration::from_secs(1),
            retry_max: Duration::from_mins(5),
            ahead: Duration::from_millis(50),
            clock: Duration::from_secs(10),
            schedule: Duration::from_secs(30),
        }
    }
}

/// What an account is doing, for the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Older messages may still be missing.
    Syncing,
    UpToDate,
    /// The server cannot be reached at the moment. Contains [`Error::code`].
    Retrying(&'static str),
    /// Nothing happens until the user logs in again.
    LoginRequired,
    /// Something is wrong that will probably not go away by itself. Contains [`Error::code`].
    Failed(&'static str),
}

pub type Statuses = BTreeMap<i64, Status>;

/// Keeps all accounts in sync until it is stopped or dropped. Accounts that are added or removed
/// later are noticed.
pub struct Engine {
    sync: Sync,
    bodies: Bodies,
    signals: SignalMap,
    statuses: watch::Receiver<Statuses>,
    stop: watch::Sender<bool>,
    /// `None` after it has ended.
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    abort: AbortHandle,
    history: tokio::sync::Mutex<History>,
    /// What the user was asked last, see [`Engine::ask_read_all`] and [`Engine::ask_empty`].
    question: Mutex<Question>,
}

/// Which messages the user is asked about. There can be too many to send them to the interface and
/// back, and new ones must not be among them.
#[derive(Default)]
struct Question {
    id: i64,
    /// `None` after the user has agreed.
    about: Option<About>,
}

#[derive(Clone)]
enum About {
    /// Messages.
    Reading(Mailbox, Vec<i64>),
    Emptying(Contents),
}

type SignalMap = Arc<Mutex<HashMap<i64, Arc<Signals>>>>;

impl Engine {
    /// Must be called in a tokio runtime. Do not use [`Sync::run`] for the same accounts meanwhile.
    pub fn start(accounts: Accounts, sync: Sync, bodies: Bodies, intervals: Intervals) -> Self {
        let (statuses, status_receiver) = watch::channel(Statuses::new());
        let (stop, stopping) = watch::channel(false);
        let signals = SignalMap::default();
        let supervisor = Supervisor {
            accounts,
            sync: sync.clone(),
            bodies: bodies.clone(),
            intervals,
            statuses,
            signals: Arc::clone(&signals),
            running: HashMap::new(),
            may_send: Arc::default(),
        };
        let task = tokio::spawn(supervisor.run(stopping));
        // What was not done when the last process ended.
        tokio::spawn(read_planned(sync.clone(), Arc::clone(&signals)));
        tokio::spawn(empty_planned(sync.clone(), Arc::clone(&signals)));
        Self {
            sync,
            bodies,
            signals,
            statuses: status_receiver,
            stop,
            abort: task.abort_handle(),
            task: Some(task).into(),
            history: tokio::sync::Mutex::default(),
            question: Mutex::default(),
        }
    }

    pub fn statuses(&self) -> watch::Receiver<Statuses> {
        self.statuses.clone()
    }

    /// Checks all folders of an account immediately, also if it is waiting to try again.
    pub fn sync_now(&self, account_id: i64) {
        if let Some(signals) = lock(&self.signals).get(&account_id) {
            signals.request_pass();
        }
    }

    /// Changes a flag of messages, in all folders that they are in. This only writes to the
    /// database. The server gets the change as soon as it can be reached, also after a restart. If
    /// it does not accept it, the change is undone and listed in
    /// [`failures`](mail_store::operations::failures).
    pub async fn set_flag(&self, messages: &[i64], flag: Flag, value: bool) -> Result<()> {
        for messages in messages.chunks(CHANGE_BATCH) {
            let accounts = self.sync.set_flag(messages.to_vec(), flag, value).await?;
            self.push(accounts);
        }
        Ok(())
    }

    /// Finds out what [`Self::read_all`] would do. Returns the ID of the question, and how many
    /// messages are unread. It can only be answered until the next one.
    pub async fn ask_read_all(&self, mailbox: Mailbox) -> Result<(i64, u32)> {
        let unread = self.sync.unread(mailbox).await?;
        Ok((
            self.ask(About::Reading(mailbox, unread.messages)),
            unread.count,
        ))
    }

    fn ask(&self, about: About) -> i64 {
        let mut question = lock(&self.question);
        question.id += 1;
        question.about = Some(about);
        question.id
    }

    /// What a question was about, unless there was another one since then or it was answered.
    fn asked(&self, question: i64) -> Result<About> {
        let last = lock(&self.question);
        let about = (last.id == question).then(|| last.about.clone()).flatten();
        about.ok_or(Error::Cancelled)
    }

    /// Only call this when the answer is saved, so that the user can try again if that fails.
    fn answered(&self, question: i64) {
        let mut last = lock(&self.question);
        if last.id == question {
            last.about = None;
        }
    }

    /// Marks the messages as read that this question was about, as far as they are still unread
    /// there. Otherwise like [`Self::set_flag`]. It returns once that is certain to happen, even if
    /// the process ends. Marking many takes a while.
    pub async fn read_all(&self, question: i64) -> Result<()> {
        let About::Reading(mailbox, messages) = self.asked(question)? else {
            return Err(Error::Cancelled);
        };
        self.sync.plan_reading(mailbox, messages).await?;
        self.answered(question);
        tokio::spawn(read_planned(self.sync.clone(), Arc::clone(&self.signals)));
        Ok(())
    }

    /// Finds out what [`Self::empty`] would delete from the trash or a junk folder. Returns the ID
    /// of the question with it. It can only be answered until the next one.
    pub async fn ask_empty(&self, folder_id: i64) -> Result<(i64, Contents)> {
        let contents = self.sync.contents(folder_id).await?;
        Ok((self.ask(About::Emptying(contents.clone())), contents))
    }

    /// Deletes the messages for good that this question was about, as far as they are still there.
    /// It returns once that is certain to happen, like [`Self::read_all`].
    pub async fn empty(&self, question: i64) -> Result<()> {
        let About::Emptying(contents) = self.asked(question)? else {
            return Err(Error::Cancelled);
        };
        self.sync.plan_emptying(contents).await?;
        self.answered(question);
        tokio::spawn(empty_planned(self.sync.clone(), Arc::clone(&self.signals)));
        Ok(())
    }

    /// Moves messages to another folder of their account. `within` are the folders that the user is
    /// looking at: a message that is also somewhere else stays there. Otherwise like
    /// [`Self::set_flag`].
    pub async fn move_to(&self, messages: &[i64], within: &[i64], folder: i64) -> Result<()> {
        self.relocate(messages, within, Way::To(folder)).await
    }

    /// Moves messages to the archive of their account.
    pub async fn archive(&self, messages: &[i64], within: &[i64]) -> Result<()> {
        self.relocate(messages, within, Way::Archive).await
    }

    /// Moves messages to the junk folder of their account, or those that are there to its inbox.
    pub async fn junk(&self, messages: &[i64], within: &[i64], is_junk: bool) -> Result<()> {
        self.relocate(messages, within, Way::Junk { is_junk }).await
    }

    /// Moves messages to the trash of their account. Those that are in the trash, or in an account
    /// without one, are only deleted if the user has confirmed that they are gone `for_good`.
    pub async fn delete(&self, messages: &[i64], within: &[i64], for_good: bool) -> Result<()> {
        self.relocate(messages, within, Way::Delete { for_good })
            .await
    }

    async fn relocate(&self, messages: &[i64], within: &[i64], way: Way) -> Result<()> {
        // Whoever undoes this meanwhile means all of it.
        let mut history = self.history.lock().await;
        let mut all = Outcome::default();
        let mut result = Ok(());
        for messages in messages.chunks(CHANGE_BATCH) {
            let relocate = self.sync.relocate(messages.to_vec(), within.to_vec(), way);
            match relocate.await {
                Ok(outcome) => {
                    self.push(outcome.accounts.iter().copied());
                    all.merge(outcome);
                }
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        // Also what worked before something went wrong.
        history.add(way.into(), std::mem::take(&mut all.origins));
        result?;
        if all.open_drafts > 0 {
            return Err(Error::DraftOpen);
        }
        if all.sending_drafts > 0 {
            return Err(Error::DraftSending);
        }
        if all.unsent_drafts > 0 {
            return Err(Error::DraftUnsent);
        }
        if all.impossible > 0 {
            return Err(match way {
                Way::Archive => Error::NoArchive,
                Way::Junk { is_junk: true } => Error::NoJunk,
                Way::To(_) | Way::Junk { .. } | Way::Delete { .. } => Error::FolderUnavailable,
            });
        }
        Ok(())
    }

    /// Puts messages among the promotions or in the inbox, and what else these senders want to sell
    /// soon after this returns. That is certain to happen, even if the process ends.
    pub(crate) async fn sort(&self, subject: Subject, is_promotion: bool) -> Result<()> {
        let mut history = self.history.lock().await;
        let mut corrections = Vec::new();
        let mut result = Ok(());
        let mut senders = subject.senders;
        for messages in subject.messages.chunks(CHANGE_BATCH) {
            let (messages, senders) = (messages.to_vec(), mem::take(&mut senders));
            let correct =
                move |tx: &Transaction<'_>| sorting::correct(tx, &messages, &senders, is_promotion);
            match self.sync.store().write(correct).await {
                Ok(correction) => corrections.push(correction),
                Err(error) => {
                    result = Err(error.into());
                    break;
                }
            }
        }
        let kind = if is_promotion {
            UndoKind::Promotion
        } else {
            UndoKind::NotPromotion
        };
        // Also what worked before something went wrong.
        history.add_corrections(kind, corrections);
        tokio::spawn(sort_planned(Arc::clone(self.sync.store())));
        result
    }

    /// Records for how long the user has seen a message.
    pub(crate) async fn shown(&self, message_id: i64, showing: Showing) -> Result<()> {
        let store = self.sync.store();
        store
            .write(move |tx| habits::shown(tx, message_id, showing))
            .await?;
        // This changes nothing that is shown, so `keep_sorting` does not notice.
        if store.read(sorting::is_planned).await? {
            tokio::spawn(sort_planned(Arc::clone(store)));
        }
        Ok(())
    }

    /// What [`Self::undo`] would undo.
    pub async fn undoable(&self) -> Option<Undoable> {
        self.history.lock().await.last()
    }

    /// Takes back one of the latest moves, archivings and deletions, or the last one without an ID.
    /// Like those, this only writes to the database. Returns `None` if there is nothing to undo. If
    /// the server was just told, this only follows once the result of the first change is known.
    pub async fn undo(&self, id: Option<i64>) -> Result<Option<Undone>> {
        let mut history = self.history.lock().await;
        let Some(mut step) = history.take(id) else {
            return Ok(None);
        };
        let mut undone = Undone {
            kind: step.kind,
            messages: Vec::new(),
            left: 0,
        };
        while !step.origins.is_empty() {
            let first = step.origins.len().saturating_sub(CHANGE_BATCH);
            let origins = step.origins[first..].to_vec();
            match self.sync.undo(origins).await {
                Ok(part) => {
                    self.push(part.accounts);
                    undone.messages.extend(part.messages);
                    undone.left += part.left;
                    step.origins.truncate(first);
                }
                Err(error) => {
                    // The rest can be tried again.
                    history.put_back(step);
                    return Err(error);
                }
            }
        }
        let is_correction = !step.corrections.is_empty();
        while let Some(correction) = step.corrections.last().cloned() {
            let all = correction.messages();
            let take_back = move |tx: &Transaction<'_>| sorting::take_back(tx, &correction);
            match self.sync.store().write(take_back).await {
                Ok(messages) => {
                    undone.left += u32::try_from(all - messages.len()).unwrap_or(u32::MAX);
                    undone.messages.extend(messages);
                    step.corrections.pop();
                }
                Err(error) => {
                    history.put_back(step);
                    return Err(error.into());
                }
            }
        }
        if is_correction {
            tokio::spawn(sort_planned(Arc::clone(self.sync.store())));
        }
        Ok(Some(undone))
    }

    /// Creates a folder in another one, or at the top, and returns its ID. Messages can be moved to
    /// it at once. If the server does not accept it, it disappears again, which is listed in
    /// [`failures`](mail_store::folder_changes::failures).
    pub async fn create_folder(
        &self,
        account_id: i64,
        parent: Option<i64>,
        name: &str,
    ) -> Result<i64> {
        let create = self.sync.create_folder(account_id, parent, name.to_owned());
        let id = create.await?;
        self.push([account_id]);
        Ok(id)
    }

    /// Gives a folder another name. It stays where it is.
    pub async fn rename_folder(&self, id: i64, name: &str) -> Result<()> {
        let account_id = self.sync.rename_folder(id, name.to_owned()).await?;
        self.push([account_id]);
        Ok(())
    }

    /// Moves a folder with everything in it into another one, or to the top.
    pub async fn relocate_folder(&self, id: i64, parent: Option<i64>) -> Result<()> {
        let account_id = self.sync.relocate_folder(id, parent).await?;
        self.push([account_id]);
        Ok(())
    }

    /// Deletes a folder with those in it. Its messages move to the trash. If there is none, they
    /// are gone `for_good`, which the user must have confirmed.
    pub async fn delete_folder(&self, id: i64, for_good: bool) -> Result<()> {
        let account_id = self.sync.delete_folder(id, for_good).await?;
        self.push([account_id]);
        Ok(())
    }

    /// Tries a change again that failed, whether of messages or of a folder.
    pub async fn retry(&self, id: i64) -> Result<()> {
        self.push(self.sync.retry(id).await?);
        Ok(())
    }

    /// The time of day, in Unix seconds.
    pub(crate) fn now(&self) -> i64 {
        self.sync.wall_clock().now()
    }

    /// Sends what is in the outbox of an account, also if it is waiting to try again.
    pub(crate) fn send(&self, account_id: i64) {
        if let Some(signals) = lock(&self.signals).get(&account_id) {
            signals.outgoing.notify_one();
        }
    }

    /// Whether a draft with these files is only uploaded after its window was closed.
    pub(crate) fn is_large_draft(&self, sizes: &Sizes) -> bool {
        self.sync.pace().is_large(sizes)
    }

    pub(crate) fn push(&self, accounts: impl IntoIterator<Item = i64>) {
        push(&self.signals, accounts);
    }

    /// Downloads a whole message, so that [`Bodies::open`] can read it. Returns at once if that has
    /// already happened.
    ///
    /// This waits for the server, so the interface must not. It fails as soon as the server cannot
    /// be reached. Dropping the future gives the download up, unless it is almost done. The latest
    /// request comes first, because that is what the user is looking at.
    pub async fn download(&self, message_id: i64) -> Result<()> {
        let source = self.bodies.source(message_id).await?;
        if source.state == BodyState::Downloaded {
            return Ok(());
        }
        let id = source.account_id;
        let mut statuses = self.statuses();
        let is_running = statuses.wait_for(|statuses| statuses.contains_key(&id));
        if !matches!(timeout(START_TIMEOUT, is_running).await, Ok(Ok(_))) {
            return Err(Error::AccountNotFound);
        }
        let (reply, result) = oneshot::channel();
        let signals = lock(&self.signals).get(&id).cloned();
        signals.ok_or(Error::AccountNotFound)?.download(Request {
            message_id,
            is_large: source.size >= LARGE_MESSAGE,
            reply,
        });
        // The task only ends early with its account or the engine.
        result.await.unwrap_or(Err(Error::ShuttingDown))
    }

    /// Connects all accounts again and checks them. Call this when the network has changed, because
    /// old connections may be dead without a sign. The engine does this by itself after the
    /// computer was asleep.
    pub fn reconnect(&self) {
        reconnect(&self.signals);
    }

    /// The same for one account, after its settings have changed. This also ends the pause after an
    /// error.
    pub fn reconnect_account(&self, account_id: i64) {
        if let Some(signals) = lock(&self.signals).get(&account_id) {
            signals.reconnect.send_replace(());
        }
    }

    /// Ends all tasks. Work that is already on its way into the database is still completed.
    pub async fn stop(&self) {
        self.stop.send_replace(true);
        if let Some(task) = self.task.lock().await.take() {
            // An error means that it has ended as well.
            let _ = task.await;
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn push(signals: &SignalMap, accounts: impl IntoIterator<Item = i64>) {
    for account_id in accounts {
        // Without a task, the change is found when that starts.
        if let Some(signals) = lock(signals).get(&account_id) {
            signals.push();
        }
    }
}

/// Marks the messages as read that [`Engine::read_all`] has planned. Other writes get their turn
/// after each part. Several of these at a time do no harm.
async fn read_planned(sync: Sync, signals: SignalMap) {
    loop {
        match sync.read_more().await {
            Ok(Some(accounts)) => push(&signals, accounts),
            Ok(None) => return,
            Err(Error::Store(StoreError::Closed)) => return,
            Err(error) => {
                // The rest is still planned, and is done after the next start.
                warn!(%error, "cannot mark messages as read");
                return;
            }
        }
    }
}

/// The same for deleting the messages that [`Engine::empty`] has planned.
async fn empty_planned(sync: Sync, signals: SignalMap) {
    loop {
        match sync.empty_more().await {
            Ok(Some(accounts)) => {
                for account_id in accounts {
                    if let Some(signals) = lock(&signals).get(&account_id) {
                        signals.push_later();
                    }
                }
            }
            Ok(None) => return,
            Err(Error::Store(StoreError::Closed)) => return,
            Err(error) => {
                warn!(%error, "cannot empty a folder");
                return;
            }
        }
    }
}

fn reconnect(signals: &SignalMap) {
    for signals in lock(signals).values() {
        signals.reconnect.send_replace(());
    }
}

/// Starts and stops the tasks of the accounts.
struct Supervisor {
    accounts: Accounts,
    sync: Sync,
    bodies: Bodies,
    intervals: Intervals,
    statuses: watch::Sender<Statuses>,
    signals: SignalMap,
    running: HashMap<i64, Running>,
    may_send: Arc<OnceCell<File>>,
}

/// A task that ends when this is dropped.
struct Running(JoinHandle<()>);

impl Running {
    /// Also waits until the task has ended.
    async fn end(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Supervisor {
    async fn run(mut self, mut stopping: watch::Receiver<bool>) {
        let mut changes = self.accounts.changes();
        let cleaning = clean_regularly(self.bodies.clone(), self.accounts.changes());
        let cleaning = Running(tokio::spawn(cleaning));
        let counting = Running(tokio::spawn(count_people(self.sync.clone())));
        let sorting = sort_older(Arc::clone(self.sync.store()), self.statuses.subscribe());
        let sorting = Running(tokio::spawn(sorting));
        let learning = Running(tokio::spawn(keep_sorting(Arc::clone(self.sync.store()))));
        let mut clock = Clock(SystemTime::now());
        let mut is_outdated = true;
        loop {
            // Account tasks handle their errors and panics, so this is only a safety net.
            is_outdated |= self.running.values().any(|task| task.0.is_finished());
            if is_outdated {
                match self.update().await {
                    Ok(()) => is_outdated = false,
                    Err(error) => warn!(%error, "cannot list the accounts"),
                }
            }
            tokio::select! {
                _ = stopping.wait_for(|stop| *stop) => break,
                // The sender lives as long as `self.accounts`.
                _ = changes.changed() => is_outdated = true,
                () = sleep(self.intervals.clock) => {}
            }
            if clock.has_jumped(SystemTime::now(), self.intervals.clock) {
                info!("the computer was asleep");
                reconnect(&self.signals);
            }
        }
        cleaning.end().await;
        counting.end().await;
        sorting.end().await;
        learning.end().await;
        for (_, task) in self.running.drain() {
            task.end().await;
        }
    }

    async fn update(&mut self) -> Result<()> {
        let accounts = self.accounts.list().await?;
        let ids: Vec<_> = accounts.iter().map(|account| account.id).collect();
        let mut over = Vec::new();
        for (id, task) in &self.running {
            if !ids.contains(id) || task.0.is_finished() {
                over.push(*id);
            }
        }
        for id in over {
            lock(&self.signals).remove(&id);
            if let Some(task) = self.running.remove(&id) {
                // It cannot change the status after this.
                task.end().await;
            }
            self.statuses.send_modify(|statuses| {
                statuses.remove(&id);
            });
        }
        for id in ids {
            if self.running.contains_key(&id) {
                continue;
            }
            let signals = Arc::new(Signals::default());
            lock(&self.signals).insert(id, Arc::clone(&signals));
            let task = AccountTask {
                id,
                accounts: self.accounts.clone(),
                sync: self.sync.clone(),
                bodies: self.bodies.clone(),
                intervals: self.intervals,
                statuses: self.statuses.clone(),
                signals,
                all_signals: Arc::clone(&self.signals),
                may_send: Arc::clone(&self.may_send),
            };
            self.running.insert(id, Running(tokio::spawn(task.run())));
        }
        Ok(())
    }
}

/// Deletes unused files.
async fn clean_regularly(bodies: Bodies, mut accounts: watch::Receiver<()>) {
    loop {
        let result = async {
            bodies.clean().await?;
            bodies.sweep().await
        };
        if let Err(error) = result.await {
            warn!(%error, "cannot clean up downloaded messages");
        }
        // The messages of an account that was removed should not stay on the disk.
        let _ = timeout(CLEANING_INTERVAL, accounts.changed()).await;
    }
}

/// Counts the people in messages that were not counted yet, without keeping anything else waiting
/// for long.
async fn count_people(sync: Sync) {
    loop {
        match sync.count_people().await {
            Ok(true) => sleep(COUNTING_PAUSE).await,
            Ok(false) => return,
            Err(error) => {
                warn!(%error, "cannot count the people in older messages");
                sleep(CLEANING_INTERVAL).await;
            }
        }
    }
}

/// A message that somebody waits for.
struct Request {
    message_id: i64,
    is_large: bool,
    reply: oneshot::Sender<Result<()>>,
}

/// Notices when the computer was asleep. Timers may stop then, depending on the operating system,
/// but the time of day always jumps.
struct Clock(SystemTime);

impl Clock {
    /// Call this at least every `interval`.
    fn has_jumped(&mut self, now: SystemTime, interval: Duration) -> bool {
        // If the clock was set back, there is nothing to compare with.
        let elapsed = now.duration_since(self.0).unwrap_or_default();
        self.0 = now;
        elapsed > interval * 3
    }
}

/// How the parts of an account task and the rest of the engine talk to each other.
#[derive(Default)]
struct Signals {
    /// The inbox may have changed.
    inbox: AtomicBool,
    /// All folders should be checked.
    pass: AtomicBool,
    /// The user has changed something.
    changed: AtomicBool,
    /// There is something to send that everything else may come before.
    can_send: AtomicBool,
    /// The watcher would report changes of the inbox.
    is_watched: AtomicBool,
    /// Wakes the worker after one of the above has changed.
    work: Notify,
    /// The server supports IDLE.
    can_idle: watch::Sender<bool>,
    /// The messages to download, the latest request last.
    requests: Mutex<Vec<Request>>,
    requested: Notify,
    /// The worker has nothing left to do, so there may be new messages to download.
    synced: watch::Sender<()>,
    /// There may be new messages whose text decides whether the user is told about them.
    arrived: Notify,
    /// There may be a message to send, or a server may be reachable again.
    outgoing: Notify,
    /// All connections have to be replaced.
    reconnect: watch::Sender<()>,
}

impl Signals {
    fn check_inbox(&self) {
        self.inbox.store(true, Ordering::Release);
        self.work.notify_one();
    }

    fn request_pass(&self) {
        self.pass.store(true, Ordering::Release);
        self.work.notify_one();
    }

    fn push(&self) {
        self.changed.store(true, Ordering::Release);
        self.work.notify_one();
    }

    /// Like [`Self::push`], but for what gives way. There can be many of these in a row.
    fn push_later(&self) {
        self.can_send.store(true, Ordering::Release);
        self.work.notify_one();
    }

    /// Whether it is the turn of sending changes. `gives_way` lets something else go before those
    /// that can wait, once. What the user has just done never waits.
    fn takes_push(&self, is_due: bool, gives_way: &mut bool) -> bool {
        let is_urgent = self.changed.swap(false, Ordering::AcqRel);
        is_urgent || (is_due && !mem::take(gives_way))
    }

    fn download(&self, request: Request) {
        lock(&self.requests).push(request);
        self.requested.notify_one();
    }

    /// Waits until a message other than this one is requested.
    async fn other_requested(&self, message_id: i64) {
        let is_other = |request: &Request| request.message_id != message_id;
        while !lock(&self.requests).iter().any(is_other) {
            self.requested.notified().await;
        }
    }

    fn set_can_idle(&self, can_idle: bool) {
        self.can_idle
            .send_if_modified(|old| mem::replace(old, can_idle) != can_idle);
    }

    fn is_work_requested(&self) -> bool {
        [&self.inbox, &self.pass, &self.changed]
            .iter()
            .any(|signal| signal.load(Ordering::Acquire))
    }
}

/// Growing pauses between attempts. They are random, so that not all clients of a server come back
/// at the same moment.
struct Backoff {
    first: Duration,
    max: Duration,
    failures: u32,
    last: Instant,
}

impl Backoff {
    fn new(intervals: &Intervals) -> Self {
        Self {
            first: intervals.retry_first,
            max: intervals.retry_max,
            failures: 0,
            last: Instant::now(),
        }
    }

    fn reset(&mut self) {
        self.failures = 0;
    }

    fn next(&mut self) -> Duration {
        // Completing the history can take hours. Failures that are far apart are unrelated.
        if self.last.elapsed() > self.max * 2 {
            self.reset();
        }
        let delay = self.first.saturating_mul(1 << self.failures.min(20));
        self.failures += 1;
        self.last = Instant::now();
        delay.min(self.max).mul_f64(0.5 + fastrand::f64() / 2.0)
    }
}

/// When to download the next message that nobody has asked for.
struct Ahead {
    pause: Duration,
    next: Instant,
    /// Nothing was left to download after the last sync.
    is_done: bool,
    /// Some new messages may have to be downloaded at once.
    is_urgent: bool,
    backoff: Backoff,
    failed: HashMap<i64, Instant>,
}

impl Ahead {
    fn new(intervals: &Intervals) -> Self {
        Self {
            pause: intervals.ahead,
            next: Instant::now() + intervals.ahead,
            is_done: false,
            is_urgent: false,
            backoff: Backoff::new(intervals),
            failed: HashMap::new(),
        }
    }

    /// The messages that failed not long ago.
    fn excluded(&mut self) -> HashSet<i64> {
        self.failed.retain(|_, time| time.elapsed() < AHEAD_AGAIN);
        self.failed.keys().copied().collect()
    }

    fn succeeded(&mut self) {
        self.backoff.reset();
        self.next = Instant::now() + self.pause;
    }

    fn failed(&mut self, message_id: i64, error: &Error) {
        // The others would fail too until the user logs in again.
        if error.kind() != ErrorKind::LoginRequired {
            self.failed.insert(message_id, Instant::now());
        }
        // Without the server, it is no use to go on until the worker has reached it again.
        if error.kind() != ErrorKind::Permanent {
            self.is_urgent = false;
        }
        let pause = match error {
            // It was moved or deleted. The server is fine.
            Error::MessageNotFound => self.pause,
            // It may also be the server that refuses everything, for example above a quota.
            _ => self.pause.max(self.backoff.next()),
        };
        self.next = Instant::now() + pause;
    }

    /// There are new connections, so what failed before says nothing.
    fn restart(&mut self) {
        self.backoff.reset();
        self.failed.clear();
        self.is_done = false;
        self.next = Instant::now() + self.pause;
    }
}

struct AccountTask {
    id: i64,
    accounts: Accounts,
    sync: Sync,
    bodies: Bodies,
    intervals: Intervals,
    statuses: watch::Sender<Statuses>,
    signals: Arc<Signals>,
    /// Those of all accounts.
    all_signals: SignalMap,
    /// Only one process may send. Another one would take a message that is just being sent for an
    /// interrupted one. This is the same for all accounts, and ends with the engine.
    may_send: Arc<OnceCell<File>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Send what the user has changed.
    Push,
    /// Start to check all folders.
    Pass,
    Inbox,
    /// Continue with what is left.
    Next,
}

impl AccountTask {
    /// Ends only when the account is gone.
    async fn run(self) {
        tokio::select! {
            () = self.work() => {}
            () = self.watch() => {}
            () = self.download() => {}
            () = self.send() => {}
        }
        debug!(account = self.id, "the account is gone");
    }

    fn set_status(&self, status: Status) {
        let mut old = None;
        self.statuses.send_if_modified(|all| {
            old = all.insert(self.id, status);
            old != Some(status)
        });
        if matches!(old, Some(Status::Retrying(_))) && !matches!(status, Status::Retrying(_)) {
            // The outgoing server can probably be reached again as well.
            self.signals.outgoing.notify_one();
        }
        if status == Status::UpToDate && old != Some(status) {
            info!(account = self.id, "the account is up to date");
        }
    }

    /// The worker.
    async fn work(&self) {
        let signals = &*self.signals;
        let mut reconnect = signals.reconnect.subscribe();
        let mut backoff = Backoff::new(&self.intervals);
        let mut run = Run::new(&self.sync, self.id);
        let mut next_pass = Instant::now();
        let mut next_poll = next_pass;
        // There may be changes from before the start.
        let mut next_push = Some(next_pass);
        // Whether something else gets its turn before the next change is sent.
        let mut gives_way = false;
        self.set_status(Status::Syncing);
        loop {
            let now = Instant::now();
            let deadline = if signals.is_watched.load(Ordering::Acquire) {
                next_pass
            } else {
                next_pass.min(next_poll)
            };
            // Take the requests before acting on them, so that later ones are not lost.
            if signals.can_send.swap(false, Ordering::AcqRel) {
                next_push = Some(next_push.map_or(now, |time| time.min(now)));
            }
            let is_push_due = next_push.is_some_and(|time| now >= time);
            let job = if signals.takes_push(is_push_due, &mut gives_way) {
                Job::Push
            } else {
                let is_pass_requested = signals.pass.swap(false, Ordering::AcqRel);
                let is_inbox_requested = signals.inbox.swap(false, Ordering::AcqRel);
                if is_pass_requested || now >= next_pass {
                    Job::Pass // This starts with the inbox.
                } else if is_inbox_requested || now >= deadline {
                    Job::Inbox
                } else {
                    Job::Next
                }
            };
            if job == Job::Pass {
                next_pass = now + self.intervals.pass;
            }
            if matches!(job, Job::Pass | Job::Inbox) {
                next_poll = now + self.intervals.poll;
            }

            let deadline = next_push.map_or(deadline, |time| time.min(deadline));
            let is_interrupted = || signals.is_work_requested() || Instant::now() >= deadline;
            let mut pushed = Pushed::Nothing;
            let work = async {
                match job {
                    Job::Push => {
                        pushed = run.push().await?;
                        for id in run.others_to_push().await? {
                            if let Some(signals) = lock(&self.all_signals).get(&id) {
                                signals.push();
                            }
                        }
                    }
                    Job::Pass => run.start_pass().await?,
                    Job::Inbox => run.check_inbox().await?,
                    Job::Next => return run.step(&is_interrupted).await,
                }
                Ok(Step::Done)
            };
            let result = attempt(&mut reconnect, work).await;
            match result {
                Some(Ok(Step::Done)) => {
                    signals.arrived.notify_one();
                    if job == Job::Pass {
                        // Not earlier, or the status would change with every failed attempt.
                        self.set_status(Status::Syncing);
                        signals.set_can_idle(run.can_idle());
                    }
                    next_push = match pushed {
                        Pushed::Done => Some(Instant::now()),
                        Pushed::CanWait => {
                            gives_way = true;
                            Some(Instant::now())
                        }
                        Pushed::Later(time) => {
                            let pause = time - self.sync.wall_clock().now();
                            let pause = Duration::from_secs(pause.max(0).cast_unsigned());
                            Some(Instant::now() + pause)
                        }
                        Pushed::Nothing if job == Job::Push => None,
                        // Sync may have found messages again whose changes had to wait for that.
                        Pushed::Nothing => next_push.or(Some(Instant::now())),
                    };
                    continue;
                }
                Some(Ok(Step::NothingLeft)) => {
                    signals.arrived.notify_one();
                    backoff.reset();
                    self.set_status(Status::UpToDate);
                    signals.synced.send_replace(());
                    tokio::select! {
                        () = signals.work.notified() => continue,
                        () = sleep_until(deadline) => continue,
                        _ = reconnect.changed() => {}
                    }
                }
                Some(Err(Error::AccountNotFound)) => return,
                Some(Err(error)) => {
                    warn!(account = self.id, %error, "sync failed");
                    let pause = match error.kind() {
                        ErrorKind::LoginRequired => {
                            self.set_status(Status::LoginRequired);
                            if !self.wait_for_login().await {
                                return;
                            }
                            // The user has just logged in, and should not be asked again.
                            self.set_status(Status::Syncing);
                            backoff.reset();
                            Duration::ZERO
                        }
                        ErrorKind::Retry => {
                            self.set_status(Status::Retrying(error.code()));
                            backoff.next()
                        }
                        ErrorKind::Permanent => {
                            self.set_status(Status::Failed(error.code()));
                            self.intervals.pass
                        }
                    };
                    tokio::select! {
                        () = sleep(pause) => {}
                        () = self.pass_requested() => {}
                        _ = reconnect.changed() => backoff.reset(),
                    }
                }
                None => backoff.reset(),
            }
            // Start over with new connections. The pass finds again what was left to do.
            run = Run::new(&self.sync, self.id);
            next_pass = Instant::now();
            next_push = Some(next_pass);
        }
    }

    /// Waits until the user does not want to wait any longer.
    async fn pass_requested(&self) {
        while !self.signals.pass.load(Ordering::Acquire) {
            self.signals.work.notified().await;
        }
    }

    /// The watcher.
    async fn watch(&self) {
        let signals = &*self.signals;
        let mut reconnect = signals.reconnect.subscribe();
        let mut can_idle = signals.can_idle.subscribe();
        let mut backoff = Backoff::new(&self.intervals);
        loop {
            // The sender lives as long as `self`.
            let _ = can_idle.wait_for(|can_idle| *can_idle).await;
            let result = attempt(&mut reconnect, self.watch_inbox(&mut backoff)).await;
            // The worker has to ask for new mail itself. Its own connection is probably gone too,
            // which it would only notice at the next use.
            if signals.is_watched.swap(false, Ordering::AcqRel) {
                signals.check_inbox();
            }
            let Some(Err(error)) = result else {
                backoff.reset();
                continue;
            };
            debug!(account = self.id, %error, "cannot wait for changes");
            let pause = match error.kind() {
                ErrorKind::LoginRequired => {
                    if !self.wait_for_login().await {
                        return;
                    }
                    continue;
                }
                ErrorKind::Retry => backoff.next(),
                ErrorKind::Permanent => self.intervals.pass,
            };
            tokio::select! {
                () = sleep(pause) => {}
                _ = reconnect.changed() => backoff.reset(),
            }
        }
    }

    /// Reports changes of the inbox until the connection fails.
    async fn watch_inbox(&self, backoff: &mut Backoff) -> Result<()> {
        let mut connection = self.sync.connect(self.id).await?;
        connection.select("INBOX").await?;
        self.signals.is_watched.store(true, Ordering::Release);
        // The server reports later changes. Look for anything that happened between the last check
        // and this moment.
        self.signals.check_inbox();
        loop {
            if connection.idle(sleep(self.intervals.idle)).await? {
                self.signals.check_inbox();
            }
            // Only this shows that the server does more than accept the login.
            backoff.reset();
        }
    }

    /// The downloader.
    async fn download(&self) {
        let signals = &*self.signals;
        let mut reconnect = signals.reconnect.subscribe();
        let mut synced = signals.synced.subscribe();
        let mut downloader = Downloader::new(&self.sync, &self.bodies, self.id);
        let mut ahead = Ahead::new(&self.intervals);
        loop {
            let request = lock(&signals.requests).pop();
            let Some(mut request) = request else {
                let is_idle_since = downloader.last_used();
                tokio::select! {
                    () = signals.requested.notified() => {}
                    _ = reconnect.changed() => {
                        downloader.disconnect();
                        ahead.restart();
                    }
                    () = sleep_until(is_idle_since + DOWNLOADER_IDLE), if downloader.is_connected() => {
                        downloader.disconnect();
                    }
                    // The sender lives as long as `self`.
                    _ = synced.changed() => ahead.is_done = false,
                    () = signals.arrived.notified() => ahead.is_urgent = true,
                    // Without the server, or before the newest messages are known, it is too early
                    // for the others.
                    () = sleep_until(ahead.next),
                        if ahead.is_urgent || !ahead.is_done && self.is_up_to_date() =>
                    {
                        self.download_ahead(&mut downloader, &mut reconnect, &mut ahead).await;
                    }
                }
                continue;
            };
            if request.reply.is_closed() {
                // The user has moved on.
                continue;
            }
            let fetch = downloader.fetch(request.message_id, Reason::Opened);
            let result = tokio::select! {
                result = attempt(&mut reconnect, fetch) => result,
                () = request.reply.closed(), if request.is_large => {
                    downloader.disconnect();
                    continue;
                }
            };
            match result {
                Some(result) => {
                    if let Err(error) = &result {
                        debug!(account = self.id, %error, "cannot download a message");
                    }
                    // The receiver may be gone.
                    let _ = request.reply.send(result);
                }
                None => {
                    downloader.disconnect();
                    signals.download(request);
                }
            }
        }
    }

    fn is_up_to_date(&self) -> bool {
        self.statuses.borrow().get(&self.id) == Some(&Status::UpToDate)
    }

    /// Downloads one message that nobody has asked for yet, and plans the next one.
    async fn download_ahead(
        &self,
        downloader: &mut Downloader<'_>,
        reconnect: &mut watch::Receiver<()>,
        ahead: &mut Ahead,
    ) {
        let mut next = Ok(None);
        if ahead.is_urgent {
            next = self.bodies.next_unsorted(self.id, ahead.excluded()).await;
            if matches!(next, Ok(None)) {
                ahead.is_urgent = false;
            }
        }
        if matches!(next, Ok(None)) {
            if ahead.is_done || !self.is_up_to_date() {
                return;
            }
            next = self.bodies.next_ahead(self.id, ahead.excluded()).await;
        }
        let next = match next {
            Ok(Some(next)) => next,
            Ok(None) => {
                ahead.is_done = true;
                return;
            }
            Err(error) => {
                warn!(account = self.id, %error, "cannot choose a message to download");
                ahead.is_done = true;
                ahead.is_urgent = false;
                return;
            }
        };
        let id = next.message_id;
        let result = tokio::select! {
            result = attempt(reconnect, downloader.fetch(id, Reason::Ahead)) => result,
            // The user should not have to wait for this one.
            () = self.signals.other_requested(id), if next.size >= LARGE_MESSAGE => {
                downloader.disconnect();
                return;
            }
        };
        match result {
            Some(Ok(())) => ahead.succeeded(),
            Some(Err(error)) => {
                debug!(account = self.id, %error, "cannot download a message ahead of time");
                ahead.failed(id, &error);
            }
            None => {
                downloader.disconnect();
                ahead.restart();
            }
        }
    }

    async fn claim_outbox(&self) -> Result<File> {
        let store = Arc::clone(self.sync.store());
        blocking(move || Ok(store.claim_outbox()?)).await
    }

    /// Sends the messages in the outbox.
    async fn send(&self) {
        let signals = &*self.signals;
        let mut reconnect = signals.reconnect.subscribe();
        let mut backoff = Backoff::new(&self.intervals);
        while let Err(error) = self.may_send.get_or_try_init(|| self.claim_outbox()).await {
            debug!(account = self.id, %error, "the outbox is in use");
            sleep(self.intervals.retry_first).await;
        }
        let mut sender = Sender {
            store: self.sync.store(),
            accounts: &self.accounts,
            connector: self.sync.outgoing_connector(),
            account_id: self.id,
            clock: self.sync.wall_clock(),
            pause: self.sync.first_send_pause(),
            session: None,
        };
        loop {
            let result = match sender.next().await {
                Ok(outbox::Next::Now(entry)) => {
                    match attempt(&mut reconnect, sender.prepare(entry)).await {
                        // Nothing may interrupt this. The result would be unknown.
                        Some(Ok(Some(ready))) => sender.send(ready).await,
                        Some(Ok(None)) => Ok(Progress::More),
                        Some(Err(error)) => Err(error),
                        None => {
                            backoff.reset();
                            sender.session = None;
                            continue;
                        }
                    }
                }
                Ok(next) => {
                    let idle_until = sender.idle_until();
                    let due = match next {
                        outbox::Next::Later(time) => {
                            let pause = time - self.sync.wall_clock().now();
                            let pause = Duration::from_secs(pause.max(1).cast_unsigned());
                            Some(Instant::now() + pause.min(self.intervals.schedule))
                        }
                        _ => None,
                    };
                    let or_never = |time: Option<Instant>| {
                        time.unwrap_or_else(|| Instant::now() + Duration::from_hours(24))
                    };
                    tokio::select! {
                        () = signals.outgoing.notified() => {}
                        () = sleep_until(or_never(due)) => {}
                        () = sleep_until(or_never(idle_until)) => sender.disconnect().await,
                        _ = reconnect.changed() => sender.session = None,
                    }
                    continue;
                }
                Err(error) => Err(error),
            };
            let error = match result {
                Ok(progress) => {
                    backoff.reset();
                    match progress {
                        Progress::More => {}
                        Progress::Unknown => signals.push(),
                        Progress::Sent(accounts) => {
                            for id in accounts {
                                if let Some(signals) = lock(&self.all_signals).get(&id) {
                                    signals.push();
                                }
                            }
                        }
                    }
                    continue;
                }
                Err(Error::AccountNotFound) => return,
                Err(error) => error,
            };
            warn!(account = self.id, %error, "cannot send messages");
            sender.session = None;
            // If this cannot be recorded, trying again cannot do harm either.
            if !sender.suspend(&error).await.unwrap_or(true) {
                continue;
            }
            if error.kind() == ErrorKind::LoginRequired {
                if !self.wait_for_login().await {
                    return;
                }
                backoff.reset();
                // The state of the account may not have changed at all.
                sleep(backoff.next()).await;
                continue;
            }
            tokio::select! {
                () = sleep(backoff.next()) => {}
                () = signals.outgoing.notified() => {}
                _ = reconnect.changed() => backoff.reset(),
            }
        }
    }

    /// Waits until the account can be used again. Returns `false` if it is gone.
    async fn wait_for_login(&self) -> bool {
        loop {
            // Changes after this are noticed below.
            let mut changes = self.accounts.changes();
            match self.accounts.get(self.id).await {
                Ok(account) if account.state.needs_login() => {}
                Err(Error::AccountNotFound) => return false,
                // If it cannot be read, the next attempt reports why.
                _ => return true,
            }
            let _ = changes.changed().await;
        }
    }
}

/// Runs `work` until its end, or returns `None` as soon as the connections have to be replaced.
/// Panics become errors, because the IMAP parser panics on some answers.
async fn attempt<T>(
    reconnect: &mut watch::Receiver<()>,
    work: impl Future<Output = Result<T>>,
) -> Option<Result<T>> {
    tokio::select! {
        biased;
        // The sender lives longer than the task.
        _ = reconnect.changed() => None,
        result = AssertUnwindSafe(work).catch_unwind() => {
            Some(result.unwrap_or(Err(Error::Panicked)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_is_noticed_by_the_clock() {
        let start = SystemTime::now();
        let interval = Duration::from_secs(10);
        let mut clock = Clock(start);
        // The last one was set back.
        for (seconds, expected) in [
            (10, false),
            (25, false),
            (60, true),
            (70, false),
            (5, false),
        ] {
            let now = start + Duration::from_secs(seconds);
            assert_eq!(clock.has_jumped(now, interval), expected, "{seconds}");
        }
    }

    /// While a large folder is emptied, there is something new to send all the time.
    #[test]
    fn emptying_takes_turns_and_the_user_does_not_wait() {
        let signals = Signals::default();
        let mut gives_way = false;
        assert!(signals.takes_push(true, &mut gives_way));
        gives_way = true;
        signals.push_later();
        signals.check_inbox();
        assert!(!signals.takes_push(true, &mut gives_way), "the inbox first");
        assert!(signals.takes_push(true, &mut gives_way), "only once");
        gives_way = true;
        signals.push();
        assert!(signals.takes_push(true, &mut gives_way));
        assert!(!signals.takes_push(false, &mut gives_way));
    }

    #[tokio::test(start_paused = true)]
    async fn pauses_grow_up_to_a_limit() {
        let mut backoff = Backoff::new(&Intervals::default());
        for expected in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
            let expected = Duration::from_secs(expected);
            let delay = backoff.next();
            assert!(delay <= expected && delay >= expected / 2, "{delay:?}");
        }
        backoff.reset();
        assert!(backoff.next() <= Duration::from_secs(1));
        backoff.next();
        tokio::time::advance(Duration::from_secs(601)).await;
        assert!(backoff.next() <= Duration::from_secs(1));
    }
}
