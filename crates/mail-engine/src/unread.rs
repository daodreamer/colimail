//! Tells the application how many messages are unread, for its icons (DESIGN.md section 8).

use std::time::Duration;

use mail_store::folders;
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use tracing::warn;

use crate::{Result, api::Api};

impl Api {
    /// How many messages in the inboxes of all accounts are unread. That is what the folder pane
    /// shows for all inboxes.
    pub async fn query_unread(&self) -> Result<u32> {
        Ok(self.store().read(folders::unread_in_inboxes).await?)
    }

    /// Calls `tell` with [`Self::query_unread`] at once and whenever it is another number. While
    /// much changes, that is at most once per `pause`, and the last number is always told. Call
    /// this in a tokio runtime. It ends with the engine.
    pub fn unread(&self, pause: Duration, tell: impl Fn(u32) + Send + 'static) -> JoinHandle<()> {
        let this = self.clone();
        // Before the first count, so that nothing is missed.
        let changes = self.store().subscribe();
        let mut statuses = self.engine().statuses();
        tokio::spawn(async move {
            let mut told = None;
            loop {
                let next = Instant::now() + pause;
                match this.query_unread().await {
                    Ok(count) if told != Some(count) => {
                        told = Some(count);
                        tell(count);
                    }
                    Ok(_) => {}
                    Err(error) => warn!(%error, "cannot count the unread messages"),
                }
                let change = async {
                    changes.next().await;
                    // What comes until then is counted together.
                    sleep_until(next).await;
                };
                tokio::select! {
                    () = change => {}
                    // The engine has ended, and nobody needs a number anymore.
                    _ = statuses.wait_for(|_| false) => return,
                }
            }
        })
    }
}
