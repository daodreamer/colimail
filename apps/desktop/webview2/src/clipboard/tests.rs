//! The clipboard is that of the user, so nothing here may touch it. A window station has one of its own.

use std::{env, process::Command, sync::mpsc};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            DataExchange::{CountClipboardFormats, EmptyClipboard, EnumClipboardFormats},
            StationsAndDesktops::{
                CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS,
                GetProcessWindowStation, GetUserObjectInformationW, SetProcessWindowStation,
                SetThreadDesktop, UOI_NAME,
            },
        },
        UI::WindowsAndMessaging::{
            DefWindowProcW, GWLP_WNDPROC, SetWindowLongPtrW, WM_RENDERFORMAT,
        },
    },
    core::PCWSTR,
};

use super::*;

const IN_STATION: &str = "COLIMAIL_TEST_IN_STATION";
const TEXT: u32 = 13;
const OLD: &[u8] = b"old\0";
const NEW: &[u8] = b"something new\0";

/// A process has one window station, so this needs a process of its own.
#[test]
fn only_what_the_browser_has_just_copied_is_changed() {
    if env::var_os(IN_STATION).is_some() {
        return in_station();
    }
    let name = "clipboard::tests::only_what_the_browser_has_just_copied_is_changed";
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(IN_STATION, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("all of it was checked"), "{said}");
}

#[expect(unsafe_code, reason = "calls Windows")]
fn station() -> String {
    let mut name = [0_u16; 256];
    // SAFETY: The buffer is as long as Windows is told, in bytes.
    unsafe {
        let station = GetProcessWindowStation().unwrap();
        let (place, length) = (name.as_mut_ptr().cast(), size_of_val(&name) as u32);
        GetUserObjectInformationW(HANDLE(station.0), UOI_NAME, Some(place), length, None).unwrap();
    }
    String::from_utf16_lossy(&name)
        .trim_end_matches('\0')
        .to_owned()
}

/// Everything ends with the process.
#[expect(unsafe_code, reason = "calls Windows")]
fn leave_the_user() {
    let before = station();
    // SAFETY: The texts end with a zero. This thread has no windows yet, and the numbers are the rights
    // `WINSTA_ALL_ACCESS` and `GENERIC_ALL`.
    unsafe {
        let station = CreateWindowStationW(PCWSTR::null(), 0, 0x37f, None).unwrap();
        SetProcessWindowStation(station).unwrap();
        let desktop = CreateDesktopW(
            w!("colimail-test"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            0x1000_0000,
            None,
        );
        SetThreadDesktop(desktop.unwrap()).unwrap();
    }
    assert_ne!(station(), before, "this is still the clipboard of the user");
}

/// Answers for a format that was only announced.
#[expect(unsafe_code, reason = "calls Windows")]
extern "system" fn answer(window: HWND, message: u32, format: WPARAM, more: LPARAM) -> LRESULT {
    if message == WM_RENDERFORMAT {
        put(u32::try_from(format.0).unwrap(), b"late\0");
        return LRESULT(0);
    }
    // SAFETY: This is what Windows has asked for.
    unsafe { DefWindowProcW(window, message, format, more) }
}

/// Stands for the browser. Like that, it writes with a window.
#[expect(unsafe_code, reason = "calls Windows")]
fn browser() -> HWND {
    // SAFETY: The class is one of Windows, and `answer` is what it has to be.
    unsafe {
        let (class, none) = (w!("STATIC"), PCWSTR::null());
        let (ex, style) = (WINDOW_EX_STYLE(0), WINDOW_STYLE(0));
        let parent = Some(HWND_MESSAGE);
        let window =
            CreateWindowExW(ex, class, none, style, 0, 0, 0, 0, parent, None, None, None).unwrap();
        SetWindowLongPtrW(window, GWLP_WNDPROC, answer as *const () as isize);
        window
    }
}

#[expect(unsafe_code, reason = "calls Windows")]
fn put(format: u32, data: &[u8]) {
    // SAFETY: The memory is as long as the data, and Windows takes it.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, data.len()).unwrap();
        ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(memory).cast(), data.len());
        let _ = GlobalUnlock(memory);
        SetClipboardData(format, Some(HANDLE(memory.0))).unwrap();
    }
}

#[expect(unsafe_code, reason = "calls Windows")]
fn custom() -> [u32; 2] {
    // SAFETY: The texts end with a zero.
    unsafe {
        [
            RegisterClipboardFormatW(w!("Colimail test")),
            RegisterClipboardFormatW(w!("Colimail test, late")),
        ]
    }
}

/// Copies something, as other programs do as well.
#[expect(unsafe_code, reason = "calls Windows")]
fn copy(owner: Option<HWND>, html: Option<&[u8]>) {
    let [other, late] = custom();
    // SAFETY: The window is one of this thread, if there is one, and the clipboard is closed again.
    unsafe {
        patiently(|| OpenClipboard(owner).ok());
        EmptyClipboard().unwrap();
        if owner.is_some() {
            put(other, b"first\0");
            if let Some(html) = html {
                put(html_format(), html);
            }
            put(TEXT, b"t\0e\0x\0t\0\0\0");
            // Without data, which is an error for this binding only.
            let _ = SetClipboardData(late, None);
        }
        CloseClipboard().unwrap();
    }
}

