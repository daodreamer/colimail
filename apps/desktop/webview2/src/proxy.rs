//! Asks Windows for the proxies of the user, and lets it run the scripts that decide about them
//! (DESIGN.md section 7, D-117). What the answers mean is up to `mail-proto`.
//!
//! Only `WinHttpGetProxyForUrlEx` is good enough for a script. The older `WinHttpGetProxyForUrl` says
//! that there is no proxy if it does not know one that the script wants, such as `SOCKS5`.

use std::{
    ffi::c_void,
    sync::mpsc::{self, Sender},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{ERROR_IO_PENDING, GlobalFree, HGLOBAL},
        Networking::WinHttp::{
            ERROR_WINHTTP_AUTODETECTION_FAILED, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ASYNC_RESULT,
            WINHTTP_AUTO_DETECT_TYPE_DHCP, WINHTTP_AUTO_DETECT_TYPE_DNS_A,
            WINHTTP_AUTOPROXY_CONFIG_URL, WINHTTP_AUTOPROXY_OPTIONS,
            WINHTTP_CALLBACK_FLAG_ALL_NOTIFICATIONS,
            WINHTTP_CALLBACK_STATUS_GETPROXYFORURL_COMPLETE,
            WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING, WINHTTP_CALLBACK_STATUS_REQUEST_ERROR,
            WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_FLAG_ASYNC, WINHTTP_PROXY_RESULT,
            WinHttpCloseHandle, WinHttpCreateProxyResolver, WinHttpDetectAutoProxyConfigUrl,
            WinHttpFreeProxyResult, WinHttpGetIEProxyConfigForCurrentUser, WinHttpGetProxyForUrlEx,
            WinHttpGetProxyResult, WinHttpOpen, WinHttpSetStatusCallback,
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, PWSTR},
};

/// What the user has chosen in the settings of Windows.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub detects: bool,
    pub script: Option<String>,
    pub servers: Option<String>,
    pub exceptions: Option<String>,
}

/// Takes a text that Windows leaves to us to free.
#[expect(unsafe_code, reason = "frees a text of Windows")]
fn take(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: It is a text that ends with a zero, and nobody uses it after this. WinHTTP says that it
    // has to be freed like this.
    unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        let _ = GlobalFree(Some(HGLOBAL(text.0.cast())));
        Some(copy)
    }
}

/// `None` if Windows does not say.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn settings() -> Option<Settings> {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: It gets a valid place for the result.
    unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) }.ok()?;
    Some(Settings {
        detects: config.fAutoDetect.as_bool(),
        script: take(config.lpszAutoConfigUrl),
        servers: take(config.lpszProxy),
        exceptions: take(config.lpszProxyBypass),
    })
}

