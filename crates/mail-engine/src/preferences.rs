//! What the user has chosen for the whole application on this computer. What only the pages need,
//! such as the theme, is kept there.

use mail_store::{Transaction, settings};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Result, api::Api};

const PREFERENCES: &str = "preferences";
const LANGUAGE: &str = "language";

/// Those that were added later have their defaults until the user changes something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// Whether to tell the user about new messages.
    pub notify: bool,
    /// Whether these notifications show who has written what.
    pub notify_details: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            notify: true,
            notify_details: true,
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

    /// The language that the pages have shown last, for what is shown without them.
    pub async fn language(&self) -> Result<Option<String>> {
        let read = |tx: &Transaction<'_>| settings::get(tx, LANGUAGE);
        Ok(self.store().read(read).await?)
    }

    pub async fn set_language(&self, language: String) -> Result<()> {
        let write = move |tx: &Transaction<'_>| settings::set(tx, LANGUAGE, &language);
        Ok(self.store().write(write).await?)
    }
}
