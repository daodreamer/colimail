//! Changes the HTML that the browser has just put into the clipboard, because the browser cannot be
//! asked to write something else.
//!
//! The user's copy must never get lost. So the clipboard is never emptied: one format gets other
//! data in one call, and keeps the old ones if that fails. While the clipboard is open, no other
//! program can change it. Never log what is in it.

use std::{
    ptr, slice,
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
use windows::{
    Win32::{
        Foundation::{E_OUTOFMEMORY, GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, GetClipboardData, GetClipboardOwner, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowThreadProcessId, HWND_MESSAGE,
            WINDOW_EX_STYLE, WINDOW_STYLE,
        },
    },
    core::{Error, PCWSTR, Result, w},
};

use crate::Controller;

/// How long to wait for the browser after a copy. It needs a few milliseconds, and more for a very
/// long message.
const PATIENCE: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(10);

/// Gets the data of the format `HTML Format`, and returns a replacement if one is needed.
pub type Change = fn(&[u8]) -> Option<Vec<u8>>;

/// What is copied in a window. Must be used in the thread of the windows.
#[derive(Clone)]
pub struct Copies {
    webview: ICoreWebView2,
    change: Change,
    failed: fn(&Error),
}

impl Copies {
    /// `failed` is called in another thread. The clipboard is as before then.
    #[expect(unsafe_code, reason = "calls WebView2")]
    pub fn new(controller: &Controller, change: Change, failed: fn(&Error)) -> Result<Self> {
        // SAFETY: The object belongs to this thread.
        let webview = unsafe { controller.CoreWebView2()? };
        Ok(Self {
            webview,
            change,
            failed,
        })
    }

    /// Call this before the browser copies something.
    #[expect(unsafe_code, reason = "calls WebView2")]
    pub fn expect(&self) {
        let mut browser = 0;
        // SAFETY: It gets a valid place for the result, in the thread of the object.
        match unsafe { self.webview.BrowserProcessId(&mut browser) } {
            Ok(()) => expect(browser, self.change, self.failed),
            Err(error) => (self.failed)(&error),
        }
    }
}

struct Expected {
    browser: u32,
    until: Instant,
}

/// While this exists and its time is not over, a thread watches the clipboard.
static EXPECTED: Mutex<Option<Expected>> = Mutex::new(None);

fn expected() -> MutexGuard<'static, Option<Expected>> {
    EXPECTED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn expect(browser: u32, change: Change, failed: fn(&Error)) {
    let mut expected = expected();
    let is_running = expected
        .as_ref()
        .is_some_and(|it| it.until > Instant::now());
    *expected = Some(Expected {
        browser,
        until: Instant::now() + PATIENCE,
    });
    if is_running {
        return;
    }
    // Here and not in the thread, because that can begin too late.
    let number = number();
    let started = thread::Builder::new()
        .name("copied".to_owned())
        .spawn(move || watch(number, change, failed));
    if let Err(error) = started {
        *expected = None;
        failed(&error.into());
    }
}

/// Goes on until the time is over, because the user can copy again before the first copy is there.
fn watch(mut seen: u32, change: Change, failed: fn(&Error)) {
    let mut problem = None;
    loop {
        let browser = {
            let mut expected = expected();
            match &*expected {
                Some(it) if it.until > Instant::now() => it.browser,
                _ => {
                    *expected = None;
                    break;
                }
            }
        };
        if number() != seen {
            match renew(browser, change) {
                Ok(done) => (seen, problem) = (done, None),
                // Somebody else uses it, or has just changed it.
                Err(error) => problem = Some(error),
            }
        }
        thread::sleep(PAUSE);
    }
    if let Some(error) = problem {
        failed(&error);
    }
}

/// Changes what `browser` has written, if that is still in the clipboard. Returns the number of the
/// version that needs nothing more.
fn renew(browser: u32, change: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Result<u32> {
    let clipboard = Clipboard::open()?;
    let seen = number();
    if !clipboard.is_from(browser) {
        return Ok(seen);
    }
    let Some(old) = clipboard.html() else {
        return Ok(seen);
    };
    // Others do not have to wait for this.
    drop(clipboard);
    let Some(new) = change(&old) else {
        return Ok(seen);
    };
    let clipboard = Clipboard::open()?;
    // Every change has a new number, whoever makes it.
    let now = number();
    if now != seen {
        return Err(Error::empty());
    }
    clipboard.set_html(&new)?;
    Ok(number())
}

/// Changes with every change of the clipboard. It can be read without opening it.
#[expect(unsafe_code, reason = "calls Windows")]
fn number() -> u32 {
    // SAFETY: It has no conditions.
    unsafe { GetClipboardSequenceNumber() }
}

#[expect(unsafe_code, reason = "calls Windows")]
fn html_format() -> u32 {
    // SAFETY: It is a text that ends with a zero.
    unsafe { RegisterClipboardFormatW(w!("HTML Format")) }
}

/// The open clipboard. No other program can read or change it.
struct Clipboard {
    window: HWND,
}

impl Clipboard {
    #[expect(unsafe_code, reason = "calls Windows")]
    fn open() -> Result<Self> {
        // An invisible window without messages. Without an owner, other programs that have none
        // could open the clipboard at the same time.
        let (class, none) = (w!("STATIC"), PCWSTR::null());
        let (ex, style) = (WINDOW_EX_STYLE(0), WINDOW_STYLE(0));
        let parent = Some(HWND_MESSAGE);
        // SAFETY: The class is one of Windows. The window is destroyed once, in this thread, and
        // the clipboard is closed when this is dropped, in the same thread.
        unsafe {
            let window =
                CreateWindowExW(ex, class, none, style, 0, 0, 0, 0, parent, None, None, None)?;
            if let Err(error) = OpenClipboard(Some(window)) {
                let _ = DestroyWindow(window);
                return Err(error);
            }
            Ok(Self { window })
        }
    }

    /// Whether a window of this process has written what is there.
    #[expect(unsafe_code, reason = "calls Windows")]
    fn is_from(&self, process: u32) -> bool {
        let mut owner = 0;
        // SAFETY: It gets a valid place for the result. The window can be gone, and then there is
        // none.
        unsafe {
            GetClipboardOwner()
                .is_ok_and(|window| GetWindowThreadProcessId(window, Some(&mut owner)) != 0)
                && owner == process
        }
    }

    #[expect(unsafe_code, reason = "calls Windows")]
    fn html(&self) -> Option<Vec<u8>> {
        let format = html_format();
        // SAFETY: The data belong to the clipboard and stay valid while it is open. They are as
        // long as Windows says, locked while they are copied, and unlocked once.
        unsafe {
            IsClipboardFormatAvailable(format).ok()?;
            let data = HGLOBAL(GetClipboardData(format).ok()?.0);
            let start = GlobalLock(data).cast::<u8>();
            if start.is_null() {
                return None;
            }
            let copy = slice::from_raw_parts(start, GlobalSize(data)).to_vec();
            // This says that it is an error if nobody else has locked them.
            let _ = GlobalUnlock(data);
            Some(copy)
        }
    }

    /// Only this format changes. Its place among the others and the owner stay.
    #[expect(unsafe_code, reason = "calls Windows")]
    fn set_html(&self, new: &[u8]) -> Result<()> {
        // SAFETY: The memory is ours, as long as `new`, and unlocked before it is handed over.
        // Windows only takes it on success. Otherwise it is freed once.
        unsafe {
            let data = GlobalAlloc(GMEM_MOVEABLE, new.len())?;
            let start = GlobalLock(data).cast::<u8>();
            if start.is_null() {
                let _ = GlobalFree(Some(data));
                return Err(E_OUTOFMEMORY.into());
            }
            ptr::copy_nonoverlapping(new.as_ptr(), start, new.len());
            let _ = GlobalUnlock(data);
            if let Err(error) = SetClipboardData(html_format(), Some(HANDLE(data.0))) {
                let _ = GlobalFree(Some(data));
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for Clipboard {
    #[expect(unsafe_code, reason = "calls Windows")]
    fn drop(&mut self) {
        // SAFETY: It is open, nobody has its data, and the window is ours.
        unsafe {
            let _ = CloseClipboard();
            let _ = DestroyWindow(self.window);
        }
    }
}

#[cfg(test)]
mod tests;
