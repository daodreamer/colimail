//! The menu that the other mouse button opens in a text or in a message (DESIGN.md section 7, D-126). On
//! Windows the page draws it and WebView2 does what is chosen. The other systems keep their own menus
//! (D-127), so there is never a request there.
//!
//! What is in a request can come from a message or from what the user writes. Never log it.

use serde::{Deserialize, Serialize};
use tauri::WebviewWindow;

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use colimail_webview2::menu;
#[cfg(windows)]
use tauri::{
    AppHandle, Emitter, Manager, Runtime, WebviewWindowBuilder, WindowEvent, webview::PageLoadEvent,
};

#[cfg(windows)]
use crate::{copied_links, message_view};

/// Tells a page the number of a request, and nothing else. `api.ts` has the same name.
#[cfg(windows)]
const MENU_EVENT: &str = "menu";
/// A page that is loading or does not react does not ask for the request. Then there is no menu, and
/// the request must not wait forever.
#[cfg(windows)]
const PATIENCE: Duration = Duration::from_secs(2);

/// The pages can ask for nothing else. The names are in `api.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuCommand {
    Cut,
    Copy,
    Paste,
    SelectAll,
    CopyImage,
    SaveImage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuChoice {
    Command(MenuCommand),
    /// Which of the suggestions replaces the word.
    Suggestion(usize),
}

/// Where a link leads to.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuLink {
    /// What copying it gives.
    text: String,
    is_mail: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuView {
    x: i32,
    y: i32,
    /// It is for the message in the frame, not for something of the page itself.
    is_message: bool,
    /// With whether they can be used now.
    commands: Vec<(MenuCommand, bool)>,
    link: Option<MenuLink>,
    suggestions: Vec<String>,
}

/// What a page can show for a request. `None` if it is over.
#[tauri::command]
pub async fn query_menu(window: WebviewWindow, id: u32) -> Option<MenuView> {
    #[cfg(windows)]
    {
        let label = window.label().to_owned();
        let request = on_main(&window, move || menu::open_menu(&label, id)).await??;
        Some(windows::view(request))
    }
    #[cfg(not(windows))]
    {
        let _ = (window, id);
        None
    }
}

/// Ends a request, with what the user has chosen or without anything. The focus has to be where it was
/// before the menu. Does nothing if the request is over.
#[tauri::command]
pub async fn action_answer_menu(window: WebviewWindow, id: u32, choice: Option<MenuChoice>) {
    #[cfg(windows)]
    {
        let label = window.label().to_owned();
        let choice = choice.map(windows::choice);
        let answer = move || menu::answer_menu(&label, id, choice);
        if let Some(Err(error)) = on_main(&window, answer).await {
            tracing::warn!(%error, "the browser did not do what was chosen in a menu");
        }
    }
    #[cfg(not(windows))]
    let _ = (window, id, choice);
}

/// Runs something in the thread of the windows, to which the requests belong.
#[cfg(windows)]
async fn on_main<T: Send + 'static>(
    window: &WebviewWindow,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    // Only fails if nobody waits anymore.
    let run = move || drop(sender.send(work()));
    window.run_on_main_thread(run).ok()?;
    receiver.await.ok()
}

/// A window with this never shows the menu of the browser, whatever the page does.
#[cfg(windows)]
pub fn take_over(window: &WebviewWindow) -> tauri::Result<()> {
    let label = window.label().to_owned();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            menu::forget_menu(&label);
        }
    });
    let handle = window.app_handle().clone();
    let label = window.label().to_owned();
    window.with_webview(move |webview| {
        let to = label.clone();
        let asked = move |id| ask(&handle, &to, id);
        let messages = format!("{}/", message_view::ORIGINS.0);
        let controller = webview.controller();
        let copies = copied_links::copies(&controller);
        let will_copy = move || {
            if let Some(copies) = &copies {
                copies.expect();
            }
        };
        if let Err(error) = menu::take_over_menu(&controller, label, messages, asked, will_copy) {
            tracing::warn!(%error, "the browser keeps its menu");
        }
    })
}

#[cfg(windows)]
fn ask(app: &AppHandle, label: &str, id: u32) {
    if app.emit_to(label, MENU_EVENT, id).is_err() {
        return menu::give_up_menu(label, id);
    }
    let (app, label) = (app.clone(), label.to_owned());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PATIENCE).await;
        let _ = app.run_on_main_thread(move || menu::give_up_menu(&label, id));
    });
}

/// When a page is loaded again, its menu is gone without an answer.
#[cfg(windows)]
pub fn forget_with_page<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    builder.on_page_load(|window, page| {
        if page.event() == PageLoadEvent::Started {
            let label = window.label().to_owned();
            let _ = window.run_on_main_thread(move || menu::forget_menu(&label));
        }
    })
}

