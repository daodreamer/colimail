//! What only WebView2 itself can do. Its environment, which `wry` would create without telling Windows to
//! keep the crashes of the browser to itself (DESIGN.md section 7, D-106), and printing (D-116). Also what
//! only WinHTTP knows about proxies (`proxy.rs`), which has nothing to do with the browser. It is a
//! crate of its own because it cannot do without unsafe code, which the rest of the workspace forbids.
#![cfg(windows)]

pub mod proxy;

use std::{path::Path, sync::mpsc};

pub use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller as Controller;

pub use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment as Environment;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, ContextMenuRequestedEventHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2EnvironmentCompletedHandler, Error,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER,
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2_11, ICoreWebView2_16,
        ICoreWebView2EnvironmentOptions,
    },
};
use windows::{
    Win32::{
        Foundation::E_POINTER,
        Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree},
        UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_P},
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR},
};

/// The same as `wry` 0.58 uses. Setting this turns off its own ones, and without the last of them
/// Microsoft would be asked about addresses.
const ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";
/// `LOCALE_NAME_MAX_LENGTH`.
const LONGEST_LOCALE: usize = 85;

/// Creates what a window needs before its page. Like in `wry`, every window has its own, and they
/// share one browser because they have the same directory and options.
///
/// Must be called in the thread of the windows, and runs its events until it is done.
#[expect(unsafe_code, reason = "calls WebView2 and Windows")]
pub fn create(data_dir: &Path) -> Result<Environment, Error> {
    let options = options();
    let (sender, receiver) = mpsc::channel();
    let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |status, environment| {
            let environment = status
                .and_then(|()| environment.ok_or_else(|| windows::core::Error::from(E_POINTER)));
            // Only fails if nobody waits anymore.
            let _ = sender.send(environment);
            Ok(())
        },
    ));
    // SAFETY: The strings and objects live until the call returns, and WebView2 keeps its own
    // references to the objects.
    unsafe {
        // `wry` does the same, but only later. The thread keeps it until the end. If somebody has
        // chosen another mode for the thread, the call below says so.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(data_dir),
            &options,
            &created,
        )?;
    }
    Ok(webview2_com::wait_with_pump(receiver)??)
}

#[expect(unsafe_code, reason = "sets the options before anybody else has them")]
fn options() -> ICoreWebView2EnvironmentOptions {
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: These are cells without a lock, and nobody else has the object yet.
    unsafe {
        options.set_additional_browser_arguments(ARGUMENTS.to_owned());
        options.set_language(language());
        // Windows does not send the memory of a crashed page, and the message in it, to Microsoft.
        options.set_is_custom_crash_reporting_enabled(true);
    }
    options.into()
}

/// The language of the system, for the few texts that the browser itself shows.
#[expect(unsafe_code, reason = "asks Windows")]
fn language() -> String {
    let mut name = [0; LONGEST_LOCALE];
    // SAFETY: The buffer is as long as Windows is told.
    let length = unsafe {
        let language = u32::from(GetUserDefaultUILanguage());
        LCIDToLocaleName(language, Some(&mut name), LOCALE_ALLOW_NEUTRAL_NAMES)
    };
    // The length counts the zero at the end, and is zero if this has failed.
    let length = usize::try_from(length).unwrap_or(0).saturating_sub(1);
    String::from_utf16_lossy(&name[..length])
}

/// Shows the print preview of the browser in a window. Unlike `window.print()`, this needs no
/// scripts in the page.
#[expect(unsafe_code, reason = "calls WebView2")]
pub fn print(controller: &Controller) -> Result<(), Error> {
    // SAFETY: These are calls in the thread of the window, to which the objects belong.
    unsafe {
        let webview: ICoreWebView2_16 = controller.CoreWebView2()?.cast()?;
        webview.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER)?;
    }
    Ok(())
}

/// Calls `pressed` instead of printing the whole window when the user presses the key for that,
/// wherever the focus is. The menu of the browser does not offer it either.
#[expect(unsafe_code, reason = "calls WebView2 and Windows")]
pub fn take_over_printing(
    controller: &Controller,
    pressed: impl Fn() + 'static,
) -> Result<(), Error> {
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
            let is_held = |key: u16| GetKeyState(i32::from(key)) < 0;
            if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                && key == u32::from(VK_P.0)
                && is_held(VK_CONTROL.0)
                && !is_held(VK_MENU.0)
            {
                args.SetHandled(true)?;
                pressed();
            }
        }
        Ok(())
    }));
    let on_menu = ContextMenuRequestedEventHandler::create(Box::new(|_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        // SAFETY: The objects and the texts are those of the event. WebView2 leaves it to us to free
        // the texts.
        unsafe {
            let items = args.MenuItems()?;
            let mut count = 0;
            items.Count(&mut count)?;
            for index in (0..count).rev() {
                let mut name = PWSTR::null();
                items.GetValueAtIndex(index)?.Name(&mut name)?;
                let is_print = name.to_string().is_ok_and(|name| name == "print");
                CoTaskMemFree(Some(name.0.cast_const().cast()));
                if is_print {
                    items.RemoveValueAtIndex(index)?;
                }
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: WebView2 keeps its own references to the handlers, for as long as there is the window.
    unsafe {
        controller.add_AcceleratorKeyPressed(&on_key, &mut token)?;
        let webview: ICoreWebView2_11 = controller.CoreWebView2()?.cast()?;
        webview.add_ContextMenuRequested(&on_menu, &mut token)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment11, ICoreWebView2EnvironmentOptions3,
    };
    use windows::core::BOOL;

    use super::*;

    /// Asks as WebView2 does.
    #[test]
    #[expect(unsafe_code, reason = "calls the interface")]
    fn crashes_are_kept_and_addresses_not_checked() {
        let options = options();
        let more: ICoreWebView2EnvironmentOptions3 = options.cast().unwrap();
        let mut is_custom = BOOL(0);
        let mut arguments = PWSTR::null();
        // SAFETY: Both get a valid place for the result. The text is leaked.
        let arguments = unsafe {
            more.IsCustomCrashReportingEnabled(&mut is_custom).unwrap();
            options.AdditionalBrowserArguments(&mut arguments).unwrap();
            arguments.to_string().unwrap()
        };
        assert!(is_custom.as_bool());
        assert!(arguments.contains("msSmartScreenProtection"));
        assert!(!language().is_empty() && !language().contains('\0'));
    }

    /// This does not start the browser. `web_data.rs` deletes what is in the directory.
    #[test]
    #[expect(unsafe_code, reason = "calls the interface")]
    fn crashes_are_written_where_they_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let environment = create(dir.path()).unwrap();
        let environment: ICoreWebView2Environment11 = environment.cast().unwrap();
        let mut path = PWSTR::null();
        // SAFETY: It gets a valid place for the result. The text is leaked.
        let path = unsafe {
            environment.FailureReportFolderPath(&mut path).unwrap();
            path.to_string().unwrap()
        };
        let expected = dir.path().join(r"EBWebView\Crashpad\reports");
        assert_eq!(Path::new(&path), expected);
    }
}
