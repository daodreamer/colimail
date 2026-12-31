//! Keeps promotions apart in the inbox: finds out what kind the messages are, and does what the user
//! says about them. Where that puts each message is decided by [`mail_store::sorting`].

use std::{panic::catch_unwind, sync::Arc, time::Duration};

use mail_render::{Clue, SORTING_RULES, sort_message};
use mail_store::{
    Error as StoreError, Store, Transaction, bodies, folders,
    habits::{self, Showing},
    messages,
    messages::Rows,
    sorting::{self as stored, Kind, Reason, Section},
};
use serde::Serialize;
use tokio::{sync::watch, time::sleep};
use tracing::{debug, info, warn};
use ts_rs::TS;

use crate::{
    Error, Result, Status, Statuses,
    api::{Api, Targets},
    bodies::blocking,
    preferences::Preferences,
};

/// How many older messages are sorted in one transaction. That is more than a list shows at once,
/// so what the user looks at only changes once.
const BATCH: usize = 200;
/// Between two batches, so that nothing else has to wait for long.
const PAUSE: Duration = Duration::from_millis(100);
const TRY_AGAIN: Duration = Duration::from_hours(1);

/// How many promotions there are in the inboxes of all accounts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
pub struct PromotionsView {
    pub messages: u32,
    pub unread: u32,
}

/// What [`Api::action_sort`] has done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
pub struct SortingView {
    /// How many messages have moved, with those in the same conversations.
    pub messages: u32,
    /// The addresses of whom the user has said where their advertising belongs, also in the future.
    /// Only what looks like advertising itself follows into the promotions. Bills, deliveries, files
    /// and whatever is not certain stay in the inbox.
    pub senders: Vec<String>,
}

/// Why a message is among the promotions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PromotionReason {
    /// The user has put it there.
    Chosen,
    /// The user has put another message of its sender there, and it wants to sell something as well.
    Sender,
    /// It wants to sell something.
    Content,
    /// The user keeps deleting what its sender writes without looking at it, and it wants to sell
    /// something as well.
    Learned,
}

/// Why a message is among the promotions, and from whom it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct PromotionReasonView {
    pub reason: PromotionReason,
    /// The address, if there is exactly one.
    pub sender: Option<String>,
}

/// What kind of message this is and the version of the rules that say so, and whether it was sent to
/// many people.
pub(crate) fn kind_of(raw: &[u8]) -> ((Kind, u32), Option<bool>) {
    // A mistake in the rules must neither keep a message from being read nor hide it.
    let Ok(sorted) = catch_unwind(|| sort_message(raw)) else {
        return ((Kind::Doubtful, SORTING_RULES), None);
    };
    let kind = {
        use mail_render::Kind as Content;
        match sorted.kind {
            Content::Transaction => Kind::Transaction,
            Content::Promotion => Kind::Promotion,
            Content::Other if sorted.is_doubtful => Kind::Doubtful,
            Content::Other if sorted.clues.contains(&Clue::Discussion) => Kind::Discussion,
            Content::Other if sorted.is_offer => Kind::Offer,
            Content::Other => Kind::Other,
        }
    };
    ((kind, SORTING_RULES), Some(sorted.is_bulk))
}

/// Sorts the messages that were downloaded before there were these rules, while nothing else is
/// going on. Then learns from what was deleted before that.
pub(crate) async fn sort_older(store: Arc<Store>, mut statuses: watch::Receiver<Statuses>) {
    loop {
        let sorted = async {
            sort_all(&store, &mut statuses).await?;
            learn_from_trash(&store, &mut statuses).await
        };
        match sorted.await {
            Ok(()) | Err(Error::Store(StoreError::Closed)) => return,
            Err(error) => {
                warn!(%error, "cannot sort older messages");
                sleep(TRY_AGAIN).await;
            }
        }
    }
}

async fn sort_all(store: &Arc<Store>, statuses: &mut watch::Receiver<Statuses>) -> Result<()> {
    let is_complete = |tx: &Transaction<'_>| stored::is_complete(tx, SORTING_RULES);
    if store.read(is_complete).await? {
        return Ok(());
    }
    is_quiet(statuses).await;
    let outdated = |tx: &Transaction<'_>| stored::outdated(tx, SORTING_RULES);
    let ids = store.read(outdated).await?;
    if !ids.is_empty() {
        info!(messages = ids.len(), "sorting older messages");
    }
    let mut unreadable = 0;
    for ids in ids.chunks(BATCH) {
        is_quiet(statuses).await;
        let mut kinds = Vec::with_capacity(ids.len());
        for &id in ids {
            let Some(key) = store.read(move |tx| bodies::blob_key(tx, id)).await? else {
                continue;
            };
            let blobs = store.blobs().clone();
            match blocking(move || Ok(kind_of(&blobs.read(&key)?))).await {
                Ok(kind) => kinds.push((id, kind)),
                // It is noticed when the user opens the message.
                Err(Error::Store(_)) => unreadable += 1,
                Err(error) => return Err(error),
            }
        }
        let save = move |tx: &Transaction<'_>| {
            for (id, ((kind, rules), is_bulk)) in kinds {
                stored::set_kind(tx, id, kind, rules)?;
                if let Some(is_bulk) = is_bulk {
                    stored::set_bulk(tx, id, is_bulk)?;
                }
            }
            Ok(())
        };
        store.write(save).await?;
        sleep(PAUSE).await;
    }
    let set_complete = |tx: &Transaction<'_>| stored::set_complete(tx, SORTING_RULES);
    store.write(set_complete).await?;
    if !ids.is_empty() {
        debug!(unreadable, "older messages sorted");
    }
    Ok(())
}