#[cfg(windows)]
mod windows {
    use colimail_webview2::menu::{Choice, Command, Request};
    use tauri::Url;

    use super::{MenuChoice, MenuCommand, MenuLink, MenuView};
    use crate::message_view::clicked_link;

    fn command(command: MenuCommand) -> Command {
        match command {
            MenuCommand::Cut => Command::Cut,
            MenuCommand::Copy => Command::Copy,
            MenuCommand::Paste => Command::Paste,
            MenuCommand::SelectAll => Command::SelectAll,
            MenuCommand::CopyImage => Command::CopyImage,
            MenuCommand::SaveImage => Command::SaveImage,
        }
    }

    fn name(command: Command) -> MenuCommand {
        match command {
            Command::Cut => MenuCommand::Cut,
            Command::Copy => MenuCommand::Copy,
            Command::Paste => MenuCommand::Paste,
            Command::SelectAll => MenuCommand::SelectAll,
            Command::CopyImage => MenuCommand::CopyImage,
            Command::SaveImage => MenuCommand::SaveImage,
        }
    }

    pub fn choice(choice: MenuChoice) -> Choice {
        match choice {
            MenuChoice::Command(chosen) => Choice::Command(command(chosen)),
            MenuChoice::Suggestion(index) => Choice::Suggestion(index),
        }
    }

    pub fn view(request: Request) -> MenuView {
        // The browser only knows the address that the sanitizer has put there (D-23). Others are
        // refused, as when they are clicked.
        let link = request.link.and_then(|link| Url::parse(&link).ok());
        let link = link.and_then(|link| clicked_link(&link));
        let commands = request.commands.into_iter();
        MenuView {
            x: request.x,
            y: request.y,
            is_message: request.is_message,
            commands: commands.map(|(it, is_on)| (name(it), is_on)).collect(),
            link: link.map(|link| MenuLink {
                text: link.to_copy(),
                is_mail: link.is_mail,
            }),
            suggestions: request.suggestions,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::message_view::ORIGINS;

        fn copied(link: &str) -> Option<(String, bool)> {
            let request = Request {
                x: 1,
                y: 2,
                is_message: true,
                link: Some(link.to_owned()),
                commands: vec![(Command::Copy, false), (Command::SelectAll, true)],
                suggestions: Vec::new(),
            };
            let view = view(request);
            assert_eq!(
                view.commands,
                [(MenuCommand::Copy, false), (MenuCommand::SelectAll, true)]
            );
            view.link.map(|link| (link.text, link.is_mail))
        }

        #[test]
        fn links_are_copied_as_they_really_are() {
            let messages = ORIGINS.0;
            let of = |address: &str| copied(&format!("{messages}/link?{address}"));
            assert_eq!(
                of("https%3A%2F%2Fexample%2Ecom%2Fa%3Fb%3D1%26c%3D2"),
                Some(("https://example.com/a?b=1&c=2".to_owned(), false))
            );
            assert_eq!(
                of("mailto%3Aa%252Bb%40x%2Eexample%3Fsubject%3DHello%26cc%3Dc%40x%2Eexample"),
                Some(("a+b@x.example".to_owned(), true))
            );
            for bad in [
                "https://example.com/".to_owned(),
                "https://x.example/link?https%3A%2F%2Fexample%2Ecom%2F".to_owned(),
                format!("{messages}/message/1"),
                format!("{messages}/link?http%3A%2F%2Ftauri%2Elocalhost%2F"),
                format!("{messages}/link?javascript%3Aalert(1)"),
                format!("{messages}/link?file%3A%2F%2F%2FC%3A%2Fx"),
                "nonsense".to_owned(),
            ] {
                assert_eq!(copied(&bad), None, "{bad}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pages_can_only_choose_what_is_listed() {
        let read = |value| serde_json::from_value::<Option<MenuChoice>>(value).ok();
        for (name, command) in [
            ("cut", MenuCommand::Cut),
            ("copy", MenuCommand::Copy),
            ("paste", MenuCommand::Paste),
            ("select_all", MenuCommand::SelectAll),
            ("copy_image", MenuCommand::CopyImage),
            ("save_image", MenuCommand::SaveImage),
        ] {
            let choice = MenuChoice::Command(command);
            assert_eq!(read(json!({"command": name})), Some(Some(choice)));
        }
        let choice = MenuChoice::Suggestion(1);
        assert_eq!(read(json!({"suggestion": 1})), Some(Some(choice)));
        assert_eq!(read(json!(null)), Some(None));
        for bad in [
            json!({"command": "reload"}),
            json!({"command": 50100}),
            json!({"suggestion": "text"}),
            json!({"suggestion": -1}),
            json!({"method": "Page.navigate"}),
            json!("copy"),
            json!(1),
        ] {
            assert_eq!(read(bad.clone()), None, "{bad}");
        }
    }
}
