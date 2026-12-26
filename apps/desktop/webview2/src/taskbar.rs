//! The number on the button of a window in the taskbar, and when it and the icon in the tray have
//! to be drawn again. Everything here must be called in the thread of the windows.

use std::sync::LazyLock;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI},
            Shell::{
                DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass,
                TaskbarList,
            },
            WindowsAndMessaging::{
                CreateIcon, DestroyIcon, RegisterWindowMessageW, SM_CXSMICON, WM_DISPLAYCHANGE,
                WM_DPICHANGED, WM_NCDESTROY, WM_SETTINGCHANGE,
            },
        },
    },
    core::{HSTRING, Result, w},
};

/// Any number that no other code uses for these windows.
const ID: usize = 0x436f_6c69;

/// Why the icons may have to be drawn again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// There is a new taskbar, or a new button in it: it has nothing of what was shown before.
    Taskbar,
    /// The size may be another one.
    Display,
}

type Listener = Box<dyn Fn(Change)>;

/// What the taskbar sends to all windows when it starts, and to a window when its button is there.
#[expect(unsafe_code, reason = "calls Windows")]
static NEW_TASKBAR: LazyLock<[u32; 2]> = LazyLock::new(|| {
    // SAFETY: Both are texts that end with a zero.
    unsafe {
        [
            RegisterWindowMessageW(w!("TaskbarCreated")),
            RegisterWindowMessageW(w!("TaskbarButtonCreated")),
        ]
    }
});

/// How many pixels wide and high small icons are in the taskbar of the primary screen.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn icon_size() -> u32 {
    let (mut dpi, mut same) = (0, 0);
    // SAFETY: The pointers are to variables of this function.
    let size = unsafe {
        let screen = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        // Without a screen, the size does not matter.
        let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut same);
        GetSystemMetricsForDpi(SM_CXSMICON, dpi.max(96))
    };
    u32::try_from(size).unwrap_or(0).max(16)
}

/// Calls `listener` for as long as the window exists. It is called while Windows waits for an answer,
/// so it must not do the work itself. Only call this once for a window.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn watch(window: HWND, listener: impl Fn(Change) + 'static) -> Result<()> {
    let listener: Box<Listener> = Box::new(Box::new(listener));
    let data = Box::into_raw(listener);
    // SAFETY: `on_message` has the right signature, and frees the data at the end of the window.
    let is_set = unsafe { SetWindowSubclass(window, Some(on_message), ID, data as usize) };
    if !is_set.as_bool() {
        // SAFETY: Nobody else has got the pointer.
        drop(unsafe { Box::from_raw(data) });
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

#[expect(unsafe_code, reason = "is called by Windows")]
unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let data = data as *mut Listener;
    if message == WM_NCDESTROY {
        // SAFETY: This is the last message, so `data` from `watch` is not used anymore.
        unsafe {
            let _ = RemoveWindowSubclass(window, Some(on_message), ID);
            drop(Box::from_raw(data));
            return DefSubclassProc(window, message, wparam, lparam);
        }
    }
    // First, because the window shows its old icon again when there is a new taskbar.
    // SAFETY: These are the arguments that Windows gave.
    let answer = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    let change = match message {
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => Change::Display,
        _ if NEW_TASKBAR.contains(&message) => Change::Taskbar,
        _ => return answer,
    };
    // SAFETY: The data is there until the last message, which none of these messages causes.
    unsafe { (*data)(change) };
    answer
}

/// Shows a picture on the button of the window, or removes it. `rgba` has four bytes for each pixel of
/// a square. Screen readers get the description.
#[expect(unsafe_code, reason = "calls Windows")]
pub fn show_on_button(
    window: HWND,
    picture: Option<(&[u8], u32)>,
    description: &str,
) -> Result<()> {
    let icon = picture.map(|(rgba, side)| {
        let bgra: Vec<_> = rgba
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[red, green, blue, alpha]| [blue, green, red, alpha])
            .collect();
        assert_eq!(bgra.len(), (side * side * 4) as usize);
        // Windows ignores it because the picture has alpha. It has one bit for each pixel, and an
        // even number of bytes for each line.
        let mask = vec![0u8; (side.div_ceil(16) * 2 * side) as usize];
        let side = side.cast_signed();
        // SAFETY: Both buffers are as large as the size and the depth say.
        unsafe { CreateIcon(None, side, side, 1, 32, mask.as_ptr(), bgra.as_ptr()) }
    });
    let icon = icon.transpose()?;
    // SAFETY: The arguments are valid. The taskbar makes a copy of the icon.
    unsafe {
        let show = || {
            let taskbar: ITaskbarList3 =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            taskbar.HrInit()?;
            let text = HSTRING::from(description);
            taskbar.SetOverlayIcon(window, icon.unwrap_or_default(), &text)
        };
        let result = show();
        if let Some(icon) = icon {
            let _ = DestroyIcon(icon);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WM_NULL, WS_OVERLAPPED,
    };

    use super::*;

    /// A window that is never shown gets the messages of the taskbar, but only this one: nothing is
    /// sent to the windows of other programs.
    #[test]
    #[expect(unsafe_code, reason = "calls Windows")]
    fn windows_notice_a_new_taskbar_and_another_size() {
        let window = unsafe {
            let style = WINDOW_EX_STYLE::default();
            let (class, title) = (w!("STATIC"), w!(""));
            let parts = (None, None, None, None);
            CreateWindowExW(
                style,
                class,
                title,
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                parts.0,
                parts.1,
                parts.2,
                parts.3,
            )
        };
        let window = window.unwrap();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let listener = Rc::clone(&seen);
        watch(window, move |change| listener.borrow_mut().push(change)).unwrap();
        let [taskbar, button] = *NEW_TASKBAR;
        for message in [taskbar, WM_NULL, button, WM_DPICHANGED, WM_DISPLAYCHANGE] {
            unsafe { SendMessageW(window, message, None, None) };
        }
        let expected = [
            Change::Taskbar,
            Change::Taskbar,
            Change::Display,
            Change::Display,
        ];
        assert_eq!(*seen.borrow(), expected);
        unsafe { DestroyWindow(window) }.unwrap();
        // The listener is gone with the window.
        assert_eq!(Rc::strong_count(&seen), 1);
    }

    #[test]
    fn small_icons_have_a_size() {
        assert!((16..=80).contains(&icon_size()));
    }
}
