//! Keys that the page does not get, or gets too late. The browser reports keys with Ctrl or Alt and
//! those that write nothing ([`watch_accelerators`]). For letters, a script listens in the frames
//! of messages, which cannot run any themselves ([`watch_frames`]).
//!
//! Everything here must be called in the thread of the windows. Never log which key it was.

use std::rc::Rc;

use serde_json::{Value, json};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    DevToolsProtocolEventReceivedEventHandler, Error,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
        ICoreWebView2, ICoreWebView2_11, ICoreWebView2DevToolsProtocolEventReceivedEventArgs,
        ICoreWebView2DevToolsProtocolEventReceivedEventArgs2,
    },
};
use windows::{
    Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT},
    core::{HSTRING, Interface, PWSTR, Result},
};

use crate::{
    Controller,
    matches::{self, Frame},
    take_text,
};

/// A key that goes down, with those that are held.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Accelerator {
    /// The virtual key code of Windows. For letters, it is that of the capital one.
    pub key: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Calls `pressed` first for the keys that the browser reports, wherever the focus is. `true` stops
/// the key.
#[expect(unsafe_code, reason = "calls WebView2 and Windows")]
pub fn watch_accelerators(
    controller: &Controller,
    pressed: impl Fn(Accelerator) -> bool + 'static,
) -> std::result::Result<(), Error> {
    let on_key = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        let (mut kind, mut key) = (COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, 0);
        // SAFETY: Both get a valid place for the result. The keys are asked for in the thread that
        // got the event.
        unsafe {
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut key)?;
            let is_down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
            let is_held = |key: u16| GetKeyState(i32::from(key)) < 0;
            let accelerator = Accelerator {
                key,
                ctrl: is_held(VK_CONTROL.0),
                alt: is_held(VK_MENU.0),
                shift: is_held(VK_SHIFT.0),
            };
            if is_down && pressed(accelerator) {
                args.SetHandled(true)?;
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: WebView2 keeps its own reference to the handler, for as long as there is the window.
    unsafe { controller.add_AcceleratorKeyPressed(&on_key, &mut token)? };
    Ok(())
}

/// A key of the list that [`watch_frames`] has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pressed {
    /// Its place in the list.
    pub index: usize,
    pub shift: bool,
    /// It is held.
    pub repeat: bool,
}

/// What a frame says.
#[derive(Clone)]
pub enum Said {
    /// The frame starts to report keys. This is the path of its page.
    Ready(String, Frame),
    Pressed(Pressed),
}

/// The same, as the script writes it.
#[derive(Debug, PartialEq, Eq)]
enum Payload {
    Ready(String),
    Pressed(Pressed),
}

/// The world and the function that only the script has.
const NAME: &str = "colimailKeys";
const SCRIPT: &str = include_str!("frame-keys.js");

/// Calls `said` for the `keys` while the focus is in a frame with a page of `origin`. The frame
/// does not get these keys.
///
/// The pages stay without scripts and rights: the script comes from the protocol of the developer
/// tools, which needs no port. `failed` is called if that does not work.
#[expect(unsafe_code, reason = "calls WebView2")]
pub fn watch_frames(
    controller: &Controller,
    origin: &str,
    keys: &Value,
    said: impl Fn(Said) + 'static,
    failed: impl Fn(&windows::core::Error) + 'static,
) -> std::result::Result<(), Error> {
    // SAFETY: The object belongs to this thread.
    let webview: ICoreWebView2_11 = unsafe { controller.CoreWebView2()? }.cast()?;
    let source = script(origin, keys);
    let marks = matches::script(origin);
    let failed = Rc::new(failed);
    let count = keys.as_array().map_or(0, Vec::len);

    let (frames, report) = (webview.clone(), failed.clone());
    on_event(&webview, "Target.attachedToTarget", move |_, event| {
        let Some(session) = event["sessionId"].as_str() else {
            return;
        };
        // A frame that is gone already refuses this, and has no keys.
        let add = |source: &str| {
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": source, "worldName": NAME, "runImmediately": true}),
            )
        };
        let calls = [
            // Otherwise the browser adds no function to a world that comes later.
            ("Runtime.enable", json!({})),
            (
                "Runtime.addBinding",
                json!({"name": NAME, "executionContextName": NAME}),
            ),
            // The other one says that the frame is ready.
            add(&marks),
            add(&source),
        ];
        for (method, parameters) in calls {
            if let Err(error) = call(&frames, session, method, &parameters, |_| {}) {
                report(&error);
            }
        }
    })?;
    let speaker = webview.clone();
    on_event(&webview, "Runtime.bindingCalled", move |session, event| {
        // The page itself has no session, and no such function.
        if !session.is_empty()
            && event["name"] == NAME
            && let Some(payload) = event["payload"].as_str().and_then(|it| read(it, count))
            && let Some(context) = event["executionContextId"].as_i64()
        {
            said(match payload {
                Payload::Pressed(key) => Said::Pressed(key),
                Payload::Ready(path) => Said::Ready(
                    path,
                    Frame {
                        webview: speaker.clone(),
                        session: session.to_owned(),
                        context,
                    },
                ),
            });
        }
    })?;
    let parameters = json!({
        "autoAttach": true,
        "waitForDebuggerOnStart": false,
        "flatten": true,
        "filter": [{"type": "iframe"}],
    });
    call(
        &webview,
        "",
        "Target.setAutoAttach",
        &parameters,
        move |done| {
            if let Err(error) = done {
                failed(&error);
            }
        },
    )?;
    Ok(())
}

