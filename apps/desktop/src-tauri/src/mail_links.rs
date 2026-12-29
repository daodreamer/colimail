//! `mailto:` links from the system. They come from any web page, so they only open a window for
//! writing. Nothing is sent.

use std::sync::{Mutex, PoisonError};

use mail_engine::api::Api;
use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use crate::{compose_window, tray};

/// The last link that waits for the master password.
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
                // Usually there is no account yet. Never log the link.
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
