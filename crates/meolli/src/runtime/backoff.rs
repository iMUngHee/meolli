//! Retry times that double from a second to a minute.

use std::time::{Duration, Instant};

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Backoff {
    wait: Duration,
    until: Option<Instant>,
}

impl Backoff {
    pub(super) fn ready(&self) -> bool {
        self.until.is_none_or(|until| until <= Instant::now())
    }

    pub(super) fn until(&self) -> Option<Instant> {
        self.until
    }

    pub(super) fn fail(&mut self) {
        self.fail_for(None);
    }

    /// Waits as long as the other side asked for, or doubles the last wait.
    pub(super) fn fail_for(&mut self, asked: Option<Duration>) {
        self.wait = (self.wait * 2).clamp(FIRST, LONGEST);
        self.until = Instant::now().checked_add(asked.unwrap_or(self.wait));
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}