/// Looks for a script in the network. `Ok(None)` if there is none. May take seconds.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn detect() -> Result<Option<String>, windows::core::Error> {
    let mut address = PWSTR::null();
    let ways = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
    // SAFETY: It gets a valid place for the result.
    match unsafe { WinHttpDetectAutoProxyConfigUrl(ways, &mut address) } {
        Ok(()) => Ok(take(address)),
        Err(error) if error.code() == HRESULT::from_win32(ERROR_WINHTTP_AUTODETECTION_FAILED) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Closes a handle of WinHTTP.
struct Handle(*mut c_void);

impl Drop for Handle {
    #[expect(unsafe_code, reason = "calls Windows")]
    fn drop(&mut self) {
        // SAFETY: The handle is open, and nobody else closes it.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Called by WinHTTP in a thread of its own. The context is a boxed sender, which lives until the
/// last call.
#[expect(unsafe_code, reason = "is called by Windows")]
unsafe extern "system" fn on_status(
    _: *mut c_void,
    context: usize,
    status: u32,
    information: *mut c_void,
    _: u32,
) {
    let context = context as *mut Sender<bool>;
    if context.is_null() {
        return;
    }
    // SAFETY: `run` has made the context out of a box. The handle that has it is closed only once,
    // and WinHTTP does not call this for it afterwards.
    unsafe {
        match status {
            // Only fails if nobody waits anymore.
            WINHTTP_CALLBACK_STATUS_GETPROXYFORURL_COMPLETE => {
                let _ = (*context).send(true);
            }
            WINHTTP_CALLBACK_STATUS_REQUEST_ERROR => {
                let result = information.cast::<WINHTTP_ASYNC_RESULT>();
                debug_assert!(!result.is_null() && (*result).dwError != 0);
                let _ = (*context).send(false);
            }
            WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING => drop(Box::from_raw(context)),
            _ => {}
        }
    }
}

/// Runs the script at an address for another address. Returns the name of the first proxy that the
/// script wants, or `None` if it failed or wants none that Windows knows.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn run(script: &str, address: &str, patience: Duration) -> Option<String> {
    let (sender, receiver) = mpsc::channel();
    let (script, address) = (HSTRING::from(script), HSTRING::from(address));
    // SAFETY: All pointers are valid for the calls, and the texts live until the end. The context is
    // explained at `on_status`. The result is only read after WinHTTP has said that it is there, and
    // is freed once.
    unsafe {
        let session = WinHttpOpen(
            PCWSTR::null(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            WINHTTP_FLAG_ASYNC,
        );
        if session.is_null() {
            return None;
        }
        // They are closed in the opposite order.
        let session = Handle(session);
        WinHttpSetStatusCallback(
            session.0,
            Some(on_status),
            WINHTTP_CALLBACK_FLAG_ALL_NOTIFICATIONS,
            0,
        );
        let mut resolver = std::ptr::null_mut();
        if WinHttpCreateProxyResolver(session.0, &mut resolver) != 0 {
            return None;
        }
        let resolver = Handle(resolver);
        let options = WINHTTP_AUTOPROXY_OPTIONS {
            dwFlags: WINHTTP_AUTOPROXY_CONFIG_URL,
            lpszAutoConfigUrl: PCWSTR(script.as_ptr()),
            ..Default::default()
        };
        let context = Box::into_raw(Box::new(sender));
        let started =
            WinHttpGetProxyForUrlEx(resolver.0, &address, &options, Some(context as usize));
        if started != ERROR_IO_PENDING.0 {
            // Whether the handle has the context now is not documented. A few bytes may be lost.
            return None;
        }
        if receiver.recv_timeout(patience) != Ok(true) {
            return None;
        }
        let mut result = WINHTTP_PROXY_RESULT::default();
        if WinHttpGetProxyResult(resolver.0, &mut result) != 0 {
            return None;
        }
        let entries = if result.pEntries.is_null() {
            &[]
        } else {
            std::slice::from_raw_parts(result.pEntries, result.cEntries as usize)
        };
        let first = entries.first().filter(|entry| entry.fProxy.as_bool());
        let name = first
            .filter(|entry| !entry.pwszProxy.is_null())
            .map(|entry| String::from_utf16_lossy(entry.pwszProxy.as_wide()));
        WinHttpFreeProxyResult(&mut result);
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads them. What they are is up to the computer.
    #[test]
    fn windows_says_what_the_user_has_chosen() {
        assert!(settings().is_some());
    }

    #[test]
    fn a_script_that_is_not_there_fails() {
        let patience = Duration::from_secs(10);
        for script in ["http://127.0.0.1:9/p.pac", "file:///C:/p.pac", "nonsense"] {
            assert_eq!(run(script, "http://pic.example/", patience), None);
        }
    }

    #[test]
    fn nobody_waits_for_ever() {
        // It takes the connection and says nothing.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let script = format!("http://{}/p.pac", listener.local_addr().unwrap());
        let start = std::time::Instant::now();
        let patience = Duration::from_millis(300);
        assert_eq!(run(&script, "http://pic.example/", patience), None);
        assert!(start.elapsed() < Duration::from_secs(20));
    }
}
