//! What happens to messages that still have to be sent when the last window is closed. They are safe
//! in the database and sent after the next start, but the user would not expect to wait for that.
//! So the application gets a moment to send them, and asks if that is not enough.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use mail_engine::api::Api;
use tauri::{AppHandle, Emitter, ExitRequestApi, Manager, State};
use tokio::time::sleep;

use crate::{Answer, message_view};

/// Tells the main window that the question has come up or is gone.
const EVENT: &str = "quit";
/// How long the application goes on without a window before it asks. Usually, everything is sent
/// then.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long to wait for a message that is just being sent, after the user has decided to quit.
/// Otherwise, nobody would know whether it was sent.
const LAST_MOMENT: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(100);

/// Whether the user was asked and has not answered yet.
#[derive(Default)]
pub struct Quitting(AtomicBool);

fn has_unsent(app: &AppHandle) -> bool {
    let api = app.state::<Api>().inner().clone();
    let count = tauri::async_runtime::block_on(async move { api.count_unsent().await });
    // If the database cannot be read, waiting would not help.
    count.is_ok_and(|count| count > 0)
}

async fn is_done(app: &AppHandle) -> bool {
    let count = app.state::<Api>().count_unsent().await;
    count.is_ok_and(|count| count == 0)
}

/// Call this when the last window is gone.
pub fn last_window_closed(app: &AppHandle, exit: &ExitRequestApi) {
    if !has_unsent(app) {
        return;
    }
    exit.prevent_exit();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let steps = PATIENCE.as_millis() / PAUSE.as_millis();
        for _ in 0..steps {
            if !app.webview_windows().is_empty() {
                // Something has opened one again.
                return;
            }
            if is_done(&app).await {
                app.exit(0);
                return;
            }
            sleep(PAUSE).await;
        }
        ask(&app);
    });
}

/// Call this when the main window should close. Returns whether it has to stay for the question.
pub fn must_stay(app: &AppHandle) -> bool {
    let is_last = app.webview_windows().len() <= 1;
    if !is_last || !has_unsent(app) {
        return false;
    }
    ask(app);
    true
}

/// Shows the question in the main window. If everything is sent before there is an answer, the
/// application ends.
fn ask(app: &AppHandle) {
    let was_asked = app.state::<Quitting>().0.swap(true, Ordering::AcqRel);
    let _ = app.emit(EVENT, ());
    if was_asked {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if message_view::show_window(&app).is_err() {
            app.exit(0);
            return;
        }
        while app.state::<Quitting>().0.load(Ordering::Acquire) {
            if is_done(&app).await {
                app.exit(0);
                return;
            }
            sleep(PAUSE).await;
        }
    });
}

/// Whether the main window should ask.
#[tauri::command]
pub fn query_quitting(quitting: State<'_, Quitting>) -> bool {
    quitting.0.load(Ordering::Acquire)
}

/// The user wants to go on.
#[tauri::command]
pub fn action_stay(app: AppHandle, quitting: State<'_, Quitting>) {
    quitting.0.store(false, Ordering::Release);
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
    app.exit(0);
    Ok(())
}
