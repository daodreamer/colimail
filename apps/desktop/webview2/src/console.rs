//! The terminal that has started the program. A program with windows has none of its own.
#![allow(unsafe_code)]

use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

/// Lets what is printed appear in that terminal. Output that was redirected stays as it is.
pub fn attach_to_parent() {
    // Safety: takes no pointers. It fails without a terminal, and then there is nowhere to print.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
