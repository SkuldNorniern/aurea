//! A print job: pages go to one worker thread that owns the printer.

use super::Native;
use super::Settings;
use super::fit::{Rect, fit};
use crate::render::{CpuRasterizer, DrawingContext, Image, Size};
use crate::{AureaError, AureaResult};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{Builder, JoinHandle};

enum Message {
    Page(Image),
    Finish,
    Cancel,
}

type Failure = Arc<Mutex<Option<AureaError>>>;

/// One document on its way to a printer. [`Job::start`] opens it, [`Job::page`] adds a page,
/// [`Job::finish`] sends it and [`Job::cancel`] drops it. Dropping a job cancels it.
///
/// A worker thread does all the printing, so none of these calls wait on the printer, and a page
/// that fails to print shows up on the next [`Job::page`] or on [`Job::finish`].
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
/// job.page(&Image::new(size.width, size.height, vec![255; size.width as usize * size.height as usize * 4]))?;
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
    send: Sender<Message>,
    worker: Option<JoinHandle<AureaResult<()>>>,
    failure: Failure,
    dpi: u32,
}

impl Job {
    /// Opens a document called `title` on the printer in `settings`. The printer is reached
    /// before this returns, so a missing printer fails here.
    pub fn start(settings: &Settings, title: &str) -> AureaResult<Self> {
        let (send, receive) = channel();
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
                let mut cancel = false;
                loop {
                    match receive.recv() {
                        Ok(Message::Page(image)) if error.is_none() => {
                            if let Err(e) = draw(&mut native, &image, area) {
                                *seen.lock().unwrap_or_else(PoisonError::into_inner) =
                                    Some(e.clone());
                                error = Some(e);
                            }
                        }
                        Ok(Message::Page(_)) => {}
                        Ok(Message::Finish) => break,
                        Ok(Message::Cancel) | Err(_) => {
                            cancel = true;
                            break;
                        }
                    }
                }
                let ended = native.end(cancel || error.is_some());
                error.map_or(ended, Err)
            })
            .map_err(|_| worker_lost())?;
        match ready.recv() {
            Ok(Ok(())) => Ok(Self {
                send,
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
        let pixels = CpuRasterizer::draw_offscreen(size.width, size.height, 1.0, draw)?;
        self.page(&Image::new(pixels.width, pixels.height, pixels.rgba))
    }

    /// Adds a page: straight-alpha RGBA, laid over white paper. It is queued and sent on to the
    /// worker, so this does not wait for the printer. Fails when an earlier page already did.
    pub fn page(&mut self, image: &Image) -> AureaResult<()> {
        if let Some(error) = self
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(error);
        }
        self.send
            .send(Message::Page(image.clone()))
            .map_err(|_| worker_lost())
    }

    /// Sends the document to the printer and waits for the worker to hand it over. The printer
    /// may still be printing when this returns.
    pub fn finish(mut self) -> AureaResult<()> {
        let _ = self.send.send(Message::Finish);
        self.join()
    }

    /// Throws the document away.
    pub fn cancel(mut self) {
        let _ = self.send.send(Message::Cancel);
        let _ = self.join();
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
            let _ = self.send.send(Message::Cancel);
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
