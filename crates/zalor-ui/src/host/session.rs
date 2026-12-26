//! One surface between its frames: the egui context, the chat, and the keyboard and screen
//! reader bridges. It takes the platform's input as plain values and answers through a
//! [`SurfaceSink`]. No platform code here, so it is tested on the desktop.

use std::time::Instant;

use egui::{Context, Event, FullOutput, TouchPhase};
use zalor_model::ConvId;

use super::{Blocked, HostPrefs, Shown, SurfaceCore};
use crate::model::SharedModel;
use crate::platform::a11y_bridge::{self, Ask};
use crate::platform::ime_bridge::{self, FromJava, Snapshot, ToJava};

/// What happens to a surface, as its view reports it. Positions and sizes are in pixels.
#[derive(Debug)]
pub enum SurfaceInput {
    /// A finger: `action` 0 down, 1 move, 2 up, 3 cancel.
    Touch {
        action: i32,
        finger: i32,
        x: f32,
        y: f32,
    },
    /// The keyboard's editor changed (UTF-16 offsets), for the field of `epoch`.
    ImeState {
        epoch: i32,
        text: String,
        start: i32,
        end: i32,
    },
    /// The keyboard pressed Enter (0), Backspace (1) or Delete (anything else).
    ImeKey { epoch: i32, key: i32 },
    /// A screen reader came or went.
    Reader(bool),
    /// The screen reader asks something of a view (`InputLayer.java`'s codes).
    ReaderAsks { id: i32, ask: i32, text: String },
    /// The surface's window has the user's attention, or lost it.
    Focus(bool),
    /// The window it is in is not an activity: it cannot ask for the microphone.
    MicElsewhere,
    /// Another app took the sound (audio focus).
    Silence,
    /// Android's Back, while [`SurfaceSink::backable`] says there is something to close.
    Back,
}

/// What the keyboard's editor is to do.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyboardCommand {
    /// A field is being typed in. `kind` is `ImeView.java`'s.
    Start {
        epoch: i32,
        text: String,
        start: i32,
        end: i32,
        password: bool,
        kind: i32,
    },
    Select {
        epoch: i32,
        start: i32,
        end: i32,
    },
    /// The field was tapped again: bring the keyboard back.
    Show,
    Stop,
}

/// What a surface tells its view. Called on the render thread.
pub trait SurfaceSink: Send {
    fn keyboard(&mut self, command: KeyboardCommand);
    /// The views a screen reader explores: ten numbers and three words for each.
    fn reader_tree(&mut self, numbers: &[i32], words: &[&str], focus: i32);
    fn announce(&mut self, words: &[String]);
    /// The chat is on the screen for the first time.
    fn shown(&mut self);
    /// The surface is to be closed: [`Blocked::closes`].
    fn close(&mut self, why: Blocked);
    /// It cannot be drawn: show something else instead.
    fn failed(&mut self);
    /// Something asked here is done by the app's own window: open it.
    fn open_app(&mut self);
    /// Whether Back now has something to close inside the surface.
    fn backable(&mut self, can: bool);
    /// A voice message or video started or stopped playing here: audio focus follows it.
    fn sounding(&mut self, on: bool);
    /// What the window is to be called; empty for the app's own name.
    fn titled(&mut self, name: &str);
}

/// The surface's size, and how many pixels make a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    pub density: f32,
    /// The screen the surface is on, in pixels; (0, 0) where not known.
    pub screen: (u32, u32),
}

#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub(crate) struct Session {
    core: SurfaceCore,
    ctx: Context,
    ime: ime_bridge::Bridge,
    a11y: a11y_bridge::Bridge,
    events: Vec<Event>,
    asks: Vec<(i32, Ask, String)>,
    reading: bool,
    focused: bool,
    /// What [`SurfaceSink::backable`] was last told.
    backable: bool,
    /// What [`SurfaceSink::sounding`] was last told.
    sounding: bool,
    /// What [`SurfaceSink::titled`] was last told.
    title: String,
    /// The finger that is also the pointer, and how many are down.
    primary: Option<i32>,
    fingers: u32,
    started: Instant,
    drew_chat: bool,
    told_shown: bool,
    told_close: bool,
}

impl Session {
    pub(crate) fn new(
        model: SharedModel,
        conv: ConvId,
        account: Option<String>,
        prefs: HostPrefs,
    ) -> Self {
        let ctx = Context::default();
        ctx.add_plugin(crate::platform::typing::TypingOrder::default());
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        Self {
            core: SurfaceCore::new(model, conv, account, prefs),
            ctx,
            ime: ime_bridge::Bridge::default(),
            a11y: a11y_bridge::Bridge::default(),
            events: Vec::new(),
            asks: Vec::new(),
            reading: false,
            focused: false,
            backable: false,
            sounding: false,
            title: String::new(),
            primary: None,
            fingers: 0,
            started: Instant::now(),
            drew_chat: false,
            told_shown: false,
            told_close: false,
        }
    }