fn script(origin: &str, keys: &Value) -> String {
    // It ends like a statement.
    let function = SCRIPT.trim_end().trim_end_matches(';');
    format!("({function}\n)({}, {}, {keys})", json!(NAME), json!(origin))
}

/// Accepts no key that is not in the list.
fn read(payload: &str, count: usize) -> Option<Payload> {
    if let Ok(path) = serde_json::from_str(payload) {
        return Some(Payload::Ready(path));
    }
    let (index, shift, repeat) = serde_json::from_str(payload).ok()?;
    (index < count).then_some(Payload::Pressed(Pressed {
        index,
        shift,
        repeat,
    }))
}

/// Calls `happened` with the session, which is empty for the page itself, and the message.
#[expect(unsafe_code, reason = "calls WebView2")]
fn on_event(
    webview: &ICoreWebView2,
    name: &'static str,
    happened: impl Fn(&str, &Value) + 'static,
) -> Result<()> {
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        let (session, event) = read_event(&args)?;
        happened(&session, &event);
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: The text lives until the call returns, and WebView2 keeps its own references.
    unsafe {
        webview
            .GetDevToolsProtocolEventReceiver(&HSTRING::from(name))?
            .add_DevToolsProtocolEventReceived(&handler, &mut token)
    }
}

#[expect(unsafe_code, reason = "calls WebView2")]
fn read_event(
    args: &ICoreWebView2DevToolsProtocolEventReceivedEventArgs,
) -> Result<(String, Value)> {
    let (mut session, mut event) = (PWSTR::null(), PWSTR::null());
    // SAFETY: Both get a valid place for the result.
    unsafe {
        args.cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()?
            .SessionId(&mut session)?;
        args.ParameterObjectAsJson(&mut event)?;
    }
    let event = serde_json::from_str(&take_text(event)).unwrap_or_default();
    Ok((take_text(session), event))
}

/// Uses the protocol of the developer tools for a frame, or for the page if `session` is empty.
/// Pages must never choose the method, because this can do anything. `done` gets the answer.
#[expect(unsafe_code, reason = "calls WebView2")]
pub(crate) fn call(
    webview: &ICoreWebView2_11,
    session: &str,
    method: &'static str,
    parameters: &Value,
    done: impl FnOnce(Result<String>) + 'static,
) -> Result<()> {
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|status, answer| {
        done(status.map(|()| answer));
        Ok(())
    }));
    let (session, method) = (HSTRING::from(session), HSTRING::from(method));
    let parameters = HSTRING::from(parameters.to_string());
    // SAFETY: The texts live until the call returns, and this is the thread of the window.
    unsafe { webview.CallDevToolsProtocolMethodForSession(&session, &method, &parameters, &done) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_keys_of_the_list_are_accepted() {
        let key = |index, shift, repeat| {
            Some(Payload::Pressed(Pressed {
                index,
                shift,
                repeat,
            }))
        };
        assert_eq!(read("[0,false,false]", 2), key(0, false, false));
        assert_eq!(read("[1,true,true]", 2), key(1, true, true));
        let ready = Payload::Ready("/message/1".to_owned());
        assert_eq!(read("\"/message/1\"", 2), Some(ready));
        for bad in [
            "",
            "[2,false,false]",
            "[-1,false,false]",
            "[0,false]",
            "[0,false,false,1]",
            r#"["j",false,false]"#,
            r#"{"key":"j"}"#,
        ] {
            assert_eq!(read(bad, 2), None, "{bad}");
        }
    }

    #[test]
    fn the_script_gets_everything_as_values() {
        let script = script("http://a.example/\"", &json!([{"key": "\"j"}]));
        let call = "\n)(\"colimailKeys\", \"http://a.example/\\\"\", [{\"key\":\"\\\"j\"}])";
        assert!(script.ends_with(call), "{script}");
        assert!(script.contains("event.isTrusted"));
    }
}
