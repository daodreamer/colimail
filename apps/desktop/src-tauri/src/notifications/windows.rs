//! Windows only shows notifications of applications that it knows by an ID. An installer gives it to
//! the shortcut in the start menu. Without that, a key in the registry does the same, which also
//! works for development builds.
//!
//! Windows does not play sounds of applications that are not packaged. So we play ours, next to a
//! notification without one, but only if it is certain that Windows would have made a sound. Whenever
//! that is not certain, the notification has the sound of the system, and Windows decides (D-138).

use std::{
    collections::VecDeque,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use colimail_webview2::sound;
use mail_engine::{arrivals::MailTarget, preferences::MailSound};
use tauri::AppHandle;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotificationMode,
    },
    Win32::Foundation::ERROR_FILE_NOT_FOUND,
    core::HSTRING,
};
use windows_registry::{CURRENT_USER, Key};

use super::{Content, open};

/// Windows only reports clicks while the object exists. This is also how many notifications of an
/// application it keeps.
const KEPT: usize = 20;
/// If Windows shows no banner, it says that the notification is over within 20 ms.
const HIDDEN_WITHIN: Duration = Duration::from_millis(250);
/// What the user has chosen in the settings of Windows, for all applications, and below it, in a key
/// with its ID, for each. Only Windows writes there.
const CHOICES: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
/// What notifications play that do not ask for anything else, in the sound scheme of the user.
const USUAL_SOUND: &str = r"AppEvents\Schemes\Apps\.Default\Notification.Default\.Current";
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

    /// Without a sound of ours, it has that of the system.
    pub fn show(
        &self,
        app: &AppHandle,
        content: &Content,
        sound: Option<MailSound>,
        target: MailTarget,
    ) {
        let sound = sound.filter(|_| self.makes_sounds().unwrap_or(false));
        // Why it fails does not matter to the user, who may have turned them off in the system.
        let _ = self.try_show(app, content, sound, target);
    }

    /// Whether Windows would certainly play a sound now. Most of what can be in the way are choices
    /// of the user, such as "do not disturb", or an application that fills the screen.
    fn makes_sounds(&self) -> windows::core::Result<bool> {
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&self.id)?;
        // Older versions of Windows do not tell the mode, which is an error here.
        let mode = ToastNotificationManager::GetDefault()?.NotificationMode()?;
        Ok(notifier.Setting()? == NotificationSetting::Enabled
            && mode == ToastNotificationMode::Unrestricted
            && sound::is_expected()
            && has_sounds(CURRENT_USER, &self.id.to_string_lossy()))
    }

    fn try_show(
        &self,
        app: &AppHandle,
        content: &Content,
        sound: Option<MailSound>,
        target: MailTarget,
    ) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&xml(content, sound.is_some()).into())?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        toast.SetGroup(&self.group)?;
        let app = app.clone();
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            open(&app, target);
            Ok(())
        }))?;
        let (hidden, is_hidden) = mpsc::channel();
        toast.Dismissed(&TypedEventHandler::new(move |_, _| {
            // Nobody waits for it later.
            let _ = hidden.send(());
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&self.id)?.Show(&toast)?;
        if let Some(sound) = sound {
            thread::spawn(move || {
                if is_hidden.recv_timeout(HIDDEN_WITHIN) == Err(RecvTimeoutError::Timeout) {
                    play(sound);
                }
            });
        }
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

/// Made by `sounds/make.py`.
fn wave(sound: MailSound) -> &'static [u8] {
    match sound {
        MailSound::Wings => include_bytes!("../../sounds/wings.wav"),
        MailSound::Bird => include_bytes!("../../sounds/bird.wav"),
        MailSound::Layers => include_bytes!("../../sounds/layers.wav"),
        MailSound::Paper => include_bytes!("../../sounds/paper.wav"),
    }
}

pub fn play(sound: MailSound) {
    // It fails if there is no device for sound. The user knows that.
    let _ = sound::play(wave(sound));
}

fn path(id: &str) -> String {
    format!(r"Software\Classes\AppUserModelId\{id}")
}

pub fn forget(id: &str) {
    let _ = CURRENT_USER.remove_tree(path(id));
}

/// Whether the user lets notifications make sounds, those of this application and all of them.
fn has_sounds(user: &Key, id: &str) -> bool {
    // There is no value as long as nothing was changed. Whatever else is not understood is a no.
    let is_missing =
        |error: &windows::core::Error| error.code() == ERROR_FILE_NOT_FOUND.to_hresult();
    let all = user
        .open(CHOICES)
        .and_then(|key| key.get_u32("NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND"));
    // Turned off, this is empty.
    let own = user
        .open(format!(r"{CHOICES}\{id}"))
        .and_then(|key| key.get_value("SoundFile"));
    // It is empty in a scheme without sounds.
    let usual = user.open(USUAL_SOUND).and_then(|key| key.get_string(""));
    all.map_or_else(|error| is_missing(&error), |allowed| allowed == 1)
        && own.is_err_and(|error| is_missing(&error))
        && usual.is_ok_and(|file| !file.is_empty())
}

/// Removes the notifications of an application from the list of the system. They name senders.
pub fn forget_shown(id: &str) {
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.ClearWithId(&id.into());
    }
}

