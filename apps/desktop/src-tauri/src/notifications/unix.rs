//! Linux and macOS. On macOS, a click only brings the application to the front, which opens the
//! main window ([`tauri::RunEvent::Reopen`]).

use std::path::Path;

use mail_engine::{arrivals::MailTarget, preferences::MailSound};
use notify_rust::Notification;
use tauri::AppHandle;

use super::{Content, open};

pub struct Notifier {
    name: String,
}

impl Notifier {
    pub fn new(app: &AppHandle, _data_dir: &Path) -> Self {
        Self {
            name: app.package_info().name.clone(),
        }
    }

    pub fn show(
        &self,
        app: &AppHandle,
        content: &Content,
        _sound: Option<MailSound>,
        target: MailTarget,
    ) {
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
fn show(notification: &mut Notification, _open: impl FnOnce()) {
    let _ = notification.show();
}

/// Notifications have the sound of the system here, so there is nothing to choose.
pub fn play(_sound: MailSound) {}

/// The system has nothing to forget here.
pub fn forget(_id: &str) {}
