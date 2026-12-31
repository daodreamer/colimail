//! Forwards keys that are pressed in a message frame to the page, which gets no events from there.
//! Never log which key it was.

use colimail_webview2::keys;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{Emitter, WebviewWindow, WindowEvent};

use crate::{message_matches, message_view::ORIGINS};

/// `shortcuts.ts` has the same names.
const PRINT_EVENT: &str = "print";
const KEY_EVENT: &str = "message-key";
/// `message-frame.tsx` has the same name.
const READY_EVENT: &str = "message-ready";
/// All that a message gives away. A test in `message-keys.test.tsx` compares it with the shortcuts.
const KEYS: &str = include_str!("../../src/message-keys.json");
/// The number that Windows has for the key with this letter.
const P: u32 = b'P' as u32;

#[derive(Deserialize)]
struct Key {
    key: String,
    /// With Ctrl.
    #[serde(default)]
    command: bool,
}

/// What a `KeyboardEvent` is made of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyView {
    key: String,
    ctrl_key: bool,
    shift_key: bool,
    repeat: bool,
}

fn view(list: &[Key], pressed: keys::Pressed) -> Option<KeyView> {
    let Key { key, command } = list.get(pressed.index)?;
    Some(KeyView {
        key: key.clone(),
        ctrl_key: *command,
        shift_key: pressed.shift,
        repeat: pressed.repeat,
    })
}

/// The browser would print the whole window, wherever the focus is.
fn is_print(pressed: keys::Accelerator) -> bool {
    pressed.key == P && pressed.ctrl && !pressed.alt
}

/// Only for the main window: the others show messages that are printed or quoted.
pub fn take_over(window: &WebviewWindow) -> tauri::Result<()> {
    window.on_window_event(|event| {
        if matches!(event, WindowEvent::Destroyed) {
            message_matches::forget();
        }
    });
    let handle = window.clone();
    window.with_webview(move |webview| {
        let controller = webview.controller();
        let page = handle.clone();
        let on_key = move |pressed| {
            let prints = is_print(pressed);
            if prints {
                let _ = page.emit_to(page.label(), PRINT_EVENT, ());
            }
            prints
        };
        if let Err(error) = keys::watch_accelerators(&controller, on_key) {
            tracing::warn!(%error, "the browser keeps its key for printing");
        }
        let all: Value = serde_json::from_str(KEYS).expect("a test reads it");
        let list: Vec<Key> = serde_json::from_str(KEYS).expect("a test reads it");
        let on_said = move |said| {
            let to = handle.label();
            let _ = match said {
                keys::Said::Ready(path, frame) => {
                    message_matches::ready(&handle, &path, frame);
                    handle.emit_to(to, READY_EVENT, path)
                }
                keys::Said::Pressed(key) => match view(&list, key) {
                    Some(key) => handle.emit_to(to, KEY_EVENT, key),
                    None => Ok(()),
                },
            };
        };
        let failed = |error: &_| tracing::warn!(%error, "no keys from messages");
        if let Err(error) = keys::watch_frames(&controller, ORIGINS.0, &all, on_said, failed) {
            tracing::warn!(%error, "no keys from messages");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gets_the_keys_of_the_list() {
        let list: Vec<Key> = serde_json::from_str(KEYS).unwrap();
        let find = |key: &str, command| {
            let index = list
                .iter()
                .position(|it| it.key == key && it.command == command);
            keys::Pressed {
                index: index.unwrap(),
                shift: true,
                repeat: false,
            }
        };
        let of = |key: &str, command| view(&list, find(key, command)).unwrap();
        let expected = |key: &str, ctrl_key| KeyView {
            key: key.to_owned(),
            ctrl_key,
            shift_key: true,
            repeat: false,
        };
        assert_eq!(of("F6", false), expected("F6", false));
        assert_eq!(of("f", false), expected("f", false));
        assert_eq!(of("f", true), expected("f", true));
        let outside = keys::Pressed {
            index: list.len(),
            shift: false,
            repeat: false,
        };
        assert_eq!(view(&list, outside), None);
    }

    #[test]
    fn only_the_key_for_printing_is_taken_from_the_browser() {
        let pressed = |key: u8, ctrl, alt| keys::Accelerator {
            key: u32::from(key),
            ctrl,
            alt,
            shift: false,
        };
        assert!(is_print(pressed(b'P', true, false)));
        assert!(!is_print(pressed(b'P', false, false)));
        assert!(!is_print(pressed(b'P', true, true)));
        assert!(!is_print(pressed(b'C', true, false)));
    }
}
