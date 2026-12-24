//! The browser's Back on the web (docs/web.md, "Back"). A page cannot cancel Back, so it keeps one
//! history entry for each level the app can go back: [`WebBack`] tells it how many levels there
//! are and takes its requests to pop one, which the app handles as the Android Back key.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use crate::app::{Back, Layer, UiApp};

/// Passes without input or a change before the app is read or popped: egui still counts a closed
/// modal as open in the pass after.
const SETTLED: u8 = 3;

/// The page's side of Back, given to [`launch_web`](crate::launch_web).
#[derive(Clone)]
pub struct WebBack(Rc<Shared>);

struct Shared {
    requests: Cell<u32>,
    ctx: OnceCell<egui::Context>,
    on_depth: Box<dyn Fn(u32)>,
}

impl WebBack {
    /// `on_depth` hears how many levels the app can go back, once at the start and then on each
    /// change. 0 means there is nothing left to pop.
    pub fn new(on_depth: impl Fn(u32) + 'static) -> Self {
        Self(Rc::new(Shared {
            requests: Cell::new(0),
            ctx: OnceCell::new(),
            on_depth: Box::new(on_depth),
        }))
    }

    /// Asks the app to go back one level. Does nothing when there is none.
    pub fn request(&self) {
        self.0.requests.set(self.0.requests.get().saturating_add(1));
        if let Some(ctx) = self.0.ctx.get() {
            ctx.request_repaint();
        }
    }
}

/// The app's side of a [`WebBack`].
pub(crate) struct Driver {
    back: WebBack,
    depth: u32,
    quiet: u8,
    reported: Option<u32>,
    /// What was open when Back was last answered by Escape.
    escaped: Option<Vec<Layer>>,
}

impl Driver {
    pub(crate) fn new(back: WebBack, ctx: &egui::Context) -> Self {
        // Set once: a `WebBack` serves one app.
        let _ = back.0.ctx.set(ctx.clone());
        Self {
            back,
            depth: 0,
            quiet: 0,
            reported: None,
            escaped: None,
        }
    }

    /// Run before each pass: pops one requested level, or reports a changed depth.
    pub(crate) fn before_pass(
        &mut self,
        app: &mut UiApp,
        ctx: &egui::Context,
        raw_input: &mut egui::RawInput,
    ) {
        let depth = app.back_depth(ctx);
        if depth != self.depth || !raw_input.events.is_empty() {
            self.depth = depth;
            self.quiet = 0;
        }
        if self.quiet < SETTLED {
            self.quiet += 1;
            ctx.request_repaint();
            return;
        }
        let requests = self.back.0.requests.get();
        if requests > 0 {
            // No report until every request is handled: the page has already moved past them.
            self.back.0.requests.set(requests - 1);
            self.quiet = 0;
            // The page is one entry short now: tell it the depth again even when it is the
            // same, as with one dialog over another, which count as one level.
            self.reported = None;
            let open = app.layers(ctx);
            self.escaped = None;
            if app.back(ctx) == Back::Escape {
                self.escaped = Some(open);
                raw_input
                    .events
                    .extend([true, false].map(crate::app::escape_key));
            }
            ctx.request_repaint();
        } else {
            // A dialog that Escape does not close (an incoming call, a session that expired):
            // adding its entry again would keep the user from ever leaving the page.
            if self
                .escaped
                .take()
                .is_some_and(|open| open == app.layers(ctx))
            {
                self.reported = Some(depth);
            }
            if self.reported != Some(depth) {
                self.reported = Some(depth);
                (self.back.0.on_depth)(depth);
            }
        }
    }
}
