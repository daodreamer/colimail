//! Windows only shows notifications of applications that it knows by an ID. An installer gives it to
//! the shortcut in the start menu. Without that, a key in the registry does the same, which also
//! works for development builds.

use std::{
    collections::VecDeque,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use mail_engine::arrivals::MailTarget;
use tauri::AppHandle;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    core::HSTRING,
};

use super::{Content, open};

/// Windows only reports clicks while the object exists. This is also how many notifications of an
/// application it keeps.
const KEPT: usize = 20;
const ICON: &[u8] = include_bytes!("../../icons/128x128@2x.png");

pub struct Notifier {
    /// The AppUserModelID.
    id: HSTRING,
    /// Tells the notifications of applications with different data directories apart.
    group: HSTRING,
    shown: Mutex<VecDeque<ToastNotification>>,
}

impl Notifier {
    pub fn new(app: &AppHandle, data_dir: &Path) -> Self {
        let id = &app.config().identifier;
        // If this fails, notifications still work once the application is installed.
        let _ = register(id, &app.package_info().name, data_dir);
        let mut hasher = DefaultHasher::new();
        data_dir.hash(&mut hasher);
        let notifier = Self {
            id: id.into(),
            group: format!("{:016x}", hasher.finish()).into(),
            shown: Mutex::default(),
        };
        // They are left if the last process was killed.
        notifier.clear();
        notifier
    }

    pub fn show(&self, app: &AppHandle, content: &Content, target: MailTarget) {
        // Why it fails does not matter to the user, who may have turned them off in the system.
        let _ = self.try_show(app, content, target);
    }

    fn try_show(
        &self,
        app: &AppHandle,
        content: &Content,
        target: MailTarget,
    ) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&xml(content).into())?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        toast.SetGroup(&self.group)?;
        let app = app.clone();
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            open(&app, target);
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&self.id)?.Show(&toast)?;
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.push_back(toast);
        if shown.len() > KEPT {
            shown.pop_front();
        }
        Ok(())
    }

    pub fn clear(&self) {
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupWithId(&self.group, &self.id);
        }
    }
}

fn path(id: &str) -> String {
    format!(r"Software\Classes\AppUserModelId\{id}")
}

pub fn forget(id: &str) {
    let _ = windows_registry::CURRENT_USER.remove_tree(path(id));
}

/// Removes the notifications of an application from the list of the system. They name senders.
pub fn forget_shown(id: &str) {
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.ClearWithId(&id.into());
    }
}

/// Deletes a value in the registry of the user. It may not be there.
pub fn forget_value(key: &str, name: &str) {
    let key = windows_registry::CURRENT_USER.options().write().open(key);
    let _ = key.and_then(|key| key.remove_value(name));
}

fn register(id: &str, name: &str, data_dir: &Path) -> std::io::Result<()> {
    let icon = write_icon(data_dir)?;
    let key = windows_registry::CURRENT_USER.create(path(id))?;
    key.set_string("DisplayName", name)?;
    key.set_string("IconUri", icon.to_string_lossy())?;
    Ok(())
}

/// Windows reads the icon from a file. An older version may have left its own there.
fn write_icon(data_dir: &Path) -> std::io::Result<PathBuf> {
    let icon = data_dir.join("icon.png");
    if fs::read(&icon).ok().as_deref() != Some(ICON) {
        fs::write(&icon, ICON)?;
    }
    Ok(icon)
}

fn xml(content: &Content) -> String {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let text = |text: &str| format!("<text>{}</text>", escape(text));
    format!(
        "<toast><visual><binding template=\"ToastGeneric\">{}{}</binding></visual></toast>",
        text(&content.title),
        if content.lines.is_empty() {
            String::new()
        } else {
            text(&content.lines.join("\n"))
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_replaces_the_icon() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("icon.png"), "of an older version").unwrap();
        let icon = write_icon(directory.path()).unwrap();
        assert_eq!(fs::read(icon).unwrap(), ICON);
    }

    #[test]
    fn senders_cannot_add_elements() {
        let content = Content {
            title: "<image src='http://example.com'/>&amp;".to_owned(),
            lines: vec!["</text>".to_owned(), "\"b\"".to_owned()],
        };
        let document = XmlDocument::new().unwrap();
        document.LoadXml(&xml(&content).into()).unwrap();
        let texts = document.GetElementsByTagName(&"text".into()).unwrap();
        assert_eq!(texts.Length().unwrap(), 2);
        let title = texts.GetAt(0).unwrap().InnerText().unwrap();
        assert_eq!(title.to_string(), content.title);
        let images = document.GetElementsByTagName(&"image".into()).unwrap();
        assert_eq!(images.Length().unwrap(), 0);
    }
}
