//! What the user has chosen for the whole application on this computer. What only the pages need,
//! such as the theme, is kept there.

use mail_render::{BaseFont, font_stack, is_font_name, is_font_size};
use mail_store::{Transaction, settings};
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::api::Api;

const PREFERENCES: &str = "preferences";

/// What a font looks like, for whoever does not have it. These are the words of CSS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum FontKind {
    #[default]
    SansSerif,
    Serif,
    Monospace,
}

impl From<FontKind> for mail_render::FontKind {
    fn from(kind: FontKind) -> Self {
        match kind {
            FontKind::SansSerif => Self::SansSerif,
            FontKind::Serif => Self::Serif,
            FontKind::Monospace => Self::Monospace,
        }
    }
}

/// What new messages sound like. The files are in `src-tauri/sounds` of the application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum MailSound {
    #[default]
    Wings,
    Bird,
    Layers,
    Paper,
}

/// A sound that only another version has is the usual one here. An error would take all the other
/// preferences with it.
impl<'de> Deserialize<'de> for MailSound {
    fn deserialize<D: Deserializer<'de>>(value: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(value)?;
        Ok(match value.as_str() {
            Some("bird") => Self::Bird,
            Some("layers") => Self::Layers,
            Some("paper") => Self::Paper,
            _ => Self::Wings,
        })
    }
}

/// A font that this computer has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FontView {
    /// The name that every system knows it by.
    pub family: String,
    /// Its name in Chinese, if it has one.
    pub chinese_name: Option<String>,
    pub kind: FontKind,
    /// Whether Chinese text can be written with it.
    pub is_chinese: bool,
    /// The same `font-family` as in a message: it and those that replace it elsewhere.
    pub stack: String,
}

impl FontView {
    /// Returns `None` if messages cannot name the font.
    pub fn new(
        family: String,
        chinese_name: Option<String>,
        kind: FontKind,
        is_chinese: bool,
    ) -> Option<Self> {
        is_font_name(&family).then(|| Self {
            stack: font_stack(&family, kind.into()),
            chinese_name,
            kind,
            is_chinese,
            family,
        })
    }
}

/// Those that were added later have their defaults until the user changes something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// Whether to tell the user about new messages.
    pub notify: bool,
    /// Whether these notifications show who has written what.
    pub notify_details: bool,
    /// How they sound. Only on Windows, the other systems have their own sound.
    pub notify_sound: MailSound,
    /// Whether to look for new versions of the application every day.
    pub check_updates: bool,
    /// Whether pictures on other servers are shown unless something about a message is suspicious.
    /// If not, only those of trusted senders are.
    pub show_pictures: bool,
    /// The font of messages that the user writes, where they do not choose another one.
    pub compose_font: String,
    pub compose_font_kind: FontKind,
    /// In pixels.
    pub compose_size: u32,
}

impl Default for Preferences {
    fn default() -> Self {
        let BaseFont { family, size, .. } = BaseFont::default();
        Self {
            notify: true,
            notify_details: true,
            notify_sound: MailSound::Wings,
            check_updates: true,
            show_pictures: true,
            compose_font: family,
            compose_font_kind: FontKind::SansSerif,
            compose_size: size,
        }
    }
}

impl Preferences {
    pub(crate) fn read(tx: &Transaction<'_>) -> mail_store::Result<Self> {
        let stored = settings::get(tx, PREFERENCES)?;
        Ok(stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default())
    }

    /// For the text of a message.
    pub(crate) fn font(&self) -> BaseFont {
        BaseFont {
            family: self.compose_font.clone(),
            kind: self.compose_font_kind.into(),
            size: self.compose_size,
        }
    }
}

impl Api {
    pub async fn query_preferences(&self) -> crate::Result<Preferences> {
        Ok(self.store().read(Preferences::read).await?)
    }

    pub async fn action_change_preferences(
        &self,
        mut preferences: Preferences,
    ) -> crate::Result<()> {
        // Otherwise the pages would show something else than what is sent.
        let usual = Preferences::default();
        if !is_font_name(&preferences.compose_font) {
            preferences.compose_font = usual.compose_font;
            preferences.compose_font_kind = usual.compose_font_kind;
        }
        if !is_font_size(preferences.compose_size) {
            preferences.compose_size = usual.compose_size;
        }
        let json = serde_json::to_string(&preferences).expect("plain values serialize");
        let write = move |tx: &Transaction<'_>| settings::set(tx, PREFERENCES, &json);
        Ok(self.store().write(write).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Preferences {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn an_unknown_sound_is_the_usual_one_and_changes_nothing_else() {
        // As version 2.0.1 has written it.
        let old = read(r#"{"notify":true,"notifyDetails":false,"composeSize":16}"#);
        assert_eq!(old.notify_sound, MailSound::Wings);
        use MailSound::{Bird, Layers, Paper, Wings};
        for sound in [Wings, Bird, Layers, Paper] {
            let json = serde_json::to_string(&sound).unwrap();
            let kept = read(&format!(r#"{{"notifySound":{json}}}"#));
            assert_eq!(kept.notify_sound, sound);
        }
        for odd in [r#""harp""#, "null", "3", "{}"] {
            let json = format!(r#"{{"notifyDetails":false,"notifySound":{odd},"composeSize":16}}"#);
            assert_eq!(read(&json), old);
        }
    }
}
