//! Links of the kind `mailto:` that the system gives to the application, because the user has chosen it
//! for that (DESIGN.md section 12). They come from any web page, so they only open a window for
//! writing, as links in messages do. Nothing is sent.

use std::sync::{Mutex, PoisonError};

use mail_engine::api::Api;
use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use crate::{compose_window, tray};

/// The link that has to wait until the user has entered the master password. The last one counts.
#[derive(Default)]
pub struct Waiting(Mutex<Option<String>>);

/// Opens a window for writing. If that is not possible, the main window says why.
pub fn open(app: &AppHandle, link: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let api = app.try_state::<Api>().map(|api| api.inner().clone());
        match api {
            Some(api) => match compose_window::compose_link(&app, &api, &link, None).await {
                Ok(()) => return,
                // Most of the time there is no account yet. The link is not for the log.
                Err(error) => info!(code = error.code, "cannot write to an address"),
            },
            None => match app.try_state::<Waiting>() {
                Some(waiting) => {
                    *waiting.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(link);
                }
                None => warn!("a link came too early"),
            },
        }
        tray::open(&app);
    });
}

/// Call this when the data is open.
pub fn opened(app: &AppHandle) {
    let Some(waiting) = app.try_state::<Waiting>() else {
        return;
    };
    let link = waiting
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(link) = link {
        open(app, link);
    }
}
