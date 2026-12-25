// SPDX-License-Identifier: GPL-3.0-or-later

//! Work for a row on Home that must not hold up the window.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

/// The second press of a double click must not reach the row's next action,
/// also where the system's own interval isn't known.
pub(super) fn least() -> Duration {
    const LEAST: Duration = Duration::from_millis(700);
    super::confirmation_delay().map_or(LEAST, |it| it.max(LEAST))
}

/// Wakes the window even if the work breaks.
struct Wake<F: Fn()>(F);

impl<F: Fn()> Drop for Wake<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// One question at a time. Its thread can outlive the window, which never
/// waits for it.
pub(super) struct Question<T>(Option<Receiver<T>>);

impl<T> Default for Question<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> Question<T> {
    /// False while the last one is open. The answer takes at least this long.
    pub(super) fn ask(
        &mut self,
        least: Duration,
        wake: impl Fn() + Send + 'static,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> bool {
        if self.0.is_some() {
            return false;
        }
        let (answer, asked) = mpsc::channel();
        self.0 = Some(asked);
        // Without a thread, the answer is that nobody will answer.
        let _ = thread::Builder::new().spawn(move || {
            // Dropped last, after the answer or its sender.
            let _wake = Wake(wake);
            let answer = answer;
            let begun = Instant::now();
            let found = work();
            thread::sleep(least.saturating_sub(begun.elapsed()));
            let _ = answer.send(found);
        });
        true
    }

    /// The answer once, or `Some(None)` if there won't be one.
    pub(super) fn answer(&mut self) -> Option<Option<T>> {
        let answer = match self.0.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            answer => answer.ok(),
        };
        self.0 = None;
        Some(answer)
    }
}
