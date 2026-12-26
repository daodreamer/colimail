//! Tells the user about new messages (DESIGN.md section 8). Nothing here may log what they contain.

#[cfg(windows)]
#[path = "notifications/windows.rs"]
mod system;
#[cfg(not(windows))]
#[path = "notifications/unix.rs"]
mod system;

use std::sync::{Mutex, PoisonError};

use mail_engine::{
    api::Api,
    arrivals::{MailTarget, NewMail, Pace},
    preferences::MailSound,
};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{
    language::{self, Language},
    message_view, startup,
};

/// Tells the main window that [`action_take_target`] has something.
const OPEN_EVENT: &str = "open-mail";
/// How many messages a notification lists.
const LISTED: usize = 3;
/// How many characters of a sender or subject are shown.
const LONGEST: usize = 120;

/// What the main window should show next.
#[derive(Default)]
pub struct Requested(Mutex<Option<MailTarget>>);

#[derive(Debug, PartialEq, Eq)]
struct Content {
    title: String,
    /// The lines below the title.
    lines: Vec<String>,
}

/// Call this once before anything else here.
pub fn prepare(app: &AppHandle, data_dir: &std::path::Path) {
    app.manage(Requested::default());
    app.manage(system::Notifier::new(app, data_dir));
}

/// Tells the user, who does not see a window, why no mail is received: the password is needed, or
/// something is wrong.
pub fn show_closed(app: &AppHandle) {
    let language = language::current(app);
    let name = &app.package_info().name;
    let title = if startup::has_failed(app) {
        language.failed(name)
    } else {
        language.locked(name)
    };
    let content = Content {
        title,
        lines: Vec::new(),
    };
    app.state::<system::Notifier>()
        .show(app, &content, None, MailTarget::of(&[]));
}

/// Tells the user, who does not see a window, that there is a new version.
pub fn show_update(app: &AppHandle, version: &str) {
    let language = language::current(app);
    let content = Content {
        title: language.update(&app.package_info().name, version),
        lines: Vec::new(),
    };
    app.state::<system::Notifier>()
        .show(app, &content, None, MailTarget::of(&[]));
}

/// Undoes [`prepare`], for the uninstaller. `id` is the identifier of the application.
pub fn forget(id: &str) {
    system::forget(id);
}

#[cfg(windows)]
pub use system::{forget_shown, forget_value};

/// Starts to notify the user of new messages until the application ends. Must be called in a tokio
/// runtime, once the data is open.
pub fn start(app: &AppHandle) {
    let handle = app.clone();
    let announce = move |mails: Vec<NewMail>| {
        let app = handle.clone();
        tauri::async_runtime::spawn(async move {
            let preferences = app.state::<Api>().query_preferences().await;
            let Ok(preferences) = preferences else {
                return;
            };
            if preferences.notify {
                let content = content(&mails, preferences.notify_details, language::current(&app));
                let sound = Some(preferences.notify_sound);
                app.state::<system::Notifier>()
                    .show(&app, &content, sound, MailTarget::of(&mails));
            }
        });
    };
    app.state::<Api>().arrivals(Pace::default(), announce);
}

/// Removes the notifications that are still shown. A click on them could not do anything anymore.
pub fn clear(app: &AppHandle) {
    if let Some(notifier) = app.try_state::<system::Notifier>() {
        notifier.clear();
    }
}

/// Senders can write what they want, but only one short line.
fn line(text: &str) -> String {
    let visible = text.replace(char::is_control, " ");
    let words: Vec<_> = visible.split_whitespace().collect();
    let text = words.join(" ");
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

fn content(mails: &[NewMail], with_details: bool, language: Language) -> Content {
    let sender = |mail: &NewMail| {
        let from = mail.from.as_ref();
        let name = from.and_then(|from| from.name.as_deref()).map(line);
        name.filter(|name| !name.is_empty())
            .or_else(|| from.map(|from| line(&from.email)))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| language.unknown_sender().to_owned())
    };
    let subject = |mail: &NewMail| {
        let subject = mail.subject.as_deref().map(line);
        subject
            .filter(|subject| !subject.is_empty())
            .unwrap_or_else(|| language.no_subject().to_owned())
    };
    match mails {
        _ if !with_details => Content {
            title: language.new_messages(mails.len()),
            lines: Vec::new(),
        },
        [mail] => Content {
            title: sender(mail),
            lines: vec![subject(mail)],
        },
        _ => {
            // The latest are last.
            let listed = mails.iter().rev().take(LISTED);
            let mut lines: Vec<_> = listed
                .map(|mail| format!("{}{}{}", sender(mail), language.colon(), subject(mail)))
                .collect();
            if mails.len() > LISTED {
                lines.push(language.more(mails.len() - LISTED));
            }
            Content {
                title: language.new_messages(mails.len()),
                lines,
            }
        }
    }
}

/// Call this when the user has clicked a notification.
fn open(app: &AppHandle, target: MailTarget) {
    let requested = app.state::<Requested>();
    *requested.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(target);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = message_view::show_window(&app).await;
        // A window that has just been opened asks by itself.
        let _ = app.emit(OPEN_EVENT, ());
    });
}

/// Plays a sound once, so that the user hears what they choose.
#[tauri::command]
pub async fn action_play_sound(sound: MailSound) {
    // Windows returns before the end of the sound, but may have to wake the device up.
    let _ = tauri::async_runtime::spawn_blocking(move || system::play(sound)).await;
}

/// What the user has clicked. The main window gets it only once.
#[tauri::command]
pub fn action_take_target(requested: State<'_, Requested>) -> Option<MailTarget> {
    let mut requested = requested.0.lock().unwrap_or_else(PoisonError::into_inner);
    requested.take()
}

#[cfg(test)]
mod tests {
    use mail_engine::api::Person;

    use super::*;

    fn mail(name: &str, subject: Option<&str>) -> NewMail {
        NewMail {
            message_id: 1,
            account_id: 1,
            from: Some(Person {
                name: Some(name.to_owned()),
                email: "a@example.com".to_owned(),
            }),
            subject: subject.map(str::to_owned),
        }
    }

    #[test]
    fn notifications_say_what_has_arrived() {
        let one = content(&[mail("Ann", Some("Hi"))], true, Language::English);
        assert_eq!(
            (one.title.as_str(), one.lines),
            ("Ann", vec!["Hi".to_owned()])
        );
        let bare = content(&[mail(" ", None)], true, Language::Chinese);
        assert_eq!(bare.title, "a@example.com");
        assert_eq!(bare.lines, ["（无主题）"]);

        let mails: Vec<_> = (1..=5).map(|n| mail(&format!("P{n}"), Some("S"))).collect();
        let several = content(&mails, true, Language::English);
        assert_eq!(several.title, "5 new messages");
        assert_eq!(several.lines, ["P5: S", "P4: S", "P3: S", "and 2 more"]);
    }

    #[test]
    fn details_can_be_hidden() {
        for mails in [
            vec![mail("Ann", Some("Hi"))],
            vec![mail("Ann", Some("Hi")); 2],
        ] {
            let hidden = format!("{:?}", content(&mails, false, Language::Chinese));
            assert!(hidden.contains("新邮件"));
            assert!(!hidden.contains("Ann") && !hidden.contains("Hi"));
        }
    }

    #[test]
    fn senders_cannot_break_the_layout() {
        assert_eq!(line(" a\r\n\tb\u{0}\u{1b}c "), "a b c");
        assert_eq!(line(&"字".repeat(500)).chars().count(), LONGEST + 1);
    }
}
