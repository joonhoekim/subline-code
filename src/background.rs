//! Read slow sources away from the input thread, and only what is on screen.
//! Replies carry contents, never selection, scroll offsets or focus.
use crate::App;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// The idle time after a reply. It doubles up to `most` while replies change
/// nothing and returns to `least` with the first that does.
#[derive(Clone, Copy)]
pub struct Pace {
    pub least: Duration,
    pub most: Duration,
}

impl Pace {
    pub const fn fixed(interval: Duration) -> Self {
        Self {
            least: interval,
            most: interval,
        }
    }

    fn after(self, idle: Duration, changed: bool) -> Duration {
        if changed {
            self.least
        } else {
            (idle * 2).clamp(self.least, self.most)
        }
    }
}

/// One kind of background read. The value is the request: a copy of what the
/// thread needs to know. Give it the identity of its target too, so that
/// `apply` can discard a reply that arrives after the user moved on.
pub trait Job: Send + Sized + 'static {
    type Reply: Send + 'static;
    const PACE: Pace;

    /// What to read for the current screen. None stops the reads.
    fn visible(app: &App) -> Option<Self>;

    /// An explicit request does not wait for the idle time to pass.
    fn urgent(_: &App) -> bool {
        false
    }

    /// Runs on the job's own thread.
    fn read(self) -> Self::Reply;

    /// Runs on the input thread. True redraws the window.
    fn apply(reply: Self::Reply, app: &mut App) -> bool;
}

/// Runs one kind of job on one thread with at most one request in flight. A
/// long read gets the same idle time as a short one.
pub struct Reader<J: Job> {
    send: mpsc::Sender<J>,
    replies: mpsc::Receiver<J::Reply>,
    next: Option<Instant>,
    idle: Duration,
}

/// Lets the event loop keep readers of different jobs in one list.
pub trait Source {
    fn tick(&mut self, app: &mut App) -> bool;
}

impl<J: Job> Reader<J> {
    pub fn start() -> Box<dyn Source> {
        let (send, requests) = mpsc::channel::<J>();
        let (publish, replies) = mpsc::channel();
        thread::spawn(move || {
            for job in requests {
                if publish.send(job.read()).is_err() {
                    break;
                }
            }
        });
        Box::new(Self {
            send,
            replies,
            next: Some(Instant::now()),
            idle: J::PACE.least,
        })
    }
}

impl<J: Job> Source for Reader<J> {
    fn tick(&mut self, app: &mut App) -> bool {
        let now = Instant::now();
        if let Ok(reply) = self.replies.try_recv() {
            let changed = J::apply(reply, app);
            self.idle = J::PACE.after(self.idle, changed);
            self.next = Some(now + self.idle);
            return changed;
        }
        if self.next.is_some_and(|t| now >= t || J::urgent(app))
            && let Some(job) = J::visible(app)
        {
            let _ = self.send.send(job);
            self.next = None;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo(usize);

    impl Job for Echo {
        type Reply = usize;
        const PACE: Pace = Pace::fixed(Duration::from_secs(3600));

        fn visible(app: &App) -> Option<Self> {
            app.wide.then_some(Self(app.widths.len()))
        }
        fn urgent(app: &App) -> bool {
            app.focus_right
        }
        fn read(self) -> usize {
            self.0
        }
        fn apply(reply: usize, app: &mut App) -> bool {
            app.widths[0] = Some(app.widths[0].unwrap_or(0) + reply as u16);
            true
        }
    }

    #[test]
    fn a_reader_waits_for_something_visible_and_one_reply_at_a_time() {
        let mut app = App::new(vec![]).unwrap();
        let mut reader = Reader::<Echo>::start();
        let mut settle = |app: &mut App| {
            let end = Instant::now() + Duration::from_secs(5);
            while !reader.tick(app) {
                assert!(Instant::now() < end);
                thread::yield_now();
            }
            for _ in 0..50 {
                assert!(!reader.tick(app), "waits for the idle time");
            }
        };
        app.wide = true;
        settle(&mut app);
        assert_eq!(app.widths[0], Some(2));
        app.focus_right = true;
        let mut hidden = Reader::<Echo>::start();
        app.wide = false;
        for _ in 0..50 {
            assert!(!hidden.tick(&mut app));
        }
        assert_eq!(app.widths[0], Some(2));
    }

    #[test]
    fn idle_time_grows_only_while_nothing_changes() {
        let pace = Pace {
            least: Duration::from_secs(2),
            most: Duration::from_secs(10),
        };
        let mut idle = pace.least;
        for expected in [4, 8, 10, 10] {
            idle = pace.after(idle, false);
            assert_eq!(idle.as_secs(), expected);
        }
        assert_eq!(pace.after(idle, true), pace.least);
        let fixed = Pace::fixed(pace.most);
        assert_eq!(fixed.after(fixed.least, false), pace.most);
    }
}
