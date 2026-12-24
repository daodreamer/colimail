//! What the user has chosen for the whole application on this computer. What only the pages need,
//! such as the theme, is kept there.

use mail_store::{Transaction, settings};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Result, api::Api};

const PREFERENCES: &str = "preferences";

/// Those that were added later have their defaults until the user changes something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// Whether to tell the user about new messages.
    pub notify: bool,
    /// Whether these notifications show who has written what.
    pub notify_details: bool,
    /// Whether to look for new versions of the application every day.
    pub check_updates: bool,
    /// Whether pictures on other servers are shown unless something about a message is suspicious.
    /// If not, only those of trusted senders are.
    pub show_pictures: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            notify: true,
            notify_details: true,
            check_updates: true,
            show_pictures: true,
        }
    }
}

impl Api {
    pub async fn query_preferences(&self) -> Result<Preferences> {
        let read = |tx: &Transaction<'_>| settings::get(tx, PREFERENCES);
        let stored = self.store().read(read).await?;
        Ok(stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default())
    }

    pub async fn action_change_preferences(&self, preferences: Preferences) -> Result<()> {
        let json = serde_json::to_string(&preferences).expect("plain values serialize");
        let write = move |tx: &Transaction<'_>| settings::set(tx, PREFERENCES, &json);
        Ok(self.store().write(write).await?)
    }
}
