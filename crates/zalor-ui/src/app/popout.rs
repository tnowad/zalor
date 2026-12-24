//! Conversations in windows of their own (desktop; egui draws them inside the main window where
//! it has no windows to give). A conversation is in one place at a time: asking for it in the
//! main window brings its own window forward instead.
//!
//! The privacy rules are the main window's: locking the app, signing out or another account
//! closes them all, hiding a chat closes its window, and a hidden chat does not get one.

#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use egui::{Context, Key, Modifiers, Ui, ViewportBuilder, ViewportCommand, ViewportId};

use super::*;

#[derive(Default)]
pub(crate) struct Popouts {
    windows: Vec<Popout>,
}

struct Popout {
    conv: ConvId,
    view: ConversationView,
    attach: AttachUi,
    /// Asked for again: bring the window forward.
    raise: bool,
}

fn viewport_id(conv: &ConvId) -> ViewportId {
    ViewportId::from_hash_of(("zalor-chat-window", conv.as_str()))
}

impl Popouts {
    /// Gives `conv` a window, or brings the one it has forward.
    pub fn open(&mut self, conv: &ConvId) {
        if let Some(window) = self.windows.iter_mut().find(|w| w.conv == *conv) {
            window.raise = true;
            return;
        }
        let mut attach = AttachUi::default();
        attach.show_toolbar = false;
        self.windows.push(Popout {
            conv: conv.clone(),
            view: ConversationView::default(),
            attach,
            raise: false,
        });
    }

    pub fn has(&self, conv: &ConvId) -> bool {
        self.windows.iter().any(|w| w.conv == *conv)
    }

    pub fn close_all(&mut self) {
        self.windows.clear();
    }

    #[cfg(test)]
    pub fn open_convs(&self) -> Vec<&ConvId> {
        self.windows.iter().map(|w| &w.conv).collect()
    }
}

impl UiApp {
    /// Whether `conv` may have a window of its own now.
    fn may_pop_out(state: &State, conv: &ConvId) -> bool {
        !state.is_hidden(conv) && !state.hidden_withheld() && state.conversation(conv).is_some()
    }

    /// Moves `conv` into a window of its own. A hidden chat stays in the main window, behind
    /// its PIN.
    pub(super) fn pop_out(&mut self, core: &mut ModelCore, conv: &ConvId) {
        if !Self::may_pop_out(core.state(), conv) {
            return;
        }
        // Its history, as opening it here would ask for it; then the main window lets go.
        let commands = core.state_mut().open_conversation(conv);
        core.dispatch_all(commands);
        if core.state().active() == Some(conv) {
            core.state_mut().close_conversation();
        }
        self.popouts.open(conv);
    }

    /// A conversation with a window of its own that was opened in the main one (the list, a
    /// notification, the palette): its window comes forward instead.
    pub(super) fn keep_popouts_apart(&mut self, core: &mut ModelCore) {
        if let Some(conv) = core.state().active().cloned()
            && self.popouts.has(&conv)
        {
            core.state_mut().close_conversation();
            self.popouts.open(&conv);
        }
    }

    /// Draws the windows. The one with the keyboard is the conversation being read.
    pub(super) fn show_popouts(&mut self, ctx: &Context, core: &mut ModelCore) {
        self.popouts
            .windows
            .retain(|w| Self::may_pop_out(core.state(), &w.conv));
        let mut watched = None;
        let mut windows = std::mem::take(&mut self.popouts.windows);
        windows.retain_mut(|window| {
            let conv = window.conv.clone();
            let name = core
                .state()
                .conversation(&conv)
                .map_or_else(String::new, |c| c.name.clone());
            let id = viewport_id(&conv);
            let builder = ViewportBuilder::default()
                .with_title(name)
                .with_app_id(&self.window.app_id)
                .with_inner_size([520.0, 680.0])
                .with_min_inner_size(layout::MIN_WINDOW);
            if std::mem::take(&mut window.raise) {
                ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
            }
            // The pane draws the app's own view: lend it this window's.
            std::mem::swap(&mut self.conversation, &mut window.view);
            std::mem::swap(&mut self.attach, &mut window.attach);
            let mut keep = true;
            ctx.show_viewport_immediate(id, builder, |ui, class| {
                let (close, focused) = ui.input_mut(|i| {
                    let viewport = i.viewport();
                    let (asked, focused) = (viewport.close_requested(), viewport.focused);
                    // Embedded, the input is the main window's: its keys are not ours.
                    let own = class != egui::ViewportClass::EmbeddedWindow;
                    let close = own && (asked || i.consume_key(Modifiers::COMMAND, Key::W));
                    (close, own && focused == Some(true))
                });
                keep = !close;
                if focused {
                    watched = Some(conv.clone());
                }
                if class == egui::ViewportClass::EmbeddedWindow {
                    ui.set_min_size(egui::vec2(360.0, 480.0));
                }
                self.popout_body(ui, core, &conv);
            });
            std::mem::swap(&mut self.conversation, &mut window.view);
            std::mem::swap(&mut self.attach, &mut window.attach);
            keep && core.state().active() != Some(&conv)
        });
        self.popouts.windows = windows;
        core.set_watched(watched);
    }

    fn popout_body(&mut self, ui: &mut Ui, core: &mut ModelCore, conv: &ConvId) {
        ui.push_id(("popout", conv.as_str()), |ui| {
            self.conversation_pane(
                ui,
                core,
                conv,
                LayoutMode::for_width(ui.max_rect().width()),
                true,
            );
        });
        discard_copies(&self.attach.sent.take_done(core.state()));
    }
}

#[cfg(test)]
#[path = "popout_tests.rs"]
mod tests;