#[expect(unsafe_code, reason = "calls Windows")]
fn formats() -> Vec<u32> {
    let _open = open();
    let mut all = vec![0];
    // SAFETY: The clipboard is open.
    unsafe {
        while let next @ 1.. = EnumClipboardFormats(*all.last().unwrap()) {
            all.push(next);
        }
        assert_eq!(usize::try_from(CountClipboardFormats()), Ok(all.len() - 1));
    }
    all
}

#[expect(unsafe_code, reason = "calls Windows")]
fn read(format: u32) -> Option<Vec<u8>> {
    let _open = open();
    // SAFETY: As in `Clipboard::html`.
    unsafe {
        let data = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(data).cast::<u8>();
        let copy = slice::from_raw_parts(start, GlobalSize(data)).to_vec();
        let _ = GlobalUnlock(data);
        Some(copy)
    }
}

#[expect(unsafe_code, reason = "calls Windows")]
fn owner() -> HWND {
    // SAFETY: It has no conditions.
    unsafe { GetClipboardOwner().unwrap() }
}

fn html() -> Option<Vec<u8>> {
    read(html_format())
}

fn to_new(old: &[u8]) -> Option<Vec<u8>> {
    (old == OLD).then(|| NEW.to_vec())
}

fn in_station() {
    leave_the_user();
    let window = browser();
    let me = std::process::id();
    let [other, late] = custom();

    // Only the HTML is another one.
    copy(Some(window), Some(OLD));
    let before = formats();
    let copied = number();
    let done = renew(me, to_new).unwrap();
    assert!(done != copied && done == number());
    assert_eq!(formats(), before);
    assert_eq!(html().unwrap(), NEW);
    assert_eq!(read(other).unwrap(), b"first\0");
    assert_eq!(read(TEXT).unwrap(), b"t\0e\0x\0t\0\0\0");
    assert_eq!(read(late).unwrap(), b"late\0");
    assert!(open().is_from(me));
    assert_eq!(owner(), window);

    // Without anything to change, nothing is written. That is so for what was just changed as well.
    let before = number();
    assert_eq!(renew(me, to_new), Ok(before));
    copy(Some(window), None);
    let before = number();
    assert_eq!(renew(me, |_| unreachable!()), Ok(before));
    assert_eq!((number(), html()), (before, None));

    // It is from another program, or from nobody.
    copy(Some(window), Some(OLD));
    let before = number();
    assert_eq!(renew(me + 1, |_| unreachable!()), Ok(before));
    assert_eq!((number(), html().unwrap()), (before, OLD.to_vec()));
    copy(None, None);
    assert_eq!(renew(me, |_| unreachable!()), Ok(number()));

    // Something else is copied in the meantime, even if it looks the same.
    copy(Some(window), Some(OLD));
    let copy_again = |old: &[u8]| {
        copy(Some(window), Some(OLD));
        to_new(old)
    };
    assert!(renew(me, copy_again).is_err());
    assert_eq!(html().unwrap(), OLD);

    // Somebody else has it open: first from the beginning, then only when it is to be written.
    let before = number();
    let held = hold();
    assert!(renew(me, |_| unreachable!()).is_err());
    drop(held);
    let held = Mutex::new(None);
    let hold_then = |old: &[u8]| {
        *held.lock().unwrap() = Some(hold());
        to_new(old)
    };
    assert!(renew(me, hold_then).is_err());
    drop(held);
    assert_eq!((number(), html().unwrap()), (before, OLD.to_vec()));
    // Programs without a window have to wait as well.
    let held = hold();
    assert!(thread::spawn(open_without_window).join().unwrap().is_err());
    drop(held);

    // The whole of it, with a second copy while it still waits.
    for _ in 0..2 {
        expect(me, to_new, |error| panic!("{error}"));
        copy(Some(window), Some(OLD));
        until(|| html().as_deref() == Some(NEW));
    }
    // It ends by itself.
    expected().as_mut().unwrap().until = Instant::now();
    until(|| expected().is_none());
    copy(Some(window), Some(OLD));
    assert_eq!(html().unwrap(), OLD);
    copy(None, None);
    println!("all of it was checked");
}

#[expect(unsafe_code, reason = "calls Windows")]
fn open_without_window() -> Result<()> {
    // SAFETY: If this succeeds, the test fails, and the process ends.
    unsafe { OpenClipboard(None) }
}

/// Another thread opens the clipboard until the result is dropped.
struct Held(Option<mpsc::Sender<()>>, Option<thread::JoinHandle<()>>);

fn hold() -> Held {
    let (end, ended) = mpsc::channel();
    let (tell, is_open) = mpsc::channel();
    let thread = thread::spawn(move || {
        let _open = open();
        tell.send(()).unwrap();
        let _ = ended.recv();
    });
    is_open.recv().unwrap();
    Held(Some(end), Some(thread))
}

impl Drop for Held {
    fn drop(&mut self) {
        drop(self.0.take());
        self.1.take().unwrap().join().unwrap();
    }
}

/// The thread that is tested can have it open for a moment.
fn open() -> Clipboard {
    patiently(|| Clipboard::open().ok())
}

/// The patience is only for a computer that is very busy.
fn patiently<T>(get: impl Fn() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(it) = get() {
            return it;
        }
        assert!(Instant::now() < end, "it never happens");
        thread::yield_now();
    }
}

fn until(is_done: impl Fn() -> bool) {
    patiently(|| is_done().then_some(()));
}
