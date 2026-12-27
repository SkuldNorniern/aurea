//! Loading a part, on the thread of a loader of its own or on that of the stream.

use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::{self, Thread};
use std::time::Instant;

use super::line::Timed;
use super::{Loader, Request};
use crate::Error;
use crate::stream::WeakSource;

/// How long it waits after the first time that something does not load.
pub(super) const REST: Duration = Duration::from_millis(500);
/// How often it looks whether what it waits for is still wanted.
pub(super) const LOOK: Duration = Duration::from_millis(250);

/// Takes the bytes of a part as they come, in [`Loader::load_into`].
#[derive(Clone, Debug)]
pub struct Body {
    to: Sender<News>,
    /// Gone when nobody waits for the part any more.
    job: Weak<()>,
    /// The thread that takes the news.
    reader: Thread,
    begun: Instant,
}

impl Body {
    /// Adds the next bytes. They can play before the others are there.
    ///
    /// # Errors
    ///
    /// [`Error::NotLoaded`] when nobody needs the part any more, as after a jump. Then the rest
    /// need not be loaded.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.take(bytes.to_vec())
    }

    pub(super) fn take(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        self.tell(News::Bytes(bytes, self.begun.elapsed()))
    }

    fn tell(&self, news: News) -> Result<(), Error> {
        if self.job.strong_count() == 0 {
            return Err(Error::NotLoaded);
        }
        self.to.send(news).map_err(|_| Error::NotLoaded)?;
        self.reader.unpark();
        Ok(())
    }
}

/// What happened to a part.
#[derive(Debug)]
pub(super) enum News {
    /// The next bytes, and how long after the start of loading they came.
    Bytes(Vec<u8>, Duration),
    /// It is loaded from the start again.
    Again,
    /// All of it is there, after this time.
    Done(Duration),
    Failed(Error),
}

/// A part that loads.
#[derive(Debug)]
pub(super) struct Job {
    pub(super) next: Timed,
    /// What plays without a hole when it is there.
    pub(super) span: Range<Duration>,
    /// What comes before its packets, when that was loaded for it, and whether the buffer does not
    /// have that yet.
    pub(super) start: Option<Vec<u8>>,
    pub(super) is_new: bool,
    /// The bytes that did not go to the buffer.
    pub(super) kept: Vec<u8>,
    /// Whether the buffer has the first of them.
    pub(super) is_open: bool,
    /// Whether what follows makes no sense.
    pub(super) is_damaged: bool,
    /// How long after the start of loading the server has all of it.
    pub(super) made_after: Duration,
    /// How long it took, once all of it came.
    pub(super) took: Option<Duration>,
    /// How many bytes came until when.
    pub(super) marks: Vec<(usize, Duration)>,
    news: Receiver<News>,
    _alive: Arc<()>,
}

impl Job {
    /// Loads `next`, asking so many times when it fails.
    pub(super) fn new(
        next: Timed,
        span: Range<Duration>,
        source: WeakSource,
        tries: u32,
    ) -> (Self, Order) {
        let (to, news) = channel();
        let alive = Arc::new(());
        let order = Order {
            request: Request {
                url: next.part.place.url.clone(),
                range: next.part.place.range.clone(),
            },
            tries,
            source,
            body: Body {
                to,
                job: Arc::downgrade(&alive),
                reader: thread::current(),
                begun: Instant::now(),
            },
        };
        let job = Self {
            next,
            span,
            start: None,
            is_new: false,
            kept: Vec::new(),
            is_open: false,
            is_damaged: false,
            made_after: Duration::ZERO,
            took: None,
            marks: Vec::new(),
            news,
            _alive: alive,
        };
        (job, order)
    }

    /// What happened since the last call. Nothing after all of it came.
    pub(super) fn hear(&self) -> Option<News> {
        if self.took.is_some() {
            return None;
        }
        match self.news.try_recv() {
            Ok(news) => Some(news),
            Err(TryRecvError::Empty) => None,
            // its loader panicked
            Err(TryRecvError::Disconnected) => Some(News::Failed(Error::NotLoaded)),
        }
    }

    pub(super) fn count(&mut self, bytes: usize, at: Duration) {
        let all = self.len() + bytes;
        self.marks.push((all, at));
    }

    /// How many bytes came.
    pub(super) fn len(&self) -> usize {
        self.marks.last().map_or(0, |(all, _)| *all)
    }

    /// How fast the first bytes came, in bytes and the time they took: those that the server had
    /// for sure when it was asked, of a part that took `took` and is made as it loads.
    pub(super) fn burst(&self) -> Option<(usize, Duration)> {
        let made = self
            .next
            .part
            .duration
            .saturating_sub(self.made_after)
            .as_secs_f64();
        let share = made / self.next.part.duration.as_secs_f64().max(1e-3);
        let sure = self.len() as f64 * share / 2.0;
        self.marks
            .iter()
            .copied()
            .find(|(all, _)| *all as f64 >= sure)
    }
}

/// What a loader is to do.
pub(super) struct Order {
    request: Request,
    tries: u32,
    source: WeakSource,
    body: Body,
}

impl Order {
    /// Loads it, again after a while when it fails, and tells its job.
    pub(super) fn run(mut self, loader: &mut dyn Loader) {
        for tried in 0..self.tries.max(1) {
            if tried > 0 && (self.body.tell(News::Again).is_err() || !self.rest(tried)) {
                return;
            }
            self.body.begun = Instant::now();
            // a job that is gone hears nothing
            let done = match loader.load_into(&self.request, &mut self.body) {
                Ok(()) => News::Done(self.body.begun.elapsed()),
                Err(error) if tried + 1 >= self.tries => News::Failed(error),
                Err(_) => continue,
            };
            self.body.tell(done).ok();
            return;
        }
    }

    /// Waits before it is tried again. `false` when nobody wants it any more.
    fn rest(&self, tried: u32) -> bool {
        let is_wanted = || self.body.job.strong_count() > 0 && self.source.upgrade().is_some();
        let end = Instant::now() + REST * (1 << (tried - 1));
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if !is_wanted() {
                return false;
            }
            thread::park_timeout(left.min(LOOK));
        }
        is_wanted()
    }
}

/// A loader on a thread of its own, which ends when this is dropped.
pub(super) struct Worker(Sender<Order>);

impl Worker {
    /// `None` when there is no thread for it.
    pub(super) fn new(mut loader: Box<dyn Loader>) -> Option<Self> {
        let (to, orders) = channel::<Order>();
        let thread = thread::Builder::new().name("aurea-stream-part".into());
        let run = move || {
            for order in orders {
                order.run(&mut *loader);
            }
        };
        thread.spawn(run).ok().map(|_| Self(to))
    }

    pub(super) fn run(&self, order: Order) {
        // without the thread, the job fails
        self.0.send(order).ok();
    }
}
