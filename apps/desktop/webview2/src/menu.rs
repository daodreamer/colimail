//! Lets the page show its own menu instead of that of the browser (DESIGN.md section 7, D-126). The
//! browser still does what is chosen, so the page never gets to see the clipboard.
//!
//! Everything here must be called in the thread of the windows, to which the objects belong. What a
//! request says about a message or a text must not be logged, so its types have no `Debug`.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, ContextMenuRequestedEventHandler, Error,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_11, ICoreWebView2ContextMenuItemCollection,
        ICoreWebView2ContextMenuRequestedEventArgs, ICoreWebView2Deferral,
    },
};
use windows::{
    Win32::Foundation::POINT,
    core::{BOOL, HSTRING, Interface, PWSTR, Result},
};

use crate::{Controller, spelling, take_text};

/// All that a page can ask for. The browser has more, such as loading the page again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Cut,
    Copy,
    Paste,
    SelectAll,
    CopyImage,
    SaveImage,
}

impl Command {
    /// The names are those of WebView2, and the same in every language.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "cut" => Self::Cut,
            "copy" => Self::Copy,
            "paste" => Self::Paste,
            "selectAll" => Self::SelectAll,
            "copyImage" => Self::CopyImage,
            "saveImageAs" => Self::SaveImage,
            _ => return None,
        })
    }

    fn is_for_pictures(self) -> bool {
        matches!(self, Self::CopyImage | Self::SaveImage)
    }
}

pub enum Choice {
    Command(Command),
    /// The word at this position of the suggestions.
    Suggestion(usize),
}

pub struct Request {
    /// In pixels of the page.
    pub x: i32,
    pub y: i32,
    /// It is for a message in a frame, not for something of the page itself.
    pub is_message: bool,
    /// The address that a link in a message has there, which is not the one that it leads to.
    pub link: Option<String>,
    /// What there is, and whether it can be used now.
    pub commands: Vec<(Command, bool)>,
    /// What a word that is spelled wrong could be.
    pub suggestions: Vec<String>,
}

enum Way {
    /// A command of the menu of the browser.
    Item(i32),
    /// The browser has none for what cannot be edited, or for a word that is spelled wrong.
    SelectAll,
}

/// Dropping it ends the request without doing anything.
struct Waiting {
    id: u32,
    args: ICoreWebView2ContextMenuRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    webview: ICoreWebView2,
    /// Called before something of a message is copied.
    will_copy: Rc<dyn Fn()>,
    /// Only what can be used.
    ways: Vec<(Command, Way)>,
    suggestions: Vec<String>,
    /// Until the page has asked for it.
    request: Option<Request>,
}

impl Drop for Waiting {
    #[expect(unsafe_code, reason = "calls WebView2")]
    fn drop(&mut self) {
        // SAFETY: The object of the event, in its thread. It fails if the window is gone, and then
        // nothing waits anymore.
        let _ = unsafe { self.deferral.Complete() };
    }
}

thread_local! {
    /// One for each window at most. The browser itself never says that a request is over.
    static WAITING: RefCell<HashMap<String, Waiting>> = RefCell::default();
    static LAST: Cell<u32> = const { Cell::new(0) };
}

/// Takes the request out if it still waits and `is_right`. It is dropped where nothing is borrowed,
/// because the browser can do anything then.
fn take(window: &str, is_right: impl FnOnce(&Waiting) -> bool) -> Option<Waiting> {
    WAITING.with_borrow_mut(|all| {
        all.get(window)
            .is_some_and(is_right)
            .then(|| all.remove(window))?
    })
}

fn flag(get: impl FnOnce(*mut BOOL) -> Result<()>) -> Result<bool> {
    let mut value = BOOL(0);
    get(&mut value)?;
    Ok(value.as_bool())
}

fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> Result<String> {
    let mut value = PWSTR::null();
    get(&mut value)?;
    Ok(take_text(value))
}

/// A command of the browser, its number, and whether it can be used now.
type Offer = (Command, i32, bool);

