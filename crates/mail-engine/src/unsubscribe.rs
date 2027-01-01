//! Leaving mailing lists. Nothing here contacts anybody unless the user has just asked for it, and
//! nothing is ever tried again without them.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use mail_proto::unsubscribe::unsubscribe;
use mail_render::{Unsubscribe, Way, find_unsubscribe, safe_link, sender};
use mail_store::{
    Transaction, trusted_senders,
    unsubscriptions::{self, List},
};
use serde::Serialize;
use tracing::info;
use ts_rs::TS;
use url::Url;

use crate::{
    Error, Result,
    api::{Api, ApiError, Event, LinkView},
};

/// How the user can leave the mailing list that a message comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct UnsubscribeView {
    pub way: UnsubscribeWay,
    /// Where the request goes. For `mail`, what the new message starts with.
    pub link: LinkView,
    pub state: UnsubscribeState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UnsubscribeWay {
    /// With [`Api::action_unsubscribe`]. If that fails, the link may still work in the browser.
    OneClick,
    /// The user has to send a message.
    Mail,
    /// The user has to open the link in the browser.
    Page,
}

/// What came of [`Api::action_unsubscribe`], also for other messages of the same list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnsubscribeState {
    /// Nothing yet.
    Ready,
    /// An event reports the end.
    Sending,
    /// The server has accepted the request. That does not mean that no more messages come.
    Requested {
        /// Unix seconds.
        at: i64,
        /// This message has arrived after that, so it can be asked again.
        again: bool,
    },
    /// Only known until the application ends. The server may still have received the request.
    Failed { error: ApiError },
}

/// The requests of this process that have not succeeded.
#[derive(Default)]
pub(crate) struct Requests(Mutex<HashMap<List, Progress>>);

#[derive(Clone)]
enum Progress {
    Sending,
    Failed(ApiError),
}

impl Requests {
    fn lock(&self) -> MutexGuard<'_, HashMap<List, Progress>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Api {
    /// Returns `None` if the message is in a place where it cannot be trusted.
    pub(crate) async fn unsubscribe_view(
        &self,
        message_id: i64,
        offer: Unsubscribe,
        sender: Option<String>,
    ) -> Result<Option<UnsubscribeView>> {
        if !self.can_unsubscribe(message_id).await? {
            return Ok(None);
        }
        let (way, url) = match offer.way {
            Way::OneClick(url) => (UnsubscribeWay::OneClick, Some(url)),
            Way::Mail(link) => (UnsubscribeWay::Mail, safe_link(&link)),
            Way::Page(url) => (UnsubscribeWay::Page, Some(url)),
        };
        let Some(url) = url else {
            return Ok(None);
        };
        let state = match sender {
            Some(address) => self.unsubscribe_state(message_id, address, offer.list),
            None => return Ok(Some(view(way, url, UnsubscribeState::Ready))),
        };
        Ok(Some(view(way, url, state.await?)))
    }

    async fn unsubscribe_state(
        &self,
        message_id: i64,
        address: String,
        list: String,
    ) -> Result<UnsubscribeState> {
        let source = self.bodies().source(message_id).await?;
        let list = List {
            account_id: source.account_id,
            address,
            list,
        };
        // Before the database, because a request that succeeds is saved there first.
        let progress = self.unsubscribing().lock().get(&list).cloned();
        Ok(match progress {
            Some(Progress::Sending) => UnsubscribeState::Sending,
            Some(Progress::Failed(error)) => UnsubscribeState::Failed { error },
            None => {
                let find = move |tx: &Transaction<'_>| unsubscriptions::find(tx, &list);
                match self.store().read(find).await? {
                    Some(request) => UnsubscribeState::Requested {
                        at: request.requested_at,
                        again: source.received_at > request.covers_until,
                    },
                    None => UnsubscribeState::Ready,
                }
            }
        })
    }

    /// Whoever sends junk only learns from it that somebody reads their messages. Drafts quote
    /// others.
    async fn can_unsubscribe(&self, message_id: i64) -> Result<bool> {
        let place = move |tx: &Transaction<'_>| trusted_senders::place(tx, message_id);
        let place = self.store().read(place).await?;
        Ok(!place.is_junk && !place.is_draft)
    }

    /// Asks the sender to take the user off the mailing list, with the request that a message
    /// offers for one click. Only call this after the user has confirmed it. It does not wait for
    /// the server: [`Event::UnsubscribeEnded`] reports the end. Does nothing if the same is being
    /// asked already, or was accepted since the message has arrived.
    pub async fn action_unsubscribe(&self, message_id: i64) -> Result<()> {
        if !self.can_unsubscribe(message_id).await? {
            return Err(Error::UnsubscribeUnavailable);
        }
        let read = |raw: Vec<u8>| {
            let sender = sender(&raw);
            Some((find_unsubscribe(&raw, &sender)?, sender.address?))
        };
        let offer = self.bodies().parse(message_id, read).await?;
        let (offer, address) = offer
            .ok_or(Error::NotDownloaded)?
            .ok_or(Error::UnsubscribeUnavailable)?;
        let Way::OneClick(url) = offer.way else {
            return Err(Error::UnsubscribeUnavailable);
        };
        let source = self.bodies().source(message_id).await?;
        let list = List {
            account_id: source.account_id,
            address,
            list: offer.list,
        };
        {
            let mut requests = self.unsubscribing().lock();
            if matches!(requests.get(&list), Some(Progress::Sending)) {
                return Ok(());
            }
            requests.insert(list.clone(), Progress::Sending);
        }
        let this = self.clone();
        // It goes on if the caller stops waiting, so that a success is not forgotten.
        tokio::spawn(async move {
            let request = this.clone().request(list.clone(), url, source.received_at);
            // Otherwise a panic would leave it as being sent.
            let ended = tokio::spawn(request).await;
            match ended.unwrap_or(Err(Error::Panicked)) {
                Ok(()) => {
                    info!(message = message_id, "left a mailing list");
                    this.unsubscribing().lock().remove(&list);
                }
                Err(error) => {
                    let failed = Progress::Failed(error.into());
                    this.unsubscribing().lock().insert(list, failed);
                }
            }
            this.report(Event::UnsubscribeEnded { message_id });
        });
        Ok(())
    }

    async fn request(self, list: List, url: Url, received_at: i64) -> Result<()> {
        // Another request may have ended right before this one started.
        let find = {
            let list = list.clone();
            move |tx: &Transaction<'_>| unsubscriptions::find(tx, &list)
        };
        let earlier = self.store().read(find).await?;
        if earlier.is_some_and(|earlier| received_at <= earlier.covers_until) {
            return Ok(());
        }
        unsubscribe(self.web(), &url).await?;
        let now = self.now();
        let save = move |tx: &Transaction<'_>| unsubscriptions::save(tx, &list, now, received_at);
        Ok(self.store().write(save).await?)
    }
}

fn view(way: UnsubscribeWay, url: Url, state: UnsubscribeState) -> UnsubscribeView {
    UnsubscribeView {
        way,
        link: LinkView::of(url),
        state,
    }
}
