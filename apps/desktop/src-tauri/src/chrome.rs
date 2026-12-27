//! The windows without the title bar of the system (DESIGN.md section 15.7). The pages draw what is
//! there instead (`window-chrome.tsx`), and ask for what a title bar does.
//!
//! The commands need no data: a window can also be closed while it is locked or cannot show anything.

use mail_engine::{Error, api::ApiError};
use serde::Deserialize;
use tauri::{Manager, Runtime, WebviewWindow, WebviewWindowBuilder, window::Color};

#[cfg(target_os = "macos")]
use tauri::utils::config::WindowConfig;

use crate::Answer;

/// `--ground` in `styles.css`. It is what a window shows until its page has loaded.
const GROUND: Color = Color(0x0f, 0x3b, 0x45, 0xff);

/// The place of the three buttons, which stay on macOS: in the middle of a bar with a height of 56 (section
/// 15.8). The middle of the buttons is 2 above this, because the system leaves 9 below them (macOS 27).
#[cfg(target_os = "macos")]
const BUTTONS: (f64, f64) = (16.0, 30.0);

/// Lets the window itself know the place of its buttons, for which there is only the configuration. The
/// builder only tells the page. But the system puts them back when the title changes or the window was in
/// full screen, and then it is the window that has to move them again. For all other times there is
/// `colimail_macos::keep_buttons`.
#[cfg(target_os = "macos")]
pub fn place_buttons(config: &WindowConfig) -> WindowConfig {
    let (x, y) = BUTTONS;
    WindowConfig {
        traffic_light_position: Some(tauri::utils::config::LogicalPosition { x, y }),
        ..config.clone()
    }
}

/// Takes away the title bar where the page has one. Linux keeps its own: the desktops there do not
/// agree on where the buttons are and who draws the shadow.
pub fn blend<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    let builder = builder.background_color(GROUND);
    // The shadow, the edges for resizing and the place of the taskbar stay.
    #[cfg(windows)]
    let builder = builder.decorations(false);
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(BUTTONS.0, BUTTONS.1));
    builder
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Minimize,
    ToggleMaximize,
    /// As the system does it, so whoever wants to save something first still can.
    Close,
    /// Moves the window along with the mouse, whose button is pressed.
    Drag,
}

#[tauri::command]
pub fn action_window(window: WebviewWindow, act: Act) -> Answer<()> {
    let done = match act {
        Act::Minimize => window.minimize(),
        Act::ToggleMaximize => window.is_maximized().and_then(|is_maximized| {
            if is_maximized {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }),
        Act::Close => window.close(),
        Act::Drag => window.start_dragging(),
    };
    done.map_err(|_| ApiError::from(Error::Window))
}

/// Whether the window is maximized.
#[tauri::command]
pub fn query_window(window: WebviewWindow) -> Answer<bool> {
    window
        .is_maximized()
        .map_err(|_| ApiError::from(Error::Window))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_can_ask_for_what_a_title_bar_does() {
        // The names are in `api.ts`.
        let read = |name: &str| serde_json::from_value::<Act>(name.into()).ok();
        assert_eq!(read("minimize"), Some(Act::Minimize));
        assert_eq!(read("toggle_maximize"), Some(Act::ToggleMaximize));
        assert_eq!(read("close"), Some(Act::Close));
        assert_eq!(read("drag"), Some(Act::Drag));
        assert_eq!(read("destroy"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_window_knows_where_its_buttons_are() {
        let config = WindowConfig {
            label: "compose-1".to_owned(),
            ..WindowConfig::default()
        };
        let placed = place_buttons(&config);
        let place = placed.traffic_light_position.map(|at| (at.x, at.y));
        assert_eq!((placed.label, place), (config.label, Some(BUTTONS)));
        // Both windows with these buttons have to ask for it.
        for source in [
            include_str!("message_view.rs"),
            include_str!("compose_window.rs"),
        ] {
            assert!(source.contains("chrome::place_buttons("));
            assert!(source.contains("web_data::open_window("));
        }
        assert!(include_str!("web_data.rs").contains("colimail_macos::keep_buttons();"));
    }

    #[test]
    fn windows_have_the_colour_of_the_ground_from_the_start() {
        let styles = include_str!("../../src/styles.css");
        let Color(red, green, blue, _) = GROUND;
        let ground = format!("--ground: #{red:02x}{green:02x}{blue:02x};");
        assert!(styles.contains(&ground), "{ground}");
    }
}