/// What the browser offers of what we know, and whether it has found a word that is spelled wrong.
#[expect(unsafe_code, reason = "calls WebView2")]
fn read_items(items: &ICoreWebView2ContextMenuItemCollection) -> Result<(Vec<Offer>, bool)> {
    let (mut found, mut is_misspelled) = (Vec::new(), false);
    // SAFETY: Every call gets a valid place for the result.
    unsafe {
        let mut count = 0;
        items.Count(&mut count)?;
        for index in 0..count {
            let item = items.GetValueAtIndex(index)?;
            let name = text(|it| item.Name(it))?;
            is_misspelled |= name == "spellcheck";
            if let Some(command) = Command::named(&name) {
                let mut id = 0;
                item.CommandId(&mut id)?;
                found.push((command, id, flag(|it| item.IsEnabled(it))?));
            }
        }
    }
    Ok((found, is_misspelled))
}

#[expect(unsafe_code, reason = "calls WebView2")]
fn read(
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    messages: &str,
) -> Result<(Request, Vec<(Command, Way)>)> {
    // SAFETY: Every call gets a valid place for the result.
    unsafe {
        let mut place = POINT::default();
        args.Location(&mut place)?;
        let target = args.ContextMenuTarget()?;
        // The flag for the main frame says that the page itself is none.
        let is_message = text(|it| target.FrameUri(it))?.starts_with(messages);
        let is_editable = flag(|it| target.IsEditable(it))?;
        let (items, is_misspelled) = read_items(&args.MenuItems()?)?;
        let (mut commands, mut ways) = (Vec::new(), Vec::new());
        for (command, id, is_enabled) in items {
            if is_message || !command.is_for_pictures() {
                commands.push((command, is_enabled));
                if is_enabled {
                    ways.push((command, Way::Item(id)));
                }
            }
        }
        let has_all = commands.iter().any(|(it, _)| *it == Command::SelectAll);
        // Elsewhere in the page, this would select the whole window.
        if !has_all && (is_message || is_editable) {
            commands.push((Command::SelectAll, true));
            ways.push((Command::SelectAll, Way::SelectAll));
        }
        let suggestions = if is_misspelled && is_editable {
            // The click has selected the word.
            spelling::suggestions(&text(|it| target.SelectionText(it))?)
        } else {
            Vec::new()
        };
        let has_link = is_message && flag(|it| target.HasLinkUri(it))?;
        let request = Request {
            x: place.x,
            y: place.y,
            is_message,
            link: has_link
                .then(|| text(|it| target.LinkUri(it)))
                .transpose()?,
            commands,
            suggestions,
        };
        Ok((request, ways))
    }
}

