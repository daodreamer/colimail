//! The texts that are shown without a page: the menu of the tray and the notifications. All others
//! are in `src/i18n/`. The pages report which language they show.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use mail_engine::Error;
use tauri::{AppHandle, Manager, State};

use crate::{Answer, blocking, tray};

/// What the pages have shown last. It is not in the database, because the tray and a notification
/// need it before the user has entered the master password.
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

    pub fn locked_hint(self) -> &'static str {
        self.pick(
            "Enter the master password to receive mail.",
            "输入主密码后才会收新邮件。",
        )
    }

    /// `name` is the one of the application.
    pub fn failed(self, name: &str) -> String {
        match self {
            Self::English => format!("{name} cannot open the mail"),
            Self::Chinese => format!("{name} 打不开邮件数据"),
        }
    }

    pub fn failed_hint(self) -> &'static str {
        self.pick(
            "No mail is received. Open the window to see why.",
            "现在不会收新邮件。打开窗口可以看到原因。",
        )
    }

    /// `name` is the one of the application.
    pub fn update(self, name: &str, version: &str) -> String {
        match self {
            Self::English => format!("{name} {version} is available"),
            Self::Chinese => format!("{name} 有新版本 {version}"),
        }
    }

    pub fn update_hint(self) -> &'static str {
        self.pick("Open the window to update.", "打开窗口就可以更新。")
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

pub fn current(app: &AppHandle) -> Language {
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