/// Looks once at what is in the trash of each account. An account that is not synced completely yet
/// has its turn after the next start.
async fn learn_from_trash(
    store: &Arc<Store>,
    statuses: &mut watch::Receiver<Statuses>,
) -> Result<()> {
    is_quiet(statuses).await;
    let accounts = store.read(habits::to_begin).await?;
    for &id in &accounts {
        store.write(move |tx| habits::begin(tx, id)).await?;
        debug!(account = id, "learned from the trash");
    }
    if !accounts.is_empty() {
        sort_planned(Arc::clone(store)).await;
    }
    Ok(())
}

/// Waits until no account is busy with its server.
async fn is_quiet(statuses: &mut watch::Receiver<Statuses>) {
    let is_quiet =
        |all: &Statuses| !all.is_empty() && all.values().all(|status| *status != Status::Syncing);
    if statuses.wait_for(is_quiet).await.is_err() {
        // The engine is ending, and takes this task with it.
        std::future::pending::<()>().await;
    }
}

/// Does what [`sort_planned`] does whenever something may have been added to that. What the user
/// deletes, and what sync finds out about it, says something about the senders.
pub(crate) async fn keep_sorting(store: Arc<Store>) {
    let changes = store.subscribe();
    loop {
        match store.read(stored::is_planned).await {
            Ok(true) => sort_planned(Arc::clone(&store)).await,
            Ok(false) => {}
            Err(StoreError::Closed) => return,
            Err(error) => warn!(%error, "cannot find out what to sort"),
        }
        changes.next().await;
    }
}

/// Moves the other messages of the senders that the user has decided about, or whose messages they
/// never look at. Several of these at a
/// time do no harm.
pub(crate) async fn sort_planned(store: Arc<Store>) {
    loop {
        match store.write(stored::step).await {
            Ok(true) => {}
            Ok(false) | Err(StoreError::Closed) => return,
            Err(error) => {
                // The rest is still planned, and is done after the next start.
                warn!(%error, "cannot sort the messages of a sender");
                return;
            }
        }
    }
}

impl Api {
    /// All zero if promotions are not kept apart. Read this again when an inbox changes.
    pub async fn query_promotions(&self) -> Result<PromotionsView> {
        let count = |tx: &Transaction<'_>| {
            let mut view = PromotionsView::default();
            if Preferences::read(tx)?.sort_promotions {
                let section = Section::Promotions;
                for folder in folders::inboxes(tx)? {
                    view.messages += messages::count(tx, folder, section, Rows::Messages)?;
                }
                view.unread = folders::unread_in_inboxes(tx, section)?;
            }
            Ok(view)
        };
        Ok(self.store().read(count).await?)
    }

    /// `None` if the message is not among the promotions. This does not ask whether they are kept
    /// apart.
    pub async fn query_promotion_reason(&self, id: i64) -> Result<Option<PromotionReasonView>> {
        let find = move |tx: &Transaction<'_>| {
            let Some(reason) = stored::reason(tx, id)? else {
                return Ok(None);
            };
            Ok(Some(PromotionReasonView {
                reason: match reason {
                    Reason::Chosen => PromotionReason::Chosen,
                    Reason::Sender => PromotionReason::Sender,
                    Reason::Content => PromotionReason::Content,
                    Reason::Learned => PromotionReason::Learned,
                },
                sender: stored::sender(tx, id)?,
            }))
        };
        Ok(self.store().read(find).await?)
    }

    /// Records for how long the user has just seen the text of a message. `is_next` says that it was
    /// only shown because the one before it has gone, and `was_unread` what it was before. Whose
    /// messages they delete without a look is learned from this.
    pub async fn action_shown(
        &self,
        id: i64,
        milliseconds: u32,
        is_next: bool,
        was_unread: bool,
    ) -> Result<()> {
        let showing = Showing {
            milliseconds,
            is_next,
            was_unread,
        };
        self.engine().shown(id, showing).await
    }

    /// Puts messages among the promotions, or back in the inbox, with their whole conversations. What
    /// else their senders want to sell follows soon after this returns, but nothing that may be
    /// something else. [`Self::action_undo`] takes back both.
    pub async fn action_sort(&self, targets: Targets, is_promotion: bool) -> Result<SortingView> {
        let find = move |tx: &Transaction<'_>| match targets {
            Targets::Messages { ids, .. } => stored::of_messages(tx, &ids, is_promotion),
            Targets::Conversations { ids, .. } => stored::of_conversations(tx, &ids, is_promotion),
        };
        let subject = self.store().read(find).await?;
        let view = SortingView {
            messages: u32::try_from(subject.messages.len()).unwrap_or(u32::MAX),
            senders: subject.senders.clone(),
        };
        self.engine().sort(subject, is_promotion).await?;
        Ok(view)
    }
}
