use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::SystemTime,
};

use crate::accounts::unix_seconds;

/// The time of day. Unlike timers, it goes on while the computer is asleep, and the user can change
/// it.
#[derive(Clone, Debug, Default)]
pub struct WallClock {
    /// How many seconds it is ahead of the system.
    offset: Arc<AtomicI64>,
}

impl WallClock {
    /// In Unix seconds.
    pub fn now(&self) -> i64 {
        unix_seconds(SystemTime::now()) + self.offset.load(Ordering::Relaxed)
    }

    /// Sets the clock forward, or back if negative, for tests.
    pub fn turn(&self, seconds: i64) {
        self.offset.fetch_add(seconds, Ordering::Relaxed);
    }
}