    pub(crate) fn ctx(&self) -> &Context {
        &self.ctx
    }

    /// A chat window of the app, not a bubble ([`SurfaceCore::set_window`]).
    pub(crate) fn set_window(&mut self) {
        self.core.set_window();
    }

    pub(crate) fn input(&mut self, input: SurfaceInput) {
        match input {
            SurfaceInput::Touch {
                action,
                finger,
                x,
                y,
            } => self.touch(action, finger, x, y),
            SurfaceInput::ImeState {
                epoch,
                text,
                start,
                end,
            } => self.ime.receive(FromJava::State {
                epoch: epoch.cast_unsigned(),
                state: Snapshot::from_utf16(text, start, end),
            }),
            SurfaceInput::ImeKey { epoch, key } => self.ime.receive(FromJava::Key {
                epoch: epoch.cast_unsigned(),
                key: match key {
                    0 => egui::Key::Enter,
                    1 => egui::Key::Backspace,
                    _ => egui::Key::Delete,
                },
            }),
            SurfaceInput::Reader(on) => {
                self.reading = on;
                if on {
                    self.ctx.enable_accesskit();
                } else {
                    self.ctx.disable_accesskit();
                }
                self.a11y.forget();
            }
            SurfaceInput::ReaderAsks { id, ask, text } => {
                if let Some(ask) = Ask::from_code(ask) {
                    self.asks.push((id, ask, text));
                }
            }
            SurfaceInput::Focus(focused) => self.focused = focused,
            SurfaceInput::MicElsewhere => self.core.set_mic_elsewhere(),
            SurfaceInput::Silence => self.core.silence(),
            SurfaceInput::Back => {
                if self.core.back(&self.ctx) {
                    for pressed in [true, false] {
                        self.events.push(crate::app::escape_key(pressed));
                    }
                }
            }
        }
    }

