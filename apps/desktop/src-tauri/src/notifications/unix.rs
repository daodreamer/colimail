//! Linux and macOS.

use std::path::Path;

use mail_engine::{arrivals::MailTarget, preferences::MailSound};
use notify_rust::Notification;
#[cfg(target_os = "macos")]
use notify_rust::NotificationResponse;
use tauri::AppHandle;

use super::{Content, open};

pub struct Notifier {
    name: String,
    /// Whether the system knows who is asking. See [`introduce`].
    is_known: bool,
}

impl Notifier {
    pub fn new(app: &AppHandle, _data_dir: &Path) -> Self {
        Self {
            name: app.package_info().name.clone(),
            is_known: introduce(&app.config().identifier),
        }
    }

    pub fn show(
        &self,
        app: &AppHandle,
        content: &Content,
        _sound: Option<MailSound>,
        target: MailTarget,
    ) {
        if !self.is_known {
            return;
        }
        let mut notification = Notification::new();
        notification.appname(&self.name).summary(&content.title);
        let body = content.lines.join("\n");
        let app = app.clone();
        // This waits until the notification is closed.
        std::thread::spawn(move || {
            let body = if understands_markup() {
                body.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            } else {
                body
            };
            notification.body(&body);
            show(&mut notification, || open(&app, target));
        });
    }

    /// The system removes them.
    pub fn clear(&self) {}
}

/// Everybody may show notifications here.
#[cfg(target_os = "linux")]
fn introduce(_id: &str) -> bool {
    true
}

/// Says once which application the notifications are from. Without this, the library looks for an
/// application with a name that does not exist, the system asks the user where that is, and no
/// notification is ever shown.
#[cfg(target_os = "macos")]
fn introduce(id: &str) -> bool {
    // The library would give the whole process the identity of another application if the system
    // does not know this one, as when it was started by `tauri dev`.
    if !std::env::current_exe().is_ok_and(|program| is_bundled(&program)) {
        tracing::warn!("there are no notifications, because this is not an application bundle");
        return false;
    }
    match notify_rust::set_application(id) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "there are no notifications");
            false
        }
    }
}

/// Whether a program is the one of an application bundle, as `Name.app/Contents/MacOS/name`.
#[cfg(target_os = "macos")]
fn is_bundled(program: &Path) -> bool {
    let mut around = program.ancestors().skip(1);
    around
        .next()
        .is_some_and(|dir| dir.ends_with("Contents/MacOS"))
        && around
            .nth(1)
            .and_then(Path::extension)
            .is_some_and(|extension| extension == "app")
}

/// Without this check, a sender could put a picture from a server into the notification.
#[cfg(target_os = "linux")]
fn understands_markup() -> bool {
    notify_rust::get_capabilities()
        .is_ok_and(|all| all.iter().any(|capability| capability == "body-markup"))
}

#[cfg(target_os = "macos")]
fn understands_markup() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn show(notification: &mut Notification, open: impl FnOnce()) {
    // The name is the one of a click on the notification itself.
    notification.action("default", "Open");
    if let Ok(shown) = notification.show() {
        shown.wait_for_action(|action| {
            if action == "default" {
                open();
            }
        });
    }
}

#[cfg(target_os = "macos")]
fn show(notification: &mut Notification, open: impl FnOnce()) {
    // It would be silent without a name.
    notification.sound_name("NSUserNotificationDefaultSoundName");
    // A click brings the application to the front, but does not open a window if there is none.
    let shown = notification.show().and_then(|shown| {
        shown.wait_for_response(|response: &NotificationResponse| {
            if matches!(response, NotificationResponse::Default) {
                open();
            }
        })
    });
    if let Err(error) = shown {
        tracing::warn!(%error, "cannot show a notification");
    }
}

/// Notifications have the sound of the system here, so there is nothing to choose.
pub fn play(_sound: MailSound) {}

/// The system has nothing to forget here.
pub fn forget(_id: &str) {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn only_an_application_bundle_introduces_itself() {
        let is_bundled = |path: &str| is_bundled(Path::new(path));
        assert!(is_bundled(
            "/Applications/Colimail.app/Contents/MacOS/colimail"
        ));
        assert!(!is_bundled("/code/target/debug/colimail-desktop"));
        assert!(!is_bundled("/code/Contents/MacOS/colimail"));
        assert!(!is_bundled("/Colimail.app/Contents/Resources/colimail"));
        // The program that runs the tests is in no bundle, so this must not reach the system.
        assert!(!introduce("com.example.nobody"));
    }
}
