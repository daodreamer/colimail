//! The texts of the tray menu and the notifications. The pages report which language they show.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use mail_engine::Error;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::{Answer, blocking, tray};

/// The last language of the pages. It is not in the database, because it is needed before the
/// master password.
const FILE: &str = "language";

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

    pub fn tag(self) -> &'static str {
        self.pick("en", "zh")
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

    /// `name` is the one of the application.
    pub fn locked(self, name: &str) -> String {
        match self {
            Self::English => format!("{name} is locked"),
            Self::Chinese => format!("{name} 已锁定"),
        }
    }

    /// How many messages are unread, as the folder pane says it.
    pub fn unread(self, count: u32) -> String {
        match self {
            Self::English => format!("{count} unread"),
            Self::Chinese => format!("{count} 封未读"),
        }
    }

    /// `name` is the one of the application.
    pub fn failed(self, name: &str) -> String {
        match self {
            Self::English => format!("{name} cannot open mail data"),
            Self::Chinese => format!("{name} 无法打开邮件数据"),
        }
    }

    /// `name` is the one of the application.
    pub fn update(self, name: &str, version: &str) -> String {
        match self {
            Self::English => format!("{name} {version} is available"),
            Self::Chinese => format!("{name} 有新版本 {version}"),
        }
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
            Self::Chinese => format!("另有 {count} 封"),
        }
    }
}

pub struct CurrentLanguage {
    language: Mutex<Language>,
    file: PathBuf,
}

impl CurrentLanguage {
    /// What the pages have shown last, or else the language of the system.
    pub fn read(data_dir: &Path) -> Self {
        let file = data_dir.join(FILE);
        let stored = fs::read_to_string(&file).ok();
        let stored = stored.as_deref().and_then(Language::parse);
        Self {
            language: Mutex::new(stored.unwrap_or_else(Language::of_system)),
            file,
        }
    }
}

pub fn current<R: Runtime>(app: &AppHandle<R>) -> Language {
    let current = app.state::<CurrentLanguage>();
    *current
        .language
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The main window calls this with the language that it shows.
#[tauri::command]
pub async fn action_use_language(
    app: AppHandle,
    current: State<'_, CurrentLanguage>,
    language: String,
) -> Answer<()> {
    let Some(new) = Language::parse(&language) else {
        return Ok(());
    };
    let old = {
        let mut current = current
            .language
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *current, new)
    };
    if old != new {
        tray::update(&app);
    }
    let file = current.file.clone();
    let save = move || {
        if fs::read_to_string(&file).ok().as_ref() != Some(&language) {
            fs::write(&file, language).map_err(Error::File)?;
        }
        Ok(())
    };
    Ok(blocking(save).await?)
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
        for language in [Language::English, Language::Chinese] {
            assert_eq!(Language::parse(language.tag()), Some(language));
        }
    }

    #[test]
    fn the_language_is_known_before_the_data_is_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let read = || *CurrentLanguage::read(dir.path()).language.lock().unwrap();
        assert_eq!(read(), Language::of_system());
        for (tag, language) in [("zh", Language::Chinese), ("en", Language::English)] {
            fs::write(dir.path().join(FILE), tag).unwrap();
            assert_eq!(read(), language);
        }
    }
}
