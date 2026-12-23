//! The texts that are shown without a page: the menu of the tray and the notifications. All others
//! are in `src/i18n/`. The pages report which language they show.

use std::sync::{Mutex, PoisonError};

use mail_engine::api::Api;
use tauri::{AppHandle, Manager, State};

use crate::{Answer, tray};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Chinese,
}

impl Language {
    /// Understands tags such as `zh` and `en-US`.
    fn parse(tag: &str) -> Option<Self> {
        match tag.split(['-', '_']).next()?.to_ascii_lowercase().as_str() {
            "en" => Some(Self::English),
            "zh" => Some(Self::Chinese),
            _ => None,
        }
    }

    fn of_system() -> Self {
        let mut tags = sys_locale::get_locales();
        tags.find_map(|tag| Self::parse(&tag))
            .unwrap_or(Self::English)
    }

    fn pick(self, english: &'static str, chinese: &'static str) -> &'static str {
        match self {
            Self::English => english,
            Self::Chinese => chinese,
        }
    }

    pub fn open(self) -> &'static str {
        self.pick("Open Colimail", "打开 Colimail")
    }

    pub fn compose(self) -> &'static str {
        self.pick("New message", "写信")
    }

    pub fn quit(self) -> &'static str {
        self.pick("Quit", "退出")
    }

    pub fn new_messages(self, count: usize) -> String {
        match (self, count) {
            (Self::English, 1) => "New message".to_owned(),
            (Self::English, _) => format!("{count} new messages"),
            (Self::Chinese, 1) => "新邮件".to_owned(),
            (Self::Chinese, _) => format!("{count} 封新邮件"),
        }
    }

    pub fn no_subject(self) -> &'static str {
        self.pick("(no subject)", "（无主题）")
    }

    pub fn unknown_sender(self) -> &'static str {
        self.pick("(unknown sender)", "（未知发件人）")
    }

    /// Between a sender and a subject.
    pub fn colon(self) -> &'static str {
        self.pick(": ", "：")
    }

    pub fn more(self, count: usize) -> String {
        match self {
            Self::English => format!("and {count} more"),
            Self::Chinese => format!("另外 {count} 封"),
        }
    }
}

pub struct CurrentLanguage(Mutex<Language>);

impl CurrentLanguage {
    /// What the pages have shown last, or else the language of the system.
    pub async fn read(api: &Api) -> Self {
        let stored = api.language().await.ok().flatten();
        let stored = stored.as_deref().and_then(Language::parse);
        Self(Mutex::new(stored.unwrap_or_else(Language::of_system)))
    }
}

pub fn current(app: &AppHandle) -> Language {
    let current = app.state::<CurrentLanguage>();
    *current.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The main window calls this with the language that it shows.
#[tauri::command]
pub async fn action_use_language(
    app: AppHandle,
    api: State<'_, Api>,
    language: String,
) -> Answer<()> {
    let Some(new) = Language::parse(&language) else {
        return Ok(());
    };
    let old = {
        let current = app.state::<CurrentLanguage>();
        let mut current = current.0.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *current, new)
    };
    if old != new {
        tray::translate(&app);
    }
    if api.language().await?.as_deref() != Some(&language) {
        api.set_language(language).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_recognized() {
        for (tag, expected) in [
            ("zh", Some(Language::Chinese)),
            ("zh-Hans-CN", Some(Language::Chinese)),
            ("en_US", Some(Language::English)),
            ("EN-gb", Some(Language::English)),
            ("de-DE", None),
            ("", None),
        ] {
            assert_eq!(Language::parse(tag), expected, "{tag}");
        }
    }
}
