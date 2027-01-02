//! Quitting from the menu, with its key or from the Dock asks the application first.

use std::sync::OnceLock;

use objc2::{
    MainThreadMarker,
    encode::{Encode, Encoding},
    ffi, msg_send,
    rc::Retained,
    runtime::{AnyObject, Imp, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

/// `kAEQuitReason`.
const REASON: u32 = u32::from_be_bytes(*b"why?");
/// `kAEQuitAll`, the only reason that is not about the end of the session.
const QUIT_ALL: u32 = u32::from_be_bytes(*b"quia");

static QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Whether the user logs out, restarts the computer or shuts it down, which nobody should block.
#[allow(unsafe_code)]
fn is_session_ending() -> bool {
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        // It comes from the menu.
        return false;
    };
    // SAFETY: both methods take a code of four characters, and return a descriptor or nothing.
    let reason: Option<Retained<NSAppleEventDescriptor>> = unsafe {
        let attribute: Option<Retained<NSAppleEventDescriptor>> =
            msg_send![&event, attributeDescriptorForKeyword: REASON];
        attribute.or_else(|| msg_send![&event, paramDescriptorForKeyword: REASON])
    };
    // A reason that is not known yet is not blocked either.
    reason
        .is_some_and(|reason| ![reason.typeCodeValue(), reason.enumCodeValue()].contains(&QUIT_ALL))
}

/// Calls `quit` on the main thread whenever the user wants to quit in a way that macOS handles
/// itself: with the menu, its key or the Dock. The application goes on, and has to end on its own.
/// It is not asked at the end of the session.
///
/// Call this once on the main thread while the event loop exists. Returns whether it works.
#[allow(unsafe_code)]
pub fn ask_before_quitting(quit: impl Fn() + Send + Sync + 'static) -> bool {
    extern "C-unwind" fn should_terminate(
        _this: &AnyObject,
        _name: Sel,
        _application: *mut AnyObject,
    ) -> NSApplicationTerminateReply {
        match QUIT.get() {
            Some(quit) if !is_session_ending() => {
                quit();
                NSApplicationTerminateReply::TerminateCancel
            }
            _ => NSApplicationTerminateReply::TerminateNow,
        }
    }
    let Some(delegate) =
        MainThreadMarker::new().and_then(|main| NSApplication::sharedApplication(main).delegate())
    else {
        return false;
    };
    let question = sel!(applicationShouldTerminate:);
    // One of the event loop itself would do something that is not known here.
    if delegate.respondsToSelector(question) || QUIT.set(Box::new(quit)).is_err() {
        return false;
    }
    let object: &AnyObject =
        AsRef::<ProtocolObject<dyn NSApplicationDelegate>>::as_ref(&*delegate).as_ref();
    let types = if NSApplicationTerminateReply::ENCODING == Encoding::ULongLong {
        c"Q@:@"
    } else {
        c"L@:@"
    };
    // SAFETY: `should_terminate` and `types` match the declaration of this method in
    // `NSApplicationDelegate`. Classes live forever, and the runtime locks them while it changes
    // them.
    unsafe {
        let answer = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply,
            Imp,
        >(should_terminate);
        let class = std::ptr::from_ref(object.class()).cast_mut();
        ffi::class_addMethod(class, question, answer, types.as_ptr()).as_bool()
    }
}
