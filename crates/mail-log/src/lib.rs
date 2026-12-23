//! The log files of the application (DESIGN.md section 7). Users send them to others, so they must
//! not contain anything private. Several things take care of that:
//!
//! - Only what the crates of this repository log is written. Libraries like to quote what they work
//!   with.
//! - The errors of these crates describe themselves without quoting anything.
//! - Texts with characters that such descriptions do not need, as in addresses, paths and most
//!   names, are left out in case that something was overlooked.
//! - The messages of panics are only written if they are fixed.
//!
//! Logging never waits for the disk: lines go into a queue in memory, and a thread writes them.

mod export;
mod files;
mod format;
mod panics;
mod queue;

pub use export::{export, export_name};
pub use format::is_plain;
pub use panics::replace_panic_hook;

use std::{io, path::Path, sync::Arc, sync::OnceLock, thread, time::Duration};

use tracing_subscriber::{Registry, layer::SubscriberExt};

use crate::{files::Files, format::Lines, queue::Queue};

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Writes log files into a directory until the process ends.
#[derive(Clone)]
pub struct Logger {
    queue: Arc<Queue>,
}

impl Logger {
    /// Creates the directory if needed. Only one process may use it at a time.
    pub fn start(directory: &Path) -> io::Result<Self> {
        let mut files = Files::open(directory, files::Limits::default())?;
        let queue = Arc::new(Queue::default());
        let lines = Arc::clone(&queue);
        thread::Builder::new()
            .name("log".to_owned())
            .spawn(move || {
                loop {
                    lines.write_next(|line| files.write(line));
                }
            })?;
        Ok(Self { queue })
    }

    /// Lets this logger write everything that the process logs from now on, including panics if
    /// [`replace_panic_hook`] was called. Only the first one gets that.
    pub fn install(&self) {
        if LOGGER.set(self.clone()).is_ok() {
            let lines = Lines(Arc::clone(&self.queue));
            // Fails if the process logs somewhere else already, as some tests do.
            let _ = tracing::subscriber::set_global_default(Registry::default().with(lines));
        }
    }

    /// Waits until everything that was logged before is written, but not longer than `patience`.
    /// Returns whether it is.
    pub fn flush(&self, patience: Duration) -> bool {
        self.queue.flush(patience)
    }
}

/// Like [`Logger::flush`] for the one that is installed.
pub fn flush(patience: Duration) -> bool {
    LOGGER.get().is_none_or(|logger| logger.flush(patience))
}
