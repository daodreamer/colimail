//! Linux and macOS.

use std::path::Path;
#[cfg(target_os = "macos")]
use std::{
    fs, io,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Mutex, PoisonError},
};

use mail_engine::{arrivals::MailTarget, preferences::MailSound};
use notify_rust::Notification;
#[cfg(target_os = "macos")]
use notify_rust::NotificationResponse;
use tauri::AppHandle;

use super::{Content, open};

#[cfg(target_os = "macos")]
const SOUNDS: [MailSound; 4] = [
    MailSound::Wings,
    MailSound::Bird,
    MailSound::Layers,
    MailSound::Paper,
];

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
        sound: Option<MailSound>,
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
            show(&mut notification, sound, || open(&app, target));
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
        Ok(()) => {
            if !colimail_macos::show_notifications_in_front() {
                tracing::warn!("there are no notifications while a window is in front");
            }
            true
        }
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
fn show(notification: &mut Notification, _sound: Option<MailSound>, open: impl FnOnce()) {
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
fn show(notification: &mut Notification, sound: Option<MailSound>, open: impl FnOnce()) {
    let own = sound.and_then(|sound| {
        let file = sounds().and_then(|directory| provide(&directory, sound));
        match file {
            Ok(_) => Some(wave(sound).0),
            Err(error) => {
                tracing::warn!(%error, "cannot provide a sound");
                None
            }
        }
    });
    // It would be silent without a name. This one is the sound of the system.
    notification.sound_name(own.unwrap_or("NSUserNotificationDefaultSoundName"));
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
#[cfg(target_os = "linux")]
pub fn play(_sound: MailSound) {}

/// The name and the content of a sound, which is made by `sounds/make.py`.
#[cfg(target_os = "macos")]
fn wave(sound: MailSound) -> (&'static str, &'static [u8]) {
    match sound {
        MailSound::Wings => ("Colimail Wings", include_bytes!("../../sounds/wings.wav")),
        MailSound::Bird => (
            "Colimail Hummingbird",
            include_bytes!("../../sounds/bird.wav"),
        ),
        MailSound::Layers => ("Colimail Layers", include_bytes!("../../sounds/layers.wav")),
        MailSound::Paper => ("Colimail Paper", include_bytes!("../../sounds/paper.wav")),
    }
}

/// Where the system looks for the sounds of notifications. It should look in the bundle as well, but does
/// not (macOS 27). It plays them itself, so "do not disturb" and what the user has chosen for the
/// application count.
#[cfg(target_os = "macos")]
fn sounds() -> io::Result<PathBuf> {
    let home = dirs::home_dir().ok_or(io::ErrorKind::NotFound)?;
    Ok(home.join("Library/Sounds"))
}

/// Puts a sound where the system finds it, unless it is there. An older version may have left its own.
#[cfg(target_os = "macos")]
fn provide(directory: &Path, sound: MailSound) -> io::Result<PathBuf> {
    let (name, content) = wave(sound);
    let file = directory.join(name).with_extension("wav");
    if fs::read(&file).ok().as_deref() != Some(content) {
        fs::create_dir_all(directory)?;
        fs::write(&file, content)?;
    }
    Ok(file)
}

/// Stops the sound that this has started before, as somebody clicks from one to the next.
#[cfg(target_os = "macos")]
pub fn play(sound: MailSound) {
    static PLAYING: Mutex<Option<Child>> = Mutex::new(None);
    let mut playing = PLAYING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(mut last) = playing.take() {
        // It has usually ended by itself. Waiting removes it from the list of processes.
        let _ = last.kill();
        let _ = last.wait();
    }
    let file = sounds().and_then(|directory| provide(&directory, sound));
    let started = file.and_then(|file| {
        Command::new("/usr/bin/afplay")
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    match started {
        Ok(child) => *playing = Some(child),
        Err(error) => tracing::warn!(%error, "cannot play a sound"),
    }
}

/// Removes the sounds.
#[cfg(target_os = "macos")]
pub fn forget(_id: &str) {
    let Ok(directory) = sounds() else {
        return;
    };
    for sound in SOUNDS {
        // Most of them were never used.
        let _ = fs::remove_file(directory.join(wave(sound).0).with_extension("wav"));
    }
}

/// The system has nothing to forget here.
#[cfg(target_os = "linux")]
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

    #[test]
    fn every_sound_is_put_where_the_system_finds_it() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("Library/Sounds");
        let mut files: Vec<_> = SOUNDS
            .map(|sound| provide(&directory, sound).unwrap())
            .to_vec();
        for (sound, file) in SOUNDS.into_iter().zip(&files) {
            let (name, content) = wave(sound);
            assert_eq!(file.file_stem().unwrap(), name);
            assert!(content.starts_with(b"RIFF"));
            assert_eq!(fs::read(file).unwrap(), content);
        }
        files.sort();
        files.dedup();
        assert_eq!(files.len(), SOUNDS.len());

        // What an older version has left is replaced, and what is there already is not written again.
        fs::write(&files[0], "old").unwrap();
        let _ = SOUNDS.map(|sound| provide(&directory, sound).unwrap());
        assert!(fs::read(&files[0]).unwrap().starts_with(b"RIFF"));
        let written = fs::metadata(&files[1]).unwrap().modified().unwrap();
        let _ = SOUNDS.map(|sound| provide(&directory, sound).unwrap());
        assert_eq!(
            fs::metadata(&files[1]).unwrap().modified().unwrap(),
            written
        );
    }
}
