//! Prints a message (DESIGN.md section 7). It gets a window of its own, because a browser prints
//! whole windows, and divides only the document of the window itself into pages. Nothing in this page
//! can run or load anything but the pictures that the user sees, as in the reading pane.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use mail_engine::{
    Error, Heading, View,
    api::{Api, ApiError},
};
use serde::Deserialize;
use tauri::{
    AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    webview::{NewWindowResponse, PageLoadEvent},
};

use crate::{Answer, message_view, web_data};

const LABEL: &str = "print-";

/// The pages that are being printed, by the number of their window. They are only here, and never
/// on the disk.
#[derive(Default)]
pub struct Pages(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    last: u32,
    all: HashMap<u32, Vec<u8>>,
}

impl Pages {
    fn add(&self, page: Vec<u8>) -> u32 {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.last += 1;
        let id = state.last;
        state.all.insert(id, page);
        id
    }

    fn remove(&self, id: u32) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.all.remove(&id);
    }

    /// The page for a window. No other window gets it.
    pub fn page(&self, label: &str, path: &str) -> Option<View> {
        let id = path.strip_prefix("/print/")?;
        if label.strip_prefix(LABEL) != Some(id) {
            return Some(View::missing());
        }
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let page = id.parse().ok().and_then(|id| state.all.get(&id));
        Some(page.map_or_else(View::missing, |page| View {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: page.clone(),
        }))
    }
}

/// Whether a window shows such a page.
pub fn is_page(window: &WebviewWindow) -> bool {
    window.label().starts_with(LABEL)
}

/// What the interface says about the message, in the language of the user.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    message_id: i64,
    /// Without its formats, as the user sees it.
    is_plain: bool,
    /// Whether pictures on other servers are shown.
    has_remote: bool,
    /// The title of the window.
    title: String,
    subject: String,
    /// What each line is about, and its text.
    lines: Vec<(String, String)>,
}

/// Opens a window with the message, and asks there how to print it.
#[tauri::command]
pub async fn action_print(app: AppHandle, api: State<'_, Api>, request: Request) -> Answer<()> {
    let heading = Heading {
        subject: request.subject,
        lines: request.lines,
    };
    let page = api.print_page(
        request.message_id,
        request.is_plain,
        request.has_remote,
        heading,
    );
    let id = app.state::<Pages>().add(page.await?.body);
    if let Err(error) = open_window(&app, id, request.title) {
        tracing::warn!(%error, "cannot open a window for printing");
        app.state::<Pages>().remove(id);
        return Err(ApiError::from(Error::Window));
    }
    Ok(())
}

fn open_window(app: &AppHandle, id: u32, title: String) -> tauri::Result<()> {
    let address = format!("{}/print/{id}", message_view::ORIGINS.0);
    let window = web_data::open_window(app, move |app| {
        let url = address.parse().map_err(|_| tauri::Error::UnknownPath)?;
        let label = format!("{LABEL}{id}");
        let window = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url))
            .title(title)
            .inner_size(980.0, 760.0)
            .min_inner_size(600.0, 480.0)
            .center()
            // The headers of the page forbid scripts as well.
            .disable_javascript()
            // Reloading, saving and the like are not for this window.
            .browser_accelerator_keys(false)
            .on_navigation(move |url| url.as_str() == address)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_page_load(|window, page| {
                // Now the pictures are there as well.
                if page.event() == PageLoadEvent::Finished {
                    ask(&window);
                }
            });
        Ok(window)
    })?;
    #[cfg(windows)]
    crate::copied_links::watch(&window)?;
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            handle.state::<Pages>().remove(id);
        }
    });
    Ok(())
}

/// Shows the dialog of the browser or the system.
fn ask(window: &WebviewWindow) {
    #[cfg(windows)]
    let shown = window.with_webview(|webview| {
        if let Err(error) = colimail_webview2::print(&webview.controller()) {
            tracing::warn!(%error, "cannot show the dialog for printing");
        }
    });
    #[cfg(not(windows))]
    let shown = window.print();
    if let Err(error) = shown {
        tracing::warn!(%error, "cannot print");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_only_for_its_own_window() {
        let pages = Pages::default();
        let id = pages.add(b"secret".to_vec());
        let path = format!("/print/{id}");
        let own = pages.page(&format!("print-{id}"), &path).unwrap();
        assert_eq!((own.status, &own.body[..]), (200, &b"secret"[..]));
        for label in ["main", "compose-1", "print-9", "print-"] {
            assert_eq!(pages.page(label, &path), Some(View::missing()), "{label}");
        }
        assert_eq!(pages.page("main", "/message/1"), None);
        pages.remove(id);
        assert_eq!(pages.page("print-1", &path), Some(View::missing()));
    }
}
