//! How the application ends. Closing windows does not end it while there is an icon in the tray.
//!
//! Windows for writing save their messages first. The outbox gets a moment to be sent, and the user
//! is asked if that is not enough, or if a message should be sent in the next hours. Drafts also get a moment, without a question.

use std::{
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mail_engine::api::Api;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tokio::time::{Instant, sleep, timeout};

use crate::{Answer, compose_window, message_view, printing, saving::Saves, tray, updates};

/// Tells the main window that the question has come up or is gone.
const EVENT: &str = "quit";
/// How long windows for writing get to save.
const SAVING: Duration = Duration::from_secs(5);
/// How long to wait for the outbox before asking the user.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long it goes on for drafts.
const DRAFTS: Duration = Duration::from_secs(10);
/// How long to wait for attachments that are being saved.
const FILES: Duration = Duration::from_secs(10);
/// How long to wait for a message that is just being sent. Otherwise its result would be unknown.
const LAST_MOMENT: Duration = Duration::from_secs(10);
/// How long closing the database can take.
const CLOSING: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Running,
    /// The user wants to quit, and there is something to wait for.
    Leaving,
    /// The user was asked and has not answered yet.
    Asking,
}

#[derive(Default)]
pub struct Quitting {
    phase: Mutex<Phase>,
    /// Whether an update is installed at the end.
    updates: AtomicBool,
    is_ending: AtomicBool,
}

impl Quitting {
    fn phase(&self) -> Phase {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns what it was before.
    fn set(&self, phase: Phase) -> Phase {
        if phase == Phase::Running {
            // The user goes on, and may want to quit later without the update.
            self.updates.store(false, Ordering::Relaxed);
        }
        let mut current = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut current, phase)
    }
}

/// If the database cannot be read, or is still locked, waiting would not help.
async fn has_unsent(app: &AppHandle) -> bool {
    let Some(api) = app.try_state::<Api>() else {
        return false;
    };
    api.count_unsent().await.is_ok_and(|count| count > 0)
}

/// Whether a message would miss its time soon if the application stays closed.
async fn has_scheduled(app: &AppHandle) -> bool {
    let Some(api) = app.try_state::<Api>() else {
        return false;
    };
    api.count_scheduled_soon()
        .await
        .is_ok_and(|count| count > 0)
}

async fn has_drafts(app: &AppHandle) -> bool {
    let Some(api) = app.try_state::<Api>() else {
        return false;
    };
    api.count_uploading().await.is_ok_and(|count| count > 0)
}

/// Call this when the last window is gone. Ends the application if nobody could open another one.
pub fn last_window_closed(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let is_over = app.state::<Quitting>().phase() == Phase::Running
            && !tray::is_usable(&app).await
            && app.webview_windows().is_empty();
        if is_over {
            request(&app);
        }
    });
}

/// Ends the application, but not at once if there is something left to do.
pub fn request(app: &AppHandle) {
    let quitting = app.state::<Quitting>();
    match quitting.phase() {
        Phase::Running => {
            quitting.set(Phase::Leaving);
            let app = app.clone();
            tauri::async_runtime::spawn(async move { leave(&app).await });
        }
        Phase::Leaving => {}
        Phase::Asking => tray::open(app),
    }
}

/// Lets the menu of macOS, its key and the Dock do the same as [`request`]. Otherwise they would end
/// the process at once. Logging out still does.
#[cfg(target_os = "macos")]
pub fn catch_system(app: &AppHandle) {
    let app = app.clone();
    if !colimail_macos::ask_before_quitting(move || request(&app)) {
        tracing::warn!("macOS can end the application without a question");
    }
}

/// Like [`request`], but installs the update that was downloaded once nothing is left to do.
pub fn request_for_update(app: &AppHandle) {
    app.state::<Quitting>()
        .updates
        .store(true, Ordering::Relaxed);
    request(app);
}

/// Only the first call may end the process: a second one would interrupt an installation.
async fn end(app: &AppHandle) {
    let quitting = app.state::<Quitting>();
    if quitting.is_ending.swap(true, Ordering::Relaxed) {
        return;
    }
    if quitting.updates.load(Ordering::Relaxed) {
        let handle = app.clone();
        // It takes a while and blocks.
        let install = move || updates::install(&handle);
        if tauri::async_runtime::spawn_blocking(install).await.is_ok() {
            return;
        }
    }
    app.exit(0);
}

