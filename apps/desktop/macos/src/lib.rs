//! The macOS calls that need unsafe code, which the rest of the workspace forbids.
#![cfg(target_os = "macos")]

mod buttons;
mod quitting;

use std::ffi::CStr;

use objc2::{
    encode::{Encode, Encoding},
    ffi,
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};

pub use buttons::keep_buttons;
pub use quitting::ask_before_quitting;

/// The class of `mac-notification-sys` that hears about our notifications.
const DELEGATE: &CStr = c"NotificationCenterDelegate";

/// Lets the system show notifications, and play their sounds, while the application is in front.
/// "Do not disturb" and the user's settings still apply. Call this before the first notification:
/// the system may only check the delegate once. Returns whether the delegate has an answer now.
#[allow(unsafe_code)]
pub fn show_notifications_in_front() -> bool {
    extern "C-unwind" fn always(
        _this: &AnyObject,
        _name: Sel,
        _center: *mut AnyObject,
        _notification: *mut AnyObject,
    ) -> Bool {
        Bool::YES
    }
    let Some(class) = AnyClass::get(DELEGATE) else {
        return false;
    };
    let question = sel!(userNotificationCenter:shouldPresentNotification:);
    let types = if Bool::ENCODING == Encoding::Bool {
        c"B@:@@"
    } else {
        c"c@:@@"
    };
    // SAFETY: `always` and `types` match the declaration of this method in
    // `NSUserNotificationCenterDelegate`. Classes live forever, and the runtime locks them while it
    // changes them.
    unsafe {
        let answer = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool,
            Imp,
        >(always);
        let class = std::ptr::from_ref(class).cast_mut();
        ffi::class_addMethod(class, question, answer, types.as_ptr());
    }
    class.instance_method(question).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another version of the library may call its class something else.
    #[test]
    fn the_library_can_answer() {
        // Without this, the linker would leave the library out. It is not called.
        std::hint::black_box(mac_notification_sys::send_notification as *const ());
        let question = sel!(userNotificationCenter:shouldPresentNotification:);
        let class = AnyClass::get(DELEGATE).unwrap();
        assert!(class.instance_method(question).is_none());
        assert!(show_notifications_in_front());
        assert!(show_notifications_in_front());
    }
}
