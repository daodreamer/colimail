//! Time limits without waiting for them. Short limits fail on a slow computer, so tests use those
//! of the application, and the clock moves on once the server has stopped answering.
//!
//! Only for tests that run on one thread, as with `#[tokio::test]`, and only if nothing else is
//! going on, such as work in a database: with the clock moved, that would look slow too.

use std::{future::Future, pin::pin, time::Duration};

use tokio::time;

/// Does `work`, which must end because of a time limit after the server has stopped answering.
/// `is_waiting` is that of the server.
pub async fn give_up<T>(is_waiting: impl Future<Output = ()>, work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    tokio::select! {
        biased;
        result = &mut work => return result,
        () = is_waiting => {}
    }
    // From here on, the clock jumps to the next limit whenever there is nothing left to do.
    time::pause();
    let result = work.await;
    time::resume();
    result
}

/// Lets time pass at once. Only what has waited for it goes on.
pub async fn pass_time(time: Duration) {
    time::pause();
    time::advance(time).await;
    time::resume();
}
