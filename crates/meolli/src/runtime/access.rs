//! The last verdict on whether the served channel is still private.
//!
//! Interactions rely on it, because they have no time for a check of their own. Sends check
//! the channel themselves.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    #[default]
    Unknown,
    Private,
    Refused,
}

#[derive(Debug, Default)]
struct State {
    verdict: Verdict,
    /// Counts the changes in Discord, so a check that began before one cannot settle it.
    change: u64,
}

#[derive(Debug, Default)]
pub(super) struct Access {
    state: Mutex<State>,
    settled: Condvar,
}

impl Access {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets the verdict after a change that may affect who can read the channel.
    pub(super) fn invalidate(&self) {
        let mut state = self.state();
        state.verdict = Verdict::Unknown;
        state.change += 1;
    }

    /// The change a check has to answer for, or None when a verdict stands.
    pub(super) fn unsettled(&self) -> Option<u64> {
        let state = self.state();
        (state.verdict == Verdict::Unknown).then_some(state.change)
    }

    pub(super) fn settle(&self, change: u64, private: bool) {
        let mut state = self.state();
        if state.change == change {
            state.verdict = if private {
                Verdict::Private
            } else {
                Verdict::Refused
            };
            self.settled.notify_all();
        }
    }

    /// Whether the channel is known to be private, waiting for a running check until `limit`.
    pub(super) fn private_within(&self, limit: Duration) -> bool {
        let (state, _) = self
            .settled
            .wait_timeout_while(self.state(), limit, |state| {
                state.verdict == Verdict::Unknown
            })
            .unwrap_or_else(PoisonError::into_inner);
        state.verdict == Verdict::Private
    }
}
