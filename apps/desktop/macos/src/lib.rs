//! What macOS can only be asked for with unsafe code, which the rest of the workspace forbids (DESIGN.md
//! section 8, D-145).
#![cfg(target_os = "macos")]

mod buttons;

use std::ffi::CStr;

use objc2::{
    encode::{Encode, Encoding},
    ffi,
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};

pub use buttons::keep_buttons;

/// The class of `mac-notification-sys` that hears about our notifications.
const DELEGATE: &CStr = c"NotificationCenterDelegate";

/// Lets the system show notifications, and play their sounds, also while the application is in front. It
/// asks the delegate about that, and the one of the library has no answer, which is a no. "Do not disturb"
/// and the choices of the user still count.
///
/// Call this before the first notification: the system may only look once at what the delegate can do.
/// Returns whether the delegate has an answer now.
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
    // SAFETY: `always` takes and returns what `NSUserNotificationCenterDelegate` says for this method, and
    // `types` says the same. Classes live forever, and the runtime locks them while it changes them. If the
    // class has the method already, nothing happens.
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
