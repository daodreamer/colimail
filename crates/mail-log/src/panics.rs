//! What is said about a panic. The usual report quotes values: the IMAP parser, for example, panics
//! with what the server sent.

use std::{
    io::{self, Write},
    panic::{self, PanicHookInfo},
    thread,
    time::Duration,
};

use tracing::Level;

use crate::{LOGGER, format, is_plain};

/// The process may be about to end, so the line has to be written before that.
const PATIENCE: Duration = Duration::from_millis(500);

/// From now on, panics are reported without values, on the standard error output and in the log if
/// there is one.
pub fn replace_panic_hook() {
    panic::set_hook(Box::new(|info| {
        let line = format::start(Level::ERROR, "panic") + &describe(info) + "\n";
        // Applications with windows have nowhere to write this to.
        let _ = io::stderr().write_all(line.as_bytes());
        if let Some(logger) = LOGGER.get() {
            logger.queue.add(line);
            if thread::current().name() != Some("log") {
                logger.flush(PATIENCE);
            }
        }
    }));
}

fn describe(info: &PanicHookInfo<'_>) -> String {
    let place = info.location().map_or_else(String::new, |location| {
        format!(" at {}:{}", place(location.file()), location.line())
    });
    // A message that contains values is a `String`.
    let message = match info.payload().downcast_ref::<&'static str>() {
        Some(message) => format!(": {message}"),
        None => String::new(),
    };
    let current = thread::current();
    let name = current.name().filter(|name| is_plain(name));
    let thread = name.unwrap_or("unnamed");
    format!("thread \"{thread}\" panicked{place}{message}")
}

/// Shortens the path of a source file, which can name a user of the computer that has built this.
fn place(file: &str) -> String {
    let file = file.replace('\\', "/");
    if let Some((_, rest)) = file.split_once("/registry/src/")
        && let Some((_, path)) = rest.split_once('/')
    {
        // The name and version of the crate, and the path in it.
        return path.to_owned();
    }
    if let Some((_, path)) = file.split_once("/library/") {
        return format!("library/{path}");
    }
    let is_absolute = file.starts_with('/') || file.contains(':');
    match file.rsplit_once('/') {
        Some((_, name)) if is_absolute => name.to_owned(),
        _ => file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_do_not_name_the_computer_that_built_this() {
        for (file, expected) in [
            (
                r"crates\mail-engine\src\sync.rs",
                "crates/mail-engine/src/sync.rs",
            ),
            (
                r"C:\Users\me\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\imap-proto-0.16.6\src\core.rs",
                "imap-proto-0.16.6/src/core.rs",
            ),
            (
                "/rustc/0123/library/core/src/str/mod.rs",
                "library/core/src/str/mod.rs",
            ),
            ("/home/me/.cargo/git/checkouts/x/src/lib.rs", "lib.rs"),
            (r"D:\me\x.rs", "x.rs"),
        ] {
            assert_eq!(place(file), expected);
        }
    }
}
