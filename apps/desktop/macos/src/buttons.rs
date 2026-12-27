//! The three buttons of a window stay where the application has put them (DESIGN.md section 15.7).

use std::cell::OnceCell;

use objc2::{MainThreadMarker, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{
    NSApplication, NSView, NSViewFrameDidChangeNotification, NSWindow, NSWindowButton,
    NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject};

define_class!(
    // SAFETY: `NSObject` can have subclasses, and this one has nothing to drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "ColimailButtonWatch"]
    struct Watch;

    #[allow(unsafe_code)]
    impl Watch {
        // SAFETY: this is what the centre calls it with.
        #[unsafe(method(frameChanged:))]
        fn frame_changed(&self, notification: &NSNotification) {
            let view = notification
                .object()
                .and_then(|object| object.downcast::<NSView>().ok());
            if let Some(page) = view
                .and_then(|view| view.window())
                .and_then(|window| window.contentView())
            {
                page.setNeedsDisplay(true);
            }
        }
    }
);

thread_local! {
    static WATCH: OnceCell<Retained<Watch>> = const { OnceCell::new() };
}

/// What the system moves when it puts the buttons back: the first one, and the bar around the bar they are in.
fn movable(window: &NSWindow) -> Option<[Retained<NSView>; 2]> {
    let close = window.standardWindowButton(NSWindowButton::CloseButton)?;
    // SAFETY: both are used at once, and nothing takes them out of the window meanwhile.
    #[allow(unsafe_code)]
    let bar = unsafe { close.superview()?.superview()? };
    Some([Retained::into_super(Retained::into_super(close)), bar])
}

/// Tauri moves the buttons when it draws the window, but the system puts them back at other times as well,
/// for example when somebody starts or stops to share the window. This lets every window with a page under
/// its title bar draw itself again whenever that happens. That is still before anybody can see it.
///
/// Call this on the main thread for every new window. Those that it knows already do not mind. Returns
/// whether it could look for them.
#[allow(unsafe_code)]
pub fn keep_buttons() -> bool {
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    let center = NSNotificationCenter::defaultCenter();
    WATCH.with(|watch| {
        // SAFETY: `init` of `NSObject` takes nothing and returns the object.
        let watch = watch.get_or_init(|| unsafe { msg_send![main.alloc::<Watch>(), init] });
        for window in NSApplication::sharedApplication(main).windows() {
            if !window
                .styleMask()
                .contains(NSWindowStyleMask::FullSizeContentView)
            {
                continue;
            }
            for view in movable(&window).into_iter().flatten() {
                view.setPostsFrameChangedNotifications(true);
                // SAFETY: the method exists and takes a notification, and the watch lives as long as this
                // thread. The centre only compares the view and forgets the watch by itself.
                unsafe {
                    let name = Some(NSViewFrameDidChangeNotification);
                    center.removeObserver_name_object(watch, name, Some(&view));
                    center.addObserver_selector_name_object(
                        watch,
                        sel!(frameChanged:),
                        name,
                        Some(&view),
                    );
                }
            }
        }
    });
    true
}