    /// As `egui-winit` turns a touch into events: the first finger is also the pointer.
    fn touch(&mut self, action: i32, finger: i32, x: f32, y: f32) {
        let ppp = self.ctx.pixels_per_point();
        let pos = egui::pos2(x / ppp, y / ppp);
        let phase = match action {
            0 => TouchPhase::Start,
            1 => TouchPhase::Move,
            2 => TouchPhase::End,
            _ => TouchPhase::Cancel,
        };
        self.events.push(Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(u64::from(finger.unsigned_abs())),
            phase,
            pos,
            force: None,
        });
        if action == 0 {
            if self.fingers == 0 {
                self.primary = Some(finger);
            }
            self.fingers += 1;
        }
        let first = self.primary == Some(finger);
        if action >= 2 {
            self.fingers = self.fingers.saturating_sub(1);
            if first {
                self.primary = None;
            }
        }
        if !first {
            return;
        }
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        match action {
            0 => self.events.extend([Event::PointerMoved(pos), button(true)]),
            1 => self.events.push(Event::PointerMoved(pos)),
            2 => self.events.extend([button(false), Event::PointerGone]),
            _ => self.events.push(Event::PointerGone),
        }
    }

    /// The last frame reached the screen.
    pub(crate) fn presented(&mut self, sink: &mut dyn SurfaceSink) {
        if self.drew_chat && !std::mem::replace(&mut self.told_shown, true) {
            sink.shown();
        }
    }

    /// Whether the surface must close, also while nothing draws it.
    pub(crate) fn check(&mut self, sink: &mut dyn SurfaceSink) {
        if let Some(why) = self.core.blocked().filter(|why| why.closes()) {
            self.close(why, sink);
        }
    }

    fn close(&mut self, why: Blocked, sink: &mut dyn SurfaceSink) {
        if !std::mem::replace(&mut self.told_close, true) {
            log::info!("surface: to be closed: {why:?}");
            sink.close(why);
        }
    }

    /// The view left the screen; the session stays for when it is back.
    pub(crate) fn out_of_sight(&mut self) {
        self.core.out_of_sight();
        self.sounding = false;
        // The view empties its editor as it goes.
        self.ime.forget();
        self.events.clear();
        self.fingers = 0;
        self.primary = None;
    }

    /// One frame of `geometry`. What is to be painted is in the answer; the keyboard and the
    /// screen reader are told through `sink`.
    pub(crate) fn frame(
        &mut self,
        geometry: Geometry,
        max_texture: usize,
        sink: &mut dyn SurfaceSink,
    ) -> FullOutput {
        let ppp = self.ctx.pixels_per_point();
        for (id, ask, text) in self.asks.drain(..) {
            self.events.extend(self.a11y.ask(id, ask, &text, ppp));
        }
        self.ime.before_frame(&mut self.events);
        let system = crate::platform::system_config::current();
        #[expect(clippy::cast_precision_loss, reason = "a screen's pixels")]
        let width_dp = geometry.width as f32 / geometry.density;
        #[expect(clippy::cast_precision_loss, reason = "a screen's pixels")]
        let display = (
            geometry.screen.0 as f32 / geometry.density,
            geometry.screen.1 as f32 / geometry.density,
        );
        let zoom = self.core.zoom();
        crate::platform::system_config::zoom_surface(&self.ctx, system, zoom, width_dp, display);
        let zoomed = geometry.density * self.ctx.zoom_factor();
        #[expect(clippy::cast_precision_loss, reason = "a screen's pixels")]
        let size = egui::vec2(geometry.width as f32, geometry.height as f32) / zoomed;
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            max_texture_side: Some(max_texture),
            time: Some(self.started.elapsed().as_secs_f64()),
            focused: self.focused,
            events: std::mem::take(&mut self.events),
            ..egui::RawInput::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(geometry.density);
        if let Some(system) = system {
            crate::platform::system_config::follow_theme(system, &mut input);
        }
        let mut shown = Shown::Blank(Blocked::NotReady);
        let mut output = self
            .ctx
            .run_ui(input, |ui| shown = self.core.frame(ui, self.focused));
        self.drew_chat = shown == Shown::Chat;
        let on = self.core.sounds();
        if std::mem::replace(&mut self.sounding, on) != on {
            sink.sounding(on);
        }
        if self.title != self.core.title() {
            self.core.title().clone_into(&mut self.title);
            sink.titled(&self.title);
        }
        let can = self.core.can_go_back();
        if std::mem::replace(&mut self.backable, can) != can {
            sink.backable(can);
        }
        if self.core.take_open_app() {
            sink.open_app();
        }
        if let Shown::Blank(why) = shown
            && why.closes()
        {
            self.close(why, sink);
        }
        self.tell_keyboard(&mut output, sink);
        if self.reading
            && let Some(update) = &output.platform_output.accesskit_update
        {
            self.tell_reader(update, sink);
        }
        output
    }

    fn tell_keyboard(&mut self, output: &mut FullOutput, sink: &mut dyn SurfaceSink) {
        let wanted = output.platform_output.ime.take();
        let command = self.ime.after_frame(&self.ctx, wanted.as_ref());
        let tapped = wanted.as_ref().is_some_and(|w| {
            self.ctx.input(|i| {
                i.pointer.primary_clicked()
                    && i.pointer.interact_pos().is_some_and(|p| w.rect.contains(p))
            })
        });
        match command {
            Some(ToJava::Start {
                epoch,
                state,
                password,
                kind,
            }) => {
                let (start, end) = state.utf16_selection();
                sink.keyboard(KeyboardCommand::Start {
                    epoch: epoch.cast_signed(),
                    text: state.text,
                    start,
                    end,
                    password,
                    kind: kind as i32,
                });
            }
            Some(ToJava::Select { epoch, state }) => {
                let (start, end) = state.utf16_selection();
                sink.keyboard(KeyboardCommand::Select {
                    epoch: epoch.cast_signed(),
                    start,
                    end,
                });
            }
            Some(ToJava::Stop) => sink.keyboard(KeyboardCommand::Stop),
            None if tapped => sink.keyboard(KeyboardCommand::Show),
            None => {}
        }
        if self.ime.has_pending() {
            self.ctx.request_repaint();
        }
    }

    fn tell_reader(&mut self, update: &egui::accesskit::TreeUpdate, sink: &mut dyn SurfaceSink) {
        let a11y_bridge::Change { snapshot, announce } = self.a11y.update(update);
        if let Some(snapshot) = snapshot {
            let mut numbers = Vec::with_capacity(snapshot.nodes.len() * 10);
            let mut words = Vec::with_capacity(snapshot.nodes.len() * 3);
            for n in &snapshot.nodes {
                numbers.extend([n.id, n.parent, n.role, n.flags]);
                numbers.extend(n.bounds);
                numbers.extend(n.selection);
                words.extend([n.name.as_str(), n.text.as_str(), n.hint.as_str()]);
            }
            sink.reader_tree(&numbers, &words, snapshot.focus);
        }
        if !announce.is_empty() {
            sink.announce(&announce);
        }
    }

    #[cfg(test)]
    pub(crate) fn core(&mut self) -> &mut SurfaceCore {
        &mut self.core
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
