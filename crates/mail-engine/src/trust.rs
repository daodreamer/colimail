//! Whether the pictures of a message on other servers are shown without asking (DESIGN.md section
//! 7). They are, unless something about the message is suspicious.

use mail_render::{Doubt, Sender};
use mail_store::{
    Transaction,
    trusted_senders::{self, Place},
};

use crate::{
    Result,
    api::{Api, BlockReason, RemotePictures},
};

/// Shown on request, without anything being wrong.
pub(crate) const ASK: RemotePictures = RemotePictures::Blocked {
    reason: BlockReason::Default,
    sender: None,
};

fn decide(place: Place, sender: Sender, is_trusted: bool, show: bool) -> RemotePictures {
    if place.is_draft {
        return ASK;
    }
    if place.is_junk {
        // Whoever is trusted can be imitated, and this message probably does.
        return RemotePictures::Blocked {
            reason: BlockReason::Junk,
            sender: None,
        };
    }
    let reason = match sender.doubt {
        _ if is_trusted => return RemotePictures::Shown,
        Some(Doubt::Unconfirmed) => BlockReason::Unconfirmed,
        Some(Doubt::Disguised) => BlockReason::Disguised,
        None if show => return RemotePictures::Shown,
        None => BlockReason::Default,
    };
    RemotePictures::Blocked {
        reason,
        sender: sender.address,
    }
}

impl Api {
    /// What happens to the pictures of a message that has some.
    pub(crate) async fn remote_pictures(
        &self,
        message_id: i64,
        sender: Sender,
    ) -> Result<RemotePictures> {
        let show = self.query_preferences().await?.show_pictures;
        let address = sender.address.clone();
        let read = move |tx: &Transaction<'_>| {
            let is_trusted = match address {
                Some(address) => trusted_senders::contains(tx, &address)?,
                None => false,
            };
            Ok((trusted_senders::place(tx, message_id)?, is_trusted))
        };
        let (place, is_trusted) = self.store().read(read).await?;
        Ok(decide(place, sender, is_trusted, show))
    }

    /// The addresses of the senders whose pictures are always shown, except in the junk folder.
    pub async fn query_trusted_senders(&self) -> Result<Vec<String>> {
        Ok(self.store().read(trusted_senders::list).await?)
    }

    pub async fn action_trust_sender(&self, address: String) -> Result<()> {
        let address = address.to_lowercase();
        let write = move |tx: &Transaction<'_>| trusted_senders::add(tx, &address);
        Ok(self.store().write(write).await?)
    }

    pub async fn action_distrust_sender(&self, address: String) -> Result<()> {
        let address = address.to_lowercase();
        let write = move |tx: &Transaction<'_>| trusted_senders::remove(tx, &address);
        Ok(self.store().write(write).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOWHERE: Place = Place {
        is_junk: false,
        is_draft: false,
    };

    fn from(doubt: Option<Doubt>) -> Sender {
        Sender {
            address: Some("a@x.example".to_owned()),
            doubt,
        }
    }

    fn reason(pictures: RemotePictures) -> Option<(BlockReason, bool)> {
        match pictures {
            RemotePictures::Blocked { reason, sender } => Some((reason, sender.is_some())),
            _ => None,
        }
    }

    #[test]
    fn only_suspicious_messages_are_blocked() {
        let of = |doubt, is_trusted, show| reason(decide(NOWHERE, from(doubt), is_trusted, show));
        assert_eq!(of(None, false, true), None);
        for (doubt, expected) in [
            (Doubt::Unconfirmed, BlockReason::Unconfirmed),
            (Doubt::Disguised, BlockReason::Disguised),
        ] {
            assert_eq!(of(Some(doubt), false, true), Some((expected, true)));
            assert_eq!(of(Some(doubt), false, false), Some((expected, true)));
            // Otherwise trusting somebody would have no effect.
            assert_eq!(of(Some(doubt), true, true), None);
        }
        assert_eq!(of(None, false, false), Some((BlockReason::Default, true)));
        assert_eq!(of(None, true, false), None);
    }

    #[test]
    fn junk_and_drafts_are_always_blocked() {
        let junk = Place {
            is_junk: true,
            ..NOWHERE
        };
        let draft = Place {
            is_draft: true,
            ..NOWHERE
        };
        let of = |place| reason(decide(place, from(None), true, true));
        assert_eq!(of(junk), Some((BlockReason::Junk, false)));
        assert_eq!(of(draft), Some((BlockReason::Default, false)));
    }
}
