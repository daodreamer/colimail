//! The lines that are waiting to be written.

use std::{
    io,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// The maximum number of waiting lines. It is only reached if the disk is very slow.
const LONGEST: usize = 4096;

#[derive(Default)]
struct State {
    lines: Vec<String>,
    /// How many there were no room for, or could not be written.
    left_out: u64,
    /// How many were ever added and taken care of.
    added: u64,
    done: u64,
}

#[derive(Default)]
pub struct Queue {
    state: Mutex<State>,
    has_lines: Condvar,
    is_done: Condvar,
}

impl Queue {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never waits for the disk.
    pub fn add(&self, line: String) {
        let mut state = self.state();
        if state.lines.len() < LONGEST {
            state.lines.push(line);
            state.added += 1;
        } else {
            state.left_out += 1;
        }
        self.has_lines.notify_one();
    }

    /// Waits for lines and writes them. What cannot be written is counted, and the next line that
    /// can says how much is missing.
    pub fn write_next(&self, mut write: impl FnMut(&str) -> io::Result<()>) {
        let (lines, mut left_out) = {
            let mut state = self.state();
            while state.lines.is_empty() {
                state = self
                    .has_lines
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            (
                std::mem::take(&mut state.lines),
                std::mem::take(&mut state.left_out),
            )
        };
        for line in &lines {
            if left_out > 0 && write(&format!("({left_out} lines are missing here)\n")).is_ok() {
                left_out = 0;
            }
            if write(line).is_err() {
                left_out += 1;
            }
        }
        let mut state = self.state();
        state.left_out += left_out;
        state.done += lines.len() as u64;
        self.is_done.notify_all();
    }

    pub fn flush(&self, patience: Duration) -> bool {
        let state = self.state();
        let wanted = state.added;
        let waited = self
            .is_done
            .wait_timeout_while(state, patience, |state| state.done < wanted);
        !waited.unwrap_or_else(PoisonError::into_inner).1.timed_out()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, mpsc},
        thread,
    };

    use super::*;

    #[test]
    fn logging_does_not_wait_for_a_disk_that_hangs() {
        let queue = Arc::new(Queue::default());
        let (started, has_started) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        let (written, all) = mpsc::channel();
        let writer = Arc::clone(&queue);
        queue.add("first".to_owned());
        let thread = thread::spawn(move || {
            writer.write_next(|_| {
                started.send(()).unwrap();
                may_go_on.recv().unwrap();
                Ok(())
            });
            writer.write_next(|line| {
                written.send(line.to_owned()).unwrap();
                Ok(())
            });
        });
        has_started.recv().unwrap();
        // The disk hangs until this is over, so this would never end if it waited.
        for _ in 0..LONGEST + 5 {
            queue.add("later".to_owned());
        }
        assert!(!queue.flush(Duration::ZERO));
        go_on.send(()).unwrap();
        thread.join().unwrap();
        assert!(queue.flush(Duration::ZERO));
        let lines: Vec<_> = all.iter().collect();
        assert_eq!(lines[0], "(5 lines are missing here)\n");
        assert_eq!(lines.len(), LONGEST + 1);
    }

    #[test]
    fn a_full_disk_is_no_problem_and_is_mentioned_later() {
        let queue = Queue::default();
        for line in ["a", "b"] {
            queue.add(line.to_owned());
        }
        queue.write_next(|_| Err(io::ErrorKind::StorageFull.into()));
        assert!(queue.flush(Duration::ZERO));
        queue.add("c".to_owned());
        let mut lines = Vec::new();
        queue.write_next(|line| {
            lines.push(line.to_owned());
            Ok(())
        });
        assert_eq!(lines, ["(2 lines are missing here)\n", "c"]);
    }
}