async fn leave(app: &AppHandle) {
    let stay = || app.state::<Quitting>().set(Phase::Running);
    if let Some(window) = close_compositions(app).await {
        // It says what is wrong, or waits for a file.
        stay();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    if !files_are_saved(app).await {
        stay();
        // It says which ones are missing.
        let _ = message_view::show_window(app).await;
        return;
    }
    // They only show what is somewhere else as well.
    for window in app
        .webview_windows()
        .values()
        .filter(|it| printing::is_page(it))
    {
        let _ = window.destroy();
    }
    let main = message_view::window(app);
    if main.is_some() && (has_unsent(app).await || has_scheduled(app).await) {
        ask(app).await;
        return;
    }
    if let Some(window) = main {
        let _ = window.destroy();
        // Until then, it would look as if somebody had opened it.
        let _ = timeout(SAVING, async {
            while !app.webview_windows().is_empty() {
                sleep(PAUSE).await;
            }
        })
        .await;
    }
    let start = Instant::now();
    loop {
        if !app.webview_windows().is_empty() {
            // The user has opened one again.
            stay();
            return;
        }
        let is_unsent = has_unsent(app).await;
        let is_asked = if is_unsent {
            start.elapsed() > PATIENCE
        } else {
            has_scheduled(app).await
        };
        if is_asked {
            ask(app).await;
            return;
        }
        if !is_unsent && (start.elapsed() > DRAFTS || !has_drafts(app).await) {
            end(app).await;
            return;
        }
        sleep(PAUSE).await;
    }
}

/// Waits for attachments that are being saved. Returns whether all were saved.
async fn files_are_saved(app: &AppHandle) -> bool {
    let Some(saves) = app.try_state::<Saves>() else {
        return true;
    };
    let failures = saves.failures();
    let start = Instant::now();
    while saves.is_running() && start.elapsed() < FILES {
        sleep(PAUSE).await;
    }
    saves.failures() == failures
}

/// Closes the windows for writing. Returns one that has to stay open.
async fn close_compositions(app: &AppHandle) -> Option<WebviewWindow> {
    let open = || {
        let windows = app.webview_windows().into_values();
        windows.filter(compose_window::is_composition)
    };
    for window in open() {
        let _ = window.close();
    }
    let start = Instant::now();
    while start.elapsed() < SAVING {
        open().next()?;
        sleep(PAUSE).await;
    }
    open().next()
}

/// Shows the question in the main window. The application ends without an answer once everything is
/// sent.
async fn ask(app: &AppHandle) {
    app.state::<Quitting>().set(Phase::Asking);
    let _ = app.emit(EVENT, ());
    if message_view::show_window(app).await.is_err() {
        end(app).await;
        return;
    }
    while app.state::<Quitting>().phase() == Phase::Asking {
        if message_view::window(app).is_none() {
            // Closing the window is no answer.
            app.state::<Quitting>().set(Phase::Running);
            last_window_closed(app);
            return;
        }
        if !has_unsent(app).await && !has_scheduled(app).await {
            end(app).await;
            return;
        }
        sleep(PAUSE).await;
    }
}

/// Call this right before the process ends, whatever the reason is.
pub fn finish(app: &AppHandle) {
    let Some(api) = app.try_state::<Api>() else {
        return;
    };
    let api = api.inner().clone();
    // If it takes too long, the next start recovers the database.
    let close = async move { timeout(CLOSING, api.close()).await };
    let _ = tauri::async_runtime::block_on(close);
}

/// The user has chosen to quit in the main window.
#[tauri::command]
pub fn action_request_quit(app: AppHandle) {
    request(&app);
}

/// Whether the main window should ask.
#[tauri::command]
pub fn query_quitting(quitting: State<'_, Quitting>) -> bool {
    quitting.phase() == Phase::Asking
}

/// The user wants to go on.
#[tauri::command]
pub fn action_stay(app: AppHandle, quitting: State<'_, Quitting>) {
    quitting.set(Phase::Running);
    let _ = app.emit(EVENT, ());
}

/// Ends the application. What was not sent stays in the outbox for the next start.
#[tauri::command]
pub async fn action_quit(app: AppHandle, api: State<'_, Api>) -> Answer<()> {
    let steps = LAST_MOMENT.as_millis() / PAUSE.as_millis();
    for _ in 0..steps {
        if !api.is_sending().await.unwrap_or(false) {
            break;
        }
        sleep(PAUSE).await;
    }
    end(&app).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// `colimail-macos` tests the rest. Without this call, nobody is asked.
    #[test]
    fn the_system_is_caught_at_the_start() {
        assert!(include_str!("main.rs").contains("quit::catch_system(app.handle());"));
    }
}
