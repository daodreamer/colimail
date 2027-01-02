//! Who is asked before the application ends. Has a `main` of its own, because the event loop needs
//! the main thread, and because every case ends its process.

#[cfg(target_os = "macos")]
const NAME: &str = "quitting_asks_the_application_but_logging_out_does_not";

fn main() {
    #[cfg(target_os = "macos")]
    {
        if let Ok(case) = std::env::var(macos::CASE) {
            macos::run(case);
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        let has = |name: &str| args.iter().any(|arg| arg == name);
        if has("--list") {
            // What `cargo nextest` asks for. There are none to ignore.
            if !has("--ignored") {
                println!("{NAME}: test");
            }
        } else if !has("--ignored") {
            macos::check();
            println!("test {NAME} ... ok");
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
    use std::{
        process::{Command, exit},
        sync::atomic::{AtomicU32, Ordering},
        thread,
        time::Duration,
    };

    use objc2::{
        MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObject},
        sel,
    };
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSAppleEventDescriptor, NSError};
    use tao::{
        event::{Event, StartCause},
        event_loop::{ControlFlow, EventLoop},
        platform::macos::{ActivationPolicy, EventLoopExtMacOS},
    };

    /// Tells a process which case it is.
    pub const CASE: &str = "COLIMAIL_TEST_QUITTING";
    /// The application ends itself.
    const ITSELF: &str = "itself";
    /// What macOS gives as the reason at the end of a session.
    const REASONS: [&str; 6] = ["logo", "rlgo", "rrst", "rsdn", "rest", "shut"];

    /// How often the application was asked.
    static ASKED: AtomicU32 = AtomicU32::new(0);

    pub fn check() {
        for case in REASONS.into_iter().chain([ITSELF]) {
            let program = std::env::current_exe().unwrap();
            let output = Command::new(program).env(CASE, case).output().unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{case}: {output:?}");
            let asked = if case == ITSELF { 0 } else { 3 };
            assert_eq!(text, format!("the end, asked {asked} times\n"), "{case}");
        }
    }

    const fn code(name: [u8; 4]) -> u32 {
        u32::from_be_bytes(name)
    }

    /// Sends this process what the Dock and the system send.
    fn send_quit(reason: Option<[u8; 4]>) {
        let target = NSAppleEventDescriptor::currentProcessDescriptor();
        // SAFETY: these are the types of the declarations. `1` is `NSAppleEventSendNoReply`.
        unsafe {
            let event: Retained<NSAppleEventDescriptor> = msg_send![
                objc2::class!(NSAppleEventDescriptor),
                appleEventWithEventClass: code(*b"aevt"),
                eventID: code(*b"quit"),
                targetDescriptor: &*target,
                returnID: -1_i16,
                transactionID: 0_i32,
            ];
            if let Some(reason) = reason {
                let reason = NSAppleEventDescriptor::descriptorWithTypeCode(code(reason));
                let _: () =
                    msg_send![&event, setAttributeDescriptor: &*reason, forKeyword: code(*b"why?")];
            }
            let _: Option<Retained<NSAppleEventDescriptor>> = msg_send![
                &event,
                sendEventWithOptions: 1_usize,
                timeout: 5.0_f64,
                error: std::ptr::null_mut::<*mut NSError>(),
            ];
        }
    }

    define_class!(
        // SAFETY: `NSObject` can have subclasses, and this one has nothing to drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ColimailTestUser"]
        struct User;

        impl User {
            // SAFETY: this is what it is performed with.
            #[unsafe(method(quit:))]
            fn quit(&self, _: Option<&AnyObject>) {
                let asked = |times, what| {
                    assert_eq!(ASKED.load(Ordering::Relaxed), times, "{what}");
                };
                // What the item of the menu does.
                NSApplication::sharedApplication(self.mtm()).terminate(None);
                asked(1, "the menu");
                send_quit(None);
                asked(2, "the Dock");
                send_quit(Some(*b"quia"));
                asked(3, "quitting everything");
                let reason = std::env::var(CASE).unwrap();
                send_quit(Some(reason.as_bytes().try_into().unwrap()));
                // macOS ends it right after this. Otherwise time runs out.
            }
        }
    );

    pub fn run(case: String) -> ! {
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(30));
            eprintln!("nothing has ended it");
            exit(5);
        });
        let mut events = EventLoop::new();
        // No icon in the Dock.
        events.set_activation_policy(ActivationPolicy::Prohibited);
        let ask = || {
            ASKED.fetch_add(1, Ordering::Relaxed);
        };
        assert!(colimail_macos::ask_before_quitting(ask));
        assert!(!colimail_macos::ask_before_quitting(ask), "only once");
        let main = MainThreadMarker::new().unwrap();
        // SAFETY: `init` of `NSObject` takes nothing and returns the object.
        let user: Retained<User> = unsafe { msg_send![User::alloc(main), init] };
        events.run(move |event, _, flow| match event {
            Event::NewEvents(StartCause::Init) if case == ITSELF => *flow = ControlFlow::Exit,
            Event::NewEvents(StartCause::Init) => {
                *flow = ControlFlow::Wait;
                // Later, because nothing comes from the system while the event loop handles this.
                // SAFETY: the method exists and takes an object or nothing.
                unsafe {
                    let _: () = msg_send![
                        &user,
                        performSelectorOnMainThread: sel!(quit:),
                        withObject: None::<&AnyObject>,
                        waitUntilDone: false,
                    ];
                }
            }
            // Here, the application saves what is left.
            Event::LoopDestroyed => {
                println!("the end, asked {} times", ASKED.load(Ordering::Relaxed));
            }
            _ => {}
        })
    }
}
