//! A print job: pages go to one worker thread that owns the printer.

use super::Native;
use super::Settings;
use super::fit::{Rect, fit};
use crate::render::{CpuRasterizer, DrawingContext, Image, Size};
use crate::{AureaError, AureaResult};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{Builder, JoinHandle};

enum Message {
    Page(Image),
    Finish,
}

/// Pages that wait for the printer before [`Job::page`] waits too: one at 300 dpi is about 35 MB.
const WAITING: usize = 2;

type Failure = Arc<Mutex<Option<AureaError>>>;

/// One document on its way to a printer. [`Job::start`] opens it, [`Job::page`] adds a page,
/// [`Job::finish`] sends it and [`Job::cancel`] drops it. Dropping a job cancels it.
///
/// A worker thread does all the printing, and a page that fails to print shows up on the next
/// [`Job::page`] or on [`Job::finish`]. With two pages waiting for the printer, [`Job::page`]
/// waits as well, so send a long document from a thread of your own: the UI thread would stall.
///
/// Pages print as sent, whatever [`Settings::page_range`] says: the app draws the pages that
/// [`Settings::pages`] asks for and sends only those. Each page is drawn as large as the printable
/// area allows with its own proportions, centred, so a page drawn at [`Settings::page_pixels`]
/// fills the paper as far as the printer can print.
///
/// ```rust,no_run
/// use aurea::print::{Job, Settings};
/// use aurea::render::Image;
///
/// # fn main() -> aurea::AureaResult<()> {
/// let settings = Settings::for_printer("Office laser")?;
/// let size = settings.page_pixels();
/// let mut job = Job::start(&settings, "Report")?;
/// job.page(&Image::new((size.width, size.height), vec![255; size.width as usize * size.height as usize * 4]))?;
/// job.finish()?;
/// # Ok(())
/// # }
/// ```
///
/// To draw a page with the drawing calls instead of building pixels, use [`Job::page_with`]:
///
/// ```rust,no_run
/// use aurea::print::{Job, Settings};
/// use aurea::render::Paint;
/// use aurea::{Color, Rect};
///
/// # fn main() -> aurea::AureaResult<()> {
/// let settings = Settings::for_printer("Office laser")?;
/// let mut job = Job::start(&settings, "Report")?;
/// job.page_with(settings.page_pixels(), |ctx| {
///     ctx.draw_rect(Rect::new(100.0, 100.0, 400.0, 40.0), &Paint::new().color(Color::rgb(0, 0, 0)))
/// })?;
/// job.finish()?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Job {
    // `None` once the document is finished or dropped, which ends the worker
    send: Option<SyncSender<Message>>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<AureaResult<()>>>,
    failure: Failure,
    dpi: u32,
}

impl Job {
    /// Opens a document called `title` on the printer in `settings`. The printer is reached
    /// before this returns, so a missing printer fails here.
    pub fn start(settings: &Settings, title: &str) -> AureaResult<Self> {
        let (send, receive) = sync_channel(WAITING);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let (ready_send, ready) = channel();
        let failure: Failure = Arc::default();
        let settings_copy = settings.clone();
        let title = title.to_string();
        let seen = Arc::clone(&failure);
        let worker = Builder::new()
            .name("aurea-print".into())
            .spawn(move || {
                let (mut native, area) = match Native::start(&settings_copy, &title) {
                    Ok(started) => started,
                    Err(error) => {
                        let _ = ready_send.send(Err(error.clone()));
                        return Err(error);
                    }
                };
                let _ = ready_send.send(Ok(()));
                let mut error = None;
                // a dropped sender without a finish is a dropped document
                let cancel = loop {
                    match receive.recv() {
                        Ok(_) if stop.load(Ordering::Acquire) => break true,
                        Ok(Message::Page(image)) if error.is_none() => {
                            if let Err(e) = draw(&mut native, &image, area) {
                                *seen.lock().unwrap_or_else(PoisonError::into_inner) =
                                    Some(e.clone());
                                error = Some(e);
                            }
                        }
                        Ok(Message::Page(_)) => {}
                        Ok(Message::Finish) => break false,
                        Err(_) => break true,
                    }
                };
                let ended = native.end(cancel || error.is_some());
                error.map_or(ended, Err)
            })
            .map_err(|_| worker_lost())?;
        match ready.recv() {
            Ok(Ok(())) => Ok(Self {
                send: Some(send),
                cancelled,
                worker: Some(worker),
                failure,
                dpi: settings.dpi,
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => Err(worker_lost()),
        }
    }

    /// The dots per inch the job prints at.
    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    /// Adds a page that `draw` paints, `size` device pixels wide and high: the context draws in
    /// those pixels, over a white page. Take the size from [`Settings::page_pixels`].
    pub fn page_with(
        &mut self,
        size: Size<u32>,
        draw: impl FnOnce(&mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<()> {
        let pixels = CpuRasterizer::offscreen((size.width, size.height), 1.0, draw)?;
        self.page(&Image::new((pixels.width, pixels.height), pixels.rgba))
    }

    /// Adds a page: straight-alpha RGBA, laid over white paper. It is queued for the
    /// worker, and this waits while two pages are queued already. Fails when an earlier page did.
    pub fn page(&mut self, image: &Image) -> AureaResult<()> {
        if let Some(error) = self
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(error);
        }
        let send = self.send.as_ref().ok_or_else(worker_lost)?;
        send.send(Message::Page(image.clone()))
            .map_err(|_| worker_lost())
    }

    /// Sends the document to the printer and waits for the worker to hand it over. The printer
    /// may still be printing when this returns.
    pub fn finish(mut self) -> AureaResult<()> {
        if let Some(send) = self.send.take() {
            let _ = send.send(Message::Finish);
        }
        self.join()
    }

    /// Throws the document away.
    pub fn cancel(mut self) {
        self.stop();
        let _ = self.join();
    }

    /// Has the worker drop the document after the page it is on, without waiting for it.
    fn stop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.send = None;
    }

    fn join(&mut self) -> AureaResult<()> {
        match self.worker.take() {
            Some(worker) => worker.join().unwrap_or_else(|_| Err(worker_lost())),
            None => Ok(()),
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.stop();
        }
    }
}

fn worker_lost() -> AureaError {
    AureaError::PrintFailed {
        stage: "worker",
        code: 0,
    }
}

fn draw(native: &mut Native, image: &Image, area: Rect) -> AureaResult<()> {
    native.page(image, fit(image.width, image.height, area))
}
