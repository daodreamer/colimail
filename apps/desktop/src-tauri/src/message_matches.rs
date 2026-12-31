//! Marks what was searched for in the message that is shown. On Windows this also works in the
//! frames of messages, where nothing else can run a script. The page marks plain text itself.
//!
//! Never log what is searched for or the texts.

use mail_engine::api::text_matches;
use tauri::WebviewWindow;

/// Where a plain text has what `query` searches for, counted like in JavaScript.
#[tauri::command]
pub async fn query_text_matches(text: String, query: String) -> Vec<[u32; 2]> {
    let find = move || text_matches(&query, &[text]);
    let found = tauri::async_runtime::spawn_blocking(find).await;
    let places = found.unwrap_or_default().into_iter();
    places.map(|[_, from, to]| [from, to]).collect()
}

/// Marks what `query` searches for in the frame of this message, now and whenever the frame loads
/// again. Nothing is marked in any other, and an empty query ends it. The page must wait for the
/// answer before it asks again.
#[tauri::command]
pub async fn action_mark_matches(window: WebviewWindow, message_id: i64, query: String) {
    #[cfg(windows)]
    {
        let app = window.clone();
        let want = move || windows::want(&app, message_id, query);
        if let Err(error) = window.run_on_main_thread(want) {
            tracing::warn!(%error, "nothing is marked in a message");
        }
    }
    #[cfg(not(windows))]
    let _ = (window, message_id, query);
}

#[cfg(windows)]
pub use windows::{forget, ready};

/// All of this runs in the thread of the windows.
#[cfg(windows)]
mod windows {
    use std::cell::RefCell;

    use colimail_webview2::matches::{self, Frame};
    use mail_engine::api::text_matches;
    use tauri::WebviewWindow;

    #[derive(Default)]
    struct State {
        /// The frame that is shown, and the path of its page. There is only one at a time.
        shown: Option<(String, Frame)>,
        /// The path of a message, and what is searched for.
        wanted: Option<(String, String)>,
        /// Changes with the others, so that a late answer is not used.
        turn: u64,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::default();
    }

    /// The main window is gone, or a new one begins.
    pub fn forget() {
        let old = STATE.with_borrow_mut(|state| {
            let turn = state.turn + 1;
            std::mem::replace(
                state,
                State {
                    turn,
                    ..State::default()
                },
            )
        });
        drop(old);
    }

    /// A frame has loaded a page.
    pub fn ready(window: &WebviewWindow, path: &str, frame: Frame) {
        STATE.with_borrow_mut(|state| state.shown = Some((path.to_owned(), frame)));
        update(window);
    }

    pub fn want(window: &WebviewWindow, message_id: i64, query: String) {
        let wanted = (!query.is_empty()).then(|| (format!("/message/{message_id}"), query));
        STATE.with_borrow_mut(|state| state.wanted = wanted);
        update(window);
    }

    fn update(window: &WebviewWindow) {
        let (frame, query, turn) = STATE.with_borrow_mut(|state| {
            state.turn += 1;
            let (path, frame) = state.shown.clone().unzip();
            let wanted = state.wanted.as_ref();
            let query = wanted.filter(|(wanted, _)| Some(wanted) == path.as_ref());
            (frame, query.map(|(_, query)| query.clone()), state.turn)
        });
        let Some(frame) = frame else {
            return;
        };
        let Some(query) = query else {
            return report(matches::mark(&frame, &[]));
        };
        let window = window.clone();
        let find = move |answer: String| {
            // Long messages take a while.
            tauri::async_runtime::spawn_blocking(move || {
                let places = text_matches(&query, &matches::texts(&answer));
                let _ = window.run_on_main_thread(move || {
                    let frame = STATE.with_borrow(|state| {
                        let shown = state.shown.as_ref().filter(|_| state.turn == turn);
                        shown.map(|(_, frame)| frame.clone())
                    });
                    if let Some(frame) = frame {
                        report(matches::mark(&frame, &places));
                    }
                });
            });
        };
        report(matches::read_texts(&frame, find));
    }

    fn report(result: matches::Result) {
        if let Err(error) = result {
            tracing::warn!(%error, "nothing is marked in a message");
        }
    }
}
