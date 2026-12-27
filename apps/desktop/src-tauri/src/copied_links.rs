//! Links that are copied out of a message lead to their real addresses in other programs as well (DESIGN.md
//! section 7, D-143). The browser does not know them, so what it has copied is changed right after that.

use colimail_webview2::{Controller, clipboard::Copies, keys};
use mail_engine::copied_links;
use tauri::WebviewWindow;

/// The numbers that Windows has for these keys.
const C: u32 = b'C' as u32;
const INSERT: u32 = 0x2d;

/// The browser copies with both.
fn is_copy(pressed: keys::Accelerator) -> bool {
    let is_key = pressed.key == C || pressed.key == INSERT;
    is_key && pressed.ctrl && !pressed.alt && !pressed.shift
}

/// Must be asked before each copy. Without it, the addresses stay those that only mean something here.
pub fn copies(controller: &Controller) -> Option<Copies> {
    let failed = |error: &_| tracing::warn!(%error, "copied links keep their inner addresses");
    Copies::new(controller, copied_links, failed)
        .inspect_err(failed)
        .ok()
}

/// For each window that shows messages. The browser still gets the keys. What is copied elsewhere in the
/// window has no such links, and stays.
pub fn watch(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|webview| {
        let controller = webview.controller();
        let Some(copies) = copies(&controller) else {
            return;
        };
        let on_key = move |pressed| {
            if is_copy(pressed) {
                copies.expect();
            }
            false
        };
        if let Err(error) = keys::watch_accelerators(&controller, on_key) {
            tracing::warn!(%error, "copied links keep their inner addresses");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_keys_for_copying_are_known() {
        let pressed = |key, ctrl, alt, shift| {
            is_copy(keys::Accelerator {
                key,
                ctrl,
                alt,
                shift,
            })
        };
        assert!(pressed(C, true, false, false) && pressed(INSERT, true, false, false));
        assert!(!pressed(C, false, false, false) && !pressed(INSERT, false, false, false));
        // One of these is a letter on some keyboards, and the other one pastes.
        assert!(!pressed(C, true, true, false) && !pressed(INSERT, false, false, true));
        assert!(!pressed(u32::from(b'V'), true, false, false));
    }
}