/// From now on, the window never shows the menu of the browser. `asked` gets the number of every
/// request, for [`open_menu`]. Messages are at addresses that start with `messages`. `will_copy` is called
/// before the browser copies something that is chosen in one of them.
#[expect(unsafe_code, reason = "calls WebView2")]
pub fn take_over_menu(
    controller: &Controller,
    window: String,
    messages: String,
    asked: impl Fn(u32) + 'static,
    will_copy: impl Fn() + 'static,
) -> std::result::Result<(), Error> {
    let will_copy: Rc<dyn Fn()> = Rc::new(will_copy);
    let handler = ContextMenuRequestedEventHandler::create(Box::new(move |webview, args| {
        let (Some(webview), Some(args)) = (webview, args) else {
            return Ok(());
        };
        // SAFETY: These are the objects of the event, in its thread.
        let deferral = unsafe {
            // First, so that there is no other menu if something fails.
            args.SetHandled(true)?;
            args.GetDeferral()?
        };
        // Nothing may return before there is somebody who completes it.
        let mut waiting = Waiting {
            id: LAST.get().wrapping_add(1),
            args,
            deferral,
            webview,
            will_copy: Rc::new(|| {}),
            ways: Vec::new(),
            suggestions: Vec::new(),
            request: None,
        };
        let (request, ways) = read(&waiting.args, &messages)?;
        waiting.ways = ways;
        if request.is_message {
            waiting.will_copy = will_copy.clone();
        }
        waiting.suggestions.clone_from(&request.suggestions);
        waiting.request = Some(request);
        let id = waiting.id;
        LAST.set(id);
        let before = WAITING.with_borrow_mut(|all| all.insert(window.clone(), waiting));
        drop(before);
        asked(id);
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: WebView2 keeps its own reference to the handler, for as long as there is the window.
    unsafe {
        let webview: ICoreWebView2_11 = controller.CoreWebView2()?.cast()?;
        webview.add_ContextMenuRequested(&handler, &mut token)?;
    }
    Ok(())
}

/// What the menu of a request can have. Only the first call returns it, and only while it waits.
pub fn open_menu(window: &str, id: u32) -> Option<Request> {
    WAITING.with_borrow_mut(|all| {
        let waiting = all.get_mut(window).filter(|it| it.id == id)?;
        waiting.request.take()
    })
}

/// Ends a request that no page has opened. It is loading, or it does not react.
pub fn give_up_menu(window: &str, id: u32) {
    drop(take(window, |it| it.id == id && it.request.is_some()));
}

/// Ends the request of a window, whatever it is.
pub fn forget_menu(window: &str) {
    drop(take(window, |_| true));
}

/// Before the end of the application.
pub fn forget_menus() {
    drop(WAITING.with_borrow_mut(std::mem::take));
}

/// Ends a request and does what was chosen, if that was offered. An older one is over already. What
/// is not for a picture is done where the focus is, so the page has to give it back before.
#[expect(unsafe_code, reason = "calls WebView2")]
pub fn answer_menu(
    window: &str,
    id: u32,
    choice: Option<Choice>,
) -> std::result::Result<(), Error> {
    let Some(waiting) = take(window, |it| it.id == id) else {
        return Ok(());
    };
    let webview = waiting.webview.clone();
    match choice {
        None => {}
        Some(Choice::Command(command)) => {
            let way = waiting.ways.iter().find(|(it, _)| *it == command);
            match way {
                Some((_, Way::Item(item))) => {
                    if command == Command::Copy {
                        (waiting.will_copy)();
                    }
                    // SAFETY: The object of the event, in its thread.
                    unsafe { waiting.args.SetSelectedCommandId(*item)? };
                }
                Some((_, Way::SelectAll)) => {
                    drop(waiting);
                    let key = serde_json::json!({"type": "rawKeyDown", "commands": ["selectAll"]});
                    return call(&webview, "Input.dispatchKeyEvent", &key);
                }
                None => {}
            }
        }
        Some(Choice::Suggestion(index)) => {
            if let Some(word) = waiting.suggestions.get(index) {
                let word = serde_json::json!({"text": word});
                drop(waiting);
                return call(&webview, "Input.insertText", &word);
            }
        }
    }
    Ok(())
}

/// Uses the protocol of the developer tools, which needs neither them nor a port. Pages must never
/// choose the method, because this can do anything.
#[expect(unsafe_code, reason = "calls WebView2")]
fn call(
    webview: &ICoreWebView2,
    method: &'static str,
    parameters: &serde_json::Value,
) -> std::result::Result<(), Error> {
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    let (method, parameters) = (HSTRING::from(method), HSTRING::from(parameters.to_string()));
    // SAFETY: The texts live until the call returns, and this is the thread of the window.
    unsafe { webview.CallDevToolsProtocolMethod(&method, &parameters, &done)? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_harmless_can_be_asked_for() {
        for (name, command) in [
            ("cut", Command::Cut),
            ("copy", Command::Copy),
            ("paste", Command::Paste),
            ("selectAll", Command::SelectAll),
            ("copyImage", Command::CopyImage),
            ("saveImageAs", Command::SaveImage),
        ] {
            assert_eq!(Command::named(name), Some(command));
        }
        for name in [
            "back",
            "reload",
            "saveAs",
            "print",
            "copyLinkLocation",
            "openLinkInNewWindow",
            "inspectElement",
            "moreTools",
            "spellcheck",
            "other",
            "Copy",
            "",
        ] {
            assert_eq!(Command::named(name), None, "{name}");
        }
    }

    #[test]
    fn nobody_waits_at_first() {
        assert!(open_menu("main", 1).is_none());
        give_up_menu("main", 1);
        forget_menu("main");
        forget_menus();
        assert!(answer_menu("main", 1, Some(Choice::Command(Command::Paste))).is_ok());
        assert!(answer_menu("main", 1, Some(Choice::Suggestion(0))).is_ok());
    }
}
