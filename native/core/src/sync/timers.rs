//! Things to do later. They're all done on one thread, so should be quick.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// One thing to be done: when, and a number no other has.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Timer(Instant, u64);

/// Told which it is, as one that's just been cancelled may be about to run all the same.
type Job = Box<dyn FnOnce(Timer) + Send>;

/// Nothing more is done once this is dropped.
pub struct Timers(Arc<Shared>);

#[derive(Default)]
struct Shared {
    jobs: Mutex<Jobs>,
    changed: Condvar,
}

#[derive(Default)]
struct Jobs {
    waiting: BTreeMap<Timer, Job>,
    next: u64,
    ended: bool,
}

impl Shared {
    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self) {
        let mut jobs = self.jobs();
        while !jobs.ended {
            let wait = match jobs.waiting.first_key_value() {
                None => Duration::MAX,
                Some((due, _)) => due.0.saturating_duration_since(Instant::now()),
            };
            if wait.is_zero() {
                if let Some((timer, job)) = jobs.waiting.pop_first() {
                    drop(jobs);
                    job(timer);
                    jobs = self.jobs();
                }
            } else if wait == Duration::MAX {
                let woken = self.changed.wait(jobs);
                jobs = woken.unwrap_or_else(PoisonError::into_inner);
            } else {
                let woken = self.changed.wait_timeout(jobs, wait);
                jobs = woken.unwrap_or_else(PoisonError::into_inner).0;
            }
        }
        jobs.waiting.clear();
    }
}

impl Default for Timers {
    fn default() -> Self {
        let shared = Arc::<Shared>::default();
        let running = shared.clone();
        thread::spawn(move || running.run());
        Self(shared)
    }
}

impl Timers {
    pub fn after(&self, wait: Duration, job: impl FnOnce(Timer) + Send + 'static) -> Timer {
        let mut jobs = self.0.jobs();
        jobs.next += 1;
        let timer = Timer(Instant::now() + wait, jobs.next);
        jobs.waiting.insert(timer, Box::new(job));
        self.0.changed.notify_one();
        timer
    }

    pub fn cancel(&self, timer: Timer) {
        let job = self.0.jobs().waiting.remove(&timer);
        // What it holds can have a `Drop` that comes back here.
        drop(job);
    }
}

impl Drop for Timers {
    fn drop(&mut self) {
        self.0.jobs().ended = true;
        self.0.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn in_order_unless_cancelled() {
        let timers = Timers::default();
        let (say, said) = mpsc::channel();
        let after = |ms, word: &'static str| {
            let say = say.clone();
            timers.after(Duration::from_millis(ms), move |_| say.send(word).unwrap())
        };
        after(60, "third");
        after(20, "first");
        let never = after(30, "never");
        after(40, "second");
        timers.cancel(never);
        let heard: Vec<_> = (0..3)
            .map(|_| said.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        assert_eq!(heard, ["first", "second", "third"]);
        after(20, "never");
        drop(timers);
        assert!(said.recv_timeout(Duration::from_millis(60)).is_err());
    }
}
