//! Text in photos (`docs/ocr.md`): the engine, the work off the UI thread, and the screens.
//! What was read is held in memory only, for as long as the screen that asked is open.

mod actions;
pub(crate) mod dialog;
pub(crate) mod index;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod viewer;

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Context, Id};
use image::RgbaImage;
use zalor_ocr::{Cancel, Engine, Error, Info, Limits, Page};

use crate::i18n::t;

/// The system's engine: asked about once, off the UI thread.
#[derive(Clone)]
enum Slot {
    Asking,
    Known(Option<Arc<dyn Engine>>),
}

fn slot_id() -> Id {
    Id::unique("zalor-ocr-engine")
}

/// Sets the engine of this window instead of asking the system.
pub fn set_engine(ctx: &Context, engine: Option<Arc<dyn Engine>>) {
    ctx.data_mut(|d| d.insert_temp(slot_id(), Slot::Known(engine)));
}

/// The engine, once it is known that there is one. Nothing of this is shown before.
pub(crate) fn engine(ctx: &Context) -> Option<Arc<dyn Engine>> {
    match ctx.data(|d| d.get_temp::<Slot>(slot_id())) {
        Some(Slot::Known(engine)) => engine,
        Some(Slot::Asking) => None,
        None => {
            ctx.data_mut(|d| d.insert_temp(slot_id(), Slot::Asking));
            ask(ctx);
            None
        }
    }
}

/// Tests never ask the machine they run on.
#[cfg(any(test, target_arch = "wasm32"))]
fn ask(_ctx: &Context) {}

#[cfg(not(any(test, target_arch = "wasm32")))]
fn ask(ctx: &Context) {
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("zalor-ocr-find".into())
        .spawn(move || {
            set_engine(&ctx, zalor_ocr::detect());
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        log::warn!("cannot look for a text recognition engine: {e}");
    }
}

pub(crate) type Pages = Result<Arc<Vec<Page>>, Error>;

/// Pictures being read on a worker thread. Dropping it stops the work.
pub(crate) struct Job {
    rx: Receiver<Result<Vec<Page>, Error>>,
    cancel: Cancel,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// One picture at a time, however many screens ask.
static ONE: Mutex<()> = Mutex::new(());

impl Job {
    /// Reads the pictures `load` gives (decoding belongs in it, off the UI thread). `None`
    /// from it means they could not be decoded.
    pub(crate) fn start(
        ctx: &Context,
        engine: Arc<dyn Engine>,
        load: impl FnOnce() -> Option<Vec<RgbaImage>> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let ctx = ctx.clone();
        let work = move || {
            let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = tx.send(read(engine.as_ref(), load, &stop));
            ctx.request_repaint();
        };
        // The web has no engine, so this never runs there.
        #[cfg(target_arch = "wasm32")]
        work();
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new()
            .name("zalor-ocr".into())
            .spawn(work)
        {
            log::warn!("cannot read the text: {e}");
        }
        Self { rx, cancel }
    }

    /// The answer, once it is there.
    pub(crate) fn poll(&self, ctx: &Context) -> Option<Pages> {
        match self.rx.try_recv() {
            Ok(done) => Some(done.map(Arc::new)),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                None
            }
            Err(TryRecvError::Disconnected) => Some(Err(Error::Engine("stopped".into()))),
        }
    }
}

fn read(
    engine: &dyn Engine,
    load: impl FnOnce() -> Option<Vec<RgbaImage>>,
    cancel: &Cancel,
) -> Result<Vec<Page>, Error> {
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let pictures = load().ok_or(Error::BadPicture)?;
    let limits = Limits::default();
    pictures
        .iter()
        .map(|p| {
            zalor_ocr::recognise(engine, p, p.width(), p.height(), &limits, cancel).inspect_err(
                |e| {
                    if *e != Error::Cancelled {
                        log::warn!("cannot read the text of a picture: {e}");
                    }
                },
            )
        })
        .collect()
}

/// The text of several pictures, a blank line between them.
pub(crate) fn text_of(pages: &[Page]) -> String {
    pages
        .iter()
        .map(Page::text)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What to say for a run that did not end well.
pub(crate) fn failure(error: &Error) -> &'static str {
    match error {
        Error::TimedOut => t("ocr.timed_out"),
        _ => t("ocr.failed"),
    }
}

/// The note under results of an engine that loses Vietnamese marks.
pub(crate) fn marks_note(info: Info) -> Option<&'static str> {
    (!info.vietnamese).then(|| t("ocr.no_marks"))
}

/// Forgets everything read: behind the lock, or signed out.
pub(crate) fn clear(ctx: &Context) {
    viewer::stop(ctx);
    dialog::close(ctx);
    index::clear(ctx);
    crate::media::forget_full(ctx);
}
