//! The sign-in that the user finishes in the browser. There is one at a time, and it can be given up
//! until its session is being saved.

use tokio::sync::watch;

use crate::{Error, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    Waiting,
    /// Too late to give it up.
    Saving,
    Cancelled,
}

struct State {
    /// Of the last sign-in.
    number: u64,
    step: Step,
}

pub(crate) struct Browser(watch::Sender<State>);

impl Default for Browser {
    fn default() -> Self {
        Self(watch::Sender::new(State {
            number: 0,
            step: Step::Idle,
        }))
    }
}

impl Browser {
    /// The sign-in ends when the result is dropped.
    pub fn start(&self) -> Result<Attempt<'_>> {
        let mut number = 0;
        let is_free = self.0.send_if_modified(|state| {
            let is_free = state.step == Step::Idle;
            if is_free {
                state.number += 1;
                state.step = Step::Waiting;
                number = state.number;
            }
            is_free
        });
        if !is_free {
            return Err(Error::AlreadyRunning);
        }
        Ok(Attempt {
            browser: self,
            number,
        })
    }

    /// Returns whether the session of a sign-in may be saved. If so, it cannot be given up anymore.
    pub fn may_save(&self, number: u64) -> bool {
        self.replace(number, Step::Saving)
    }

    /// Returns when the sign-in has ended, so that another one can start.
    pub async fn cancel(&self) {
        let number = self.0.borrow().number;
        self.replace(number, Step::Cancelled);
        let mut state = self.0.subscribe();
        let ended = state.wait_for(|state| state.number != number || state.step == Step::Idle);
        // Cannot fail, because the sender is here.
        let _ = ended.await;
    }

    fn replace(&self, number: u64, step: Step) -> bool {
        self.0.send_if_modified(|state| {
            let is_waiting = state.number == number && state.step == Step::Waiting;
            if is_waiting {
                state.step = step;
            }
            is_waiting
        })
    }
}

pub(crate) struct Attempt<'a> {
    browser: &'a Browser,
    pub number: u64,
}

impl Attempt<'_> {
    pub async fn cancelled(&self) {
        let mut state = self.browser.0.subscribe();
        let _ = state.wait_for(|state| state.step == Step::Cancelled).await;
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        let end = |state: &mut State| state.step = Step::Idle;
        self.browser.0.send_modify(end);
    }
}
