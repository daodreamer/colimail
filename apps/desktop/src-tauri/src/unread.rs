//! The number of unread messages in the inboxes: next to the name of the application in the tray, and
//! on Windows also on the icon there and on the one in the taskbar (DESIGN.md section 8).

#[cfg(windows)]
mod badge;

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use mail_engine::api::Api;
use tauri::{AppHandle, Manager, image::Image, tray::TrayIcon};
#[cfg(windows)]
use {colimail_webview2::taskbar, tauri::WebviewWindow, tracing::warn};

use crate::tray;
#[cfg(windows)]
use crate::{language, message_view};

/// The shortest time between two numbers while much changes.
const PAUSE: Duration = Duration::from_millis(500);

/// Without data, because it is locked or cannot be opened, the number is 0.
#[derive(Default)]
pub struct Unread(Mutex<State>);

#[derive(Default)]
struct State {
    count: u32,
    /// The application ends.
    is_over: bool,
    shown: Shown,
}

/// What was handed to the system. Drawing the same again would only make the icons flicker.
#[derive(Default)]
struct Shown {
    tooltip: Option<String>,
    #[cfg(windows)]
    tray: Option<Look>,
    #[cfg(windows)]
    button: Option<(Look, String)>,
}

/// What an icon shows and how large it is.
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct Look {
    label: Option<String>,
    side: u32,
}

/// Remembers `new`. Returns whether it is something else than before.
fn replace<T: PartialEq>(old: &mut Option<T>, new: T) -> bool {
    let is_new = old.as_ref() != Some(&new);
    *old = Some(new);
    is_new
}

/// What fits on an icon.
#[cfg(windows)]
fn label(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".to_owned()),
    }
}

fn state(app: &AppHandle) -> MutexGuard<'_, State> {
    let unread = app.state::<Unread>().inner();
    unread.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Follows the number until the application ends. Must be called in a tokio runtime, once the data is
/// open.
pub fn start(app: &AppHandle) {
    let handle = app.clone();
    app.state::<Api>().unread(PAUSE, move |count| {
        state(&handle).count = count;
        show(&handle);
    });
}

pub fn count(app: &AppHandle) -> u32 {
    let state = state(app);
    if state.is_over { 0 } else { state.count }
}

/// Removes the number, because the application ends. Must be called on the main thread.
pub fn forget(app: &AppHandle) {
    if app.try_state::<Unread>().is_some() {
        state(app).is_over = true;
        show_now(app);
    }
}

/// Shows the current number wherever something else is shown.
pub fn show(app: &AppHandle) {
    let handle = app.clone();
    // Only fails if the application has ended.
    let _ = app.run_on_main_thread(move || show_now(&handle));
}

/// The lock is never held while the system is called, because that could call back.
fn show_now(app: &AppHandle) {
    let tooltip = tray::tooltip(app);
    if let Some(tray) = tray::icon(app) {
        if replace(&mut state(app).shown.tooltip, tooltip.clone())
            && tray.set_tooltip(Some(tooltip)).is_err()
        {
            state(app).shown.tooltip = None;
        }
        #[cfg(windows)]
        {
            let look = look(app);
            if replace(&mut state(app).shown.tray, look.clone())
                && tray.set_icon(Some(badge::tray(&look))).is_err()
            {
                // There is no taskbar now. It tells when it is back.
                state(app).shown.tray = None;
            }
        }
    }
    #[cfg(windows)]
    show_on_button(app);
}

#[cfg(windows)]
fn look(app: &AppHandle) -> Look {
    Look {
        label: label(count(app)),
        side: badge::side(taskbar::icon_size()),
    }
}

/// Only the main window has the number: the others are for writing.
#[cfg(windows)]
fn show_on_button(app: &AppHandle) {
    let Some(window) = message_view::window(app).and_then(|window| window.hwnd().ok()) else {
        state(app).shown.button = None;
        return;
    };
    let look = look(app);
    let description = match count(app) {
        0 => String::new(),
        count => language::current(app).unread(count),
    };
    if replace(
        &mut state(app).shown.button,
        (look.clone(), description.clone()),
    ) {
        let picture = badge::button(&look);
        let picture = picture.as_ref().map(|image| (image.rgba(), image.width()));
        if let Err(error) = taskbar::show_on_button(window, picture, &description) {
            // Also if there is no taskbar.
            warn!(%error, "cannot show the number in the taskbar");
            state(app).shown.button = None;
        }
    }
}

/// The icon for the tray when it is created.
pub fn tray_icon(app: &AppHandle) -> Image<'static> {
    #[cfg(windows)]
    return badge::tray(&look(app));
    #[cfg(not(windows))]
    {
        let _ = app;
        // The icon of the window is only noise at this size.
        tauri::include_image!("./icons/tray.png")
    }
}

/// Draws the icons again when the taskbar or the size of icons is another one.
#[cfg(windows)]
pub fn watch_tray(app: &AppHandle, tray: &TrayIcon) {
    let handle = app.clone();
    let watching = tray.with_inner_tray_icon(move |tray| {
        let window = windows::Win32::Foundation::HWND(tray.window_handle());
        taskbar::watch(window, move |change| on_change(&handle, change))
    });
    if !matches!(watching, Ok(Ok(()))) {
        warn!("the icon in the tray does not notice a new taskbar");
    }
}

#[cfg(not(windows))]
pub fn watch_tray(_app: &AppHandle, _tray: &TrayIcon) {}

/// The button of a window can only show something after the taskbar has said that it is there.
#[cfg(windows)]
pub fn watch_window(app: &AppHandle, window: &WebviewWindow) {
    let handle = app.clone();
    let window = window.clone();
    let _ = app.run_on_main_thread(move || {
        let watching = window.hwnd().map(|window| {
            let handle = handle.clone();
            taskbar::watch(window, move |change| on_change(&handle, change))
        });
        if !matches!(watching, Ok(Ok(()))) {
            warn!("the window does not notice a new taskbar");
        }
        // The button may be older than this.
        state(&handle).shown.button = None;
        show_now(&handle);
    });
}

/// Windows waits for the end of this, so the work is done later.
#[cfg(windows)]
fn on_change(app: &AppHandle, change: taskbar::Change) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if change == taskbar::Change::Taskbar {
            state(&app).shown = Shown::default();
        }
        show(&app);
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn large_numbers_are_short() {
        assert_eq!(label(0), None);
        for (count, expected) in [
            (1, "1"),
            (12, "12"),
            (99, "99"),
            (100, "99+"),
            (u32::MAX, "99+"),
        ] {
            assert_eq!(label(count).as_deref(), Some(expected));
        }
    }

    #[test]
    fn only_another_look_is_drawn() {
        let look = |count, side| Look {
            label: label(count),
            side,
        };
        let mut shown = None;
        let drawn: Vec<_> = [
            (0, 16),
            (0, 16),
            (5, 16),
            (100, 16),
            (101, 16),
            (5000, 16),
            (5000, 24),
        ]
        .into_iter()
        .map(|(count, side)| replace(&mut shown, look(count, side)))
        .collect();
        assert_eq!(drawn, [true, false, true, true, false, false, true]);
    }
}
