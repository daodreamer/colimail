//! The window is drawn again when the system moves its buttons, because only then they are put in their place.
//! Has a `main` of its own: windows only exist on the main thread, where the usual tests do not run.

#[cfg(target_os = "macos")]
const NAME: &str = "a_window_is_drawn_again_when_its_buttons_move";

fn main() {
    #[cfg(target_os = "macos")]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let has = |name: &str| args.iter().any(|arg| arg == name);
        if has("--list") {
            // What `cargo nextest` asks for. There are none to ignore.
            if !has("--ignored") {
                println!("{NAME}: test");
            }
        } else if !has("--ignored") {
            check();
            println!("test {NAME} ... ok");
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn check() {
    use std::cell::Cell;

    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    };
    use objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowButton, NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    define_class!(
        // SAFETY: a view can have subclasses, and this one has nothing to drop.
        #[unsafe(super(NSView))]
        #[thread_kind = MainThreadOnly]
        #[name = "ColimailTestPage"]
        #[ivars = Cell<u32>]
        struct Page;

        impl Page {
            // SAFETY: it has the signature of `NSView`.
            #[unsafe(method(setNeedsDisplay:))]
            fn set_needs_display(&self, needs: bool) {
                self.ivars().set(self.ivars().get() + u32::from(needs));
            }
        }
    );

    let main = MainThreadMarker::new().unwrap();
    let _application = NSApplication::sharedApplication(main);
    let place = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(600.0, 400.0));
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::FullSizeContentView;
    // SAFETY: it is not released when it closes, so only `window` owns it.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            place,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    // SAFETY: `init` takes nothing and returns the view.
    let page: Retained<Page> =
        unsafe { msg_send![super(Page::alloc(main).set_ivars(Cell::new(0))), init] };
    window.setContentView(Some(&page));
    let close = window
        .standardWindowButton(NSWindowButton::CloseButton)
        .unwrap();
    // SAFETY: the window keeps them.
    let bar = unsafe { close.superview().unwrap().superview().unwrap() };

    // For every window once more, as when another one opens.
    assert!(colimail_macos::keep_buttons());
    assert!(colimail_macos::keep_buttons());
    let asked = || page.ivars().replace(0);
    asked();

    let mut size = bar.frame().size;
    size.height += 12.0;
    bar.setFrameSize(size);
    assert_ne!(asked(), 0, "the bar has changed");

    let mut origin = close.frame().origin;
    origin.x += 7.0;
    close.setFrameOrigin(origin);
    assert_eq!(asked(), 1, "a button has moved, which only counts once");

    // Nothing else, or it would never stop.
    close.setFrameOrigin(origin);
    bar.setFrameSize(size);
    assert_eq!(asked(), 0);

    std::thread::spawn(|| assert!(!colimail_macos::keep_buttons()))
        .join()
        .unwrap();
}