/// Deletes a value in the registry of the user. It may not be there.
pub fn forget_value(key: &str, name: &str) {
    let key = CURRENT_USER.options().write().open(key);
    let _ = key.and_then(|key| key.remove_value(name));
}

fn register(id: &str, name: &str, data_dir: &Path) -> std::io::Result<()> {
    let icon = write_icon(data_dir)?;
    let key = CURRENT_USER.create(path(id))?;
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

fn xml(content: &Content, is_silent: bool) -> String {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let text = |text: &str| format!("<text>{}</text>", escape(text));
    format!(
        "<toast><visual><binding template=\"ToastGeneric\">{}{}</binding></visual>{}</toast>",
        text(&content.title),
        if content.lines.is_empty() {
            String::new()
        } else {
            text(&content.lines.join("\n"))
        },
        if is_silent {
            "<audio silent=\"true\"/>"
        } else {
            ""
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
        document.LoadXml(&xml(&content, false).into()).unwrap();
        let texts = document.GetElementsByTagName(&"text".into()).unwrap();
        assert_eq!(texts.Length().unwrap(), 2);
        let title = texts.GetAt(0).unwrap().InnerText().unwrap();
        assert_eq!(title.to_string(), content.title);
        let images = document.GetElementsByTagName(&"image".into()).unwrap();
        assert_eq!(images.Length().unwrap(), 0);
    }

    /// Under a key of its own, not in the settings of the user.
    #[test]
    fn sounds_are_only_made_where_windows_makes_them() {
        let path = format!(r"Software\Colimail test {}", std::process::id());
        let user = CURRENT_USER.create(&path).unwrap();
        // What cannot be read is a no.
        assert!(!has_sounds(&user, "id"));
        let usual = user.create(USUAL_SOUND).unwrap();
        usual.set_string("", r"C:\some.wav").unwrap();
        assert!(has_sounds(&user, "id"));

        let own = user.create(format!(r"{CHOICES}\id")).unwrap();
        assert!(has_sounds(&user, "id"));
        own.set_string("SoundFile", "").unwrap();
        assert!(!has_sounds(&user, "id"));
        assert!(has_sounds(&user, "another"));
        own.remove_value("SoundFile").unwrap();
        assert!(has_sounds(&user, "id"));

        let all = user.create(CHOICES).unwrap();
        let name = "NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND";
        for (allowed, expected) in [(0, false), (1, true)] {
            all.set_u32(name, allowed).unwrap();
            assert_eq!(has_sounds(&user, "id"), expected);
        }
        all.set_string(name, "?").unwrap();
        assert!(!has_sounds(&user, "id"));
        all.remove_value(name).unwrap();

        usual.set_string("", "").unwrap();
        assert!(!has_sounds(&user, "id"));
        CURRENT_USER.remove_tree(&path).unwrap();
    }

    #[test]
    fn a_notification_is_only_silent_if_ours_is_played() {
        let content = Content {
            title: "A".to_owned(),
            lines: Vec::new(),
        };
        let audio = |is_silent| {
            let document = XmlDocument::new().unwrap();
            document.LoadXml(&xml(&content, is_silent).into()).unwrap();
            document.GetElementsByTagName(&"audio".into()).unwrap()
        };
        assert_eq!(audio(false).Length().unwrap(), 0);
        let silent = audio(true).GetAt(0).unwrap().Attributes().unwrap();
        let silent = silent.GetNamedItem(&"silent".into()).unwrap();
        assert_eq!(silent.InnerText().unwrap().to_string(), "true");
    }

    #[test]
    fn every_sound_is_a_short_wave() {
        let mut all: Vec<_> = [
            MailSound::Wings,
            MailSound::Bird,
            MailSound::Layers,
            MailSound::Paper,
        ]
        .map(wave)
        .to_vec();
        for sound in &all {
            assert!(sound.starts_with(b"RIFF") && sound.len() < 200_000);
        }
        all.dedup();
        assert_eq!(all.len(), 4);
    }
}
