//! What the keyboard needs in every window, in one egui plugin, so that no screen has to do it:
//! a ring around whatever has the keyboard, context menus from the keyboard, the keyboard kept
//! in the dialog or menu on top and given back when a menu closes.
//!
//! The ring shows only while the keyboard is in use: from a Tab or arrow press until the next
//! press of the mouse or a finger. A dialog's opener gets the keyboard back in
//! [`crate::modal::restore_focus`].

use std::collections::{HashMap, HashSet};

use egui::accesskit::NodeId;
use egui::{
    Context, CornerRadius, Event, FullOutput, Id, Key, LayerId, Modifiers, Order, Plugin,
    PointerButton, Popup, RawInput, Stroke, StrokeKind, Ui, ViewportId,
};

use crate::shortcuts::Action;
use crate::tokens::radius;

/// What had the keyboard when something opened over it.
#[derive(Clone, Copy)]
struct Opener(Option<Id>);

#[derive(Clone, Copy, Default)]
struct Window {
    /// The keyboard is what is being used.
    keys: bool,
    /// What had the keyboard when the menu that is open was opened; `Some(None)`: nothing.
    menu: Option<Opener>,
    /// The menu is to get the keyboard once it has something to give it to.
    enter_menu: bool,
    /// The same, for what covers the window.
    cover: Option<Opener>,
    /// Last pass's.
    focus: Option<Id>,
    /// Tab was pressed with this text field focused, so many passes ago.
    tab_from: Option<(Id, u8)>,
    /// The viewer over the window in the last pass.
    viewer: Option<LayerId>,
}

#[derive(Default)]
struct Keyboard {
    windows: HashMap<ViewportId, Window>,
    /// The window of the pass that has just ended.
    drawn: ViewportId,
    /// What is covered in a window of its own, found before its pass ended.
    covered: Option<HashMap<NodeId, bool>>,
    /// What a screen reader was last given of each window, and so may act on.
    reachable: HashMap<ViewportId, HashSet<NodeId>>,
}

pub(crate) fn install(ctx: &Context) {
    ctx.add_plugin(Keyboard::default());
}

/// Whether the keyboard is in use in the window being drawn.
pub(crate) fn in_use(ctx: &Context) -> bool {
    // Every id is made before the closure: it holds egui's lock, and asking `ctx` for anything
    // in there hangs the app once another thread waits to write.
    let id = Id::unique(("zalor-keys", ctx.viewport_id()));
    ctx.data(|d| d.get_temp(id)).unwrap_or(false)
}

fn last_id(ctx: &Context) -> Id {
    Id::unique(("zalor-keys-last", ctx.viewport_id()))
}

/// Whether the keyboard has just come to `id`, by Tab or by an arrow. (egui's `gained_focus`
/// does not see an arrow's move, which happens between passes.)
pub(crate) fn arrived(ctx: &Context, id: Id) -> bool {
    let last = last_id(ctx);
    in_use(ctx)
        && ctx.memory(|m| m.has_focus(id))
        && ctx.data(|d| d.get_temp::<Option<Id>>(last)) != Some(Some(id))
}

fn cover_id(ctx: &Context) -> Id {
    Id::unique(("zalor-keys-cover", ctx.viewport_id()))
}

/// Says that the layer of `ui` covers the whole window in this pass (the photo and video
/// viewers), so that the keyboard stays in it as in a dialog.
pub(crate) fn covers(ui: &Ui) {
    let at = (ui.ctx().cumulative_pass_nr(), ui.layer_id());
    let key = cover_id(ui.ctx());
    ui.ctx().data_mut(|d| d.insert_temp(key, at));
}

/// Whether `id` is a text field (as of the last pass).
fn is_text(ctx: &Context, id: Id) -> bool {
    ctx.memory(|m| m.focus_candidates().iter().any(|c| c.id == id && c.text))
}

/// A press and release of the other mouse button on what has the keyboard, which is what
/// opens a context menu.
fn right_click(ctx: &Context, id: Id) -> Option<[Event; 3]> {
    let response = ctx.read_response(id)?;
    let pos = response.interact_rect.center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    Some([Event::PointerMoved(pos), button(true), button(false)])
}

impl Plugin for Keyboard {
    fn debug_name(&self) -> &'static str {
        "zalor-keyboard"
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        if let Some(update) = &mut output.platform_output.accesskit_update {
            let covered = self.covered.take().unwrap_or_else(|| {
                let viewer = self.windows.get(&self.drawn).and_then(|w| w.viewer);
                crate::covered::covered_widgets(ctx, self.drawn, viewer, true)
            });
            let left = crate::covered::cut_tree(covered, update);
            self.reachable.insert(self.drawn, left);
            crate::describe::clean_tree(update);
        }
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        // Egui acts on a screen reader's request whatever lies over its target.
        if let Some(reachable) = self.reachable.get(&input.viewport_id) {
            input.events.retain(|event| match event {
                Event::AccessKitActionRequest(request) => reachable.contains(&request.target_node),
                _ => true,
            });
        }
        let window = self.windows.entry(input.viewport_id).or_default();
        let focus = ctx.memory(egui::Memory::focused);
        // Asked for at the first key only: most passes have none.
        let mut menu_keys = None;
        let mut open_menu = false;
        for event in &input.events {
            match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let arrow = matches!(
                        key,
                        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
                    );
                    // Arrows in a text field move its caret, not the keyboard.
                    // Alt+Tab is the system's.
                    let tab =
                        *key == Key::Tab && !modifiers.ctrl && !modifiers.command && !modifiers.alt;
                    match focus.filter(|f| is_text(ctx, *f)) {
                        // In a text field Tab may be the field's own (a suggestion taken, a
                        // list indented): the keyboard is in use once it has left.
                        Some(field) if tab => window.tab_from = Some((field, 0)),
                        None if tab => window.keys = true,
                        None if arrow && focus.is_some() => window.keys = true,
                        _ => {}
                    }
                    let menu_keys = menu_keys.get_or_insert_with(|| crate::keymap::live(ctx));
                    open_menu |= *key == Key::Menu
                        || menu_keys.iter().any(|b| {
                            b.action == Action::ContextMenu
                                && b.shortcut.logical_key == *key
                                && modifiers.matches_exact(b.shortcut.modifiers)
                        });
                }
                Event::PointerButton { pressed: true, .. }
                | Event::Touch {
                    phase: egui::TouchPhase::Start,
                    ..
                } => {
                    let gliding = crate::components::scroll::gliding(ctx);
                    ctx.data_mut(|d| d.insert_temp(crate::front::stopped_glide(), gliding));
                    window.keys = false;
                    window.tab_from = None;
                }
                Event::Touch { .. } => {
                    window.keys = false;
                    window.tab_from = None;
                }
                _ => {}
            }
        }
        if open_menu
            && let Some(id) = focus
            && let Some(click) = right_click(ctx, id)
        {
            window.keys = true;
            input.events.extend(click);
        }
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx();
        let viewport = ctx.viewport_id();
        let window = self.windows.entry(viewport).or_default();
        let cover_id = cover_id(ctx);
        let cover = ctx
            .data(|d| d.get_temp::<(u64, LayerId)>(cover_id))
            .filter(|(pass, _)| *pass == ctx.cumulative_pass_nr())
            .map(|(_, layer)| layer);
        window.viewer = cover;
        self.drawn = viewport;
        // Once a window other than the root has ended its pass, egui's memory is its parent's.
        self.covered = (viewport != ViewportId::ROOT)
            .then(|| crate::covered::covered_widgets(ctx, viewport, cover, false));
        keep_in_front(ctx, window.keys, cover);
        follow_the_cover(ctx, window, cover.is_some());
        follow_the_menu(ctx, window);
        let focus = ctx.memory(egui::Memory::focused);
        if let Some((field, passes)) = window.tab_from {
            if focus == Some(field) {
                // Shift+Tab moves a pass later.
                window.tab_from = (passes < 2).then_some((field, passes + 1));
                if passes < 2 {
                    ctx.request_repaint();
                }
            } else {
                window.keys = true;
                window.tab_from = None;
                ctx.request_repaint();
            }
        }
        if window.keys && window.focus != focus {
            // Drawn where it now is: the ring of the widget it left goes.
            ctx.request_repaint();
        }
        window.focus = focus;
        let keys = window.keys;
        let last = last_id(ctx);
        ctx.data_mut(|d| d.insert_temp(last, focus));
        ctx.data_mut(|d| d.insert_temp(Id::unique(("zalor-keys", viewport)), keys));
        if keys && let Some(id) = focus {
            ring(ctx, id);
        }
    }
}

/// A dialog or a full-window viewer takes the keyboard from what is behind it; with the
/// keyboard in use its first control gets it.
fn keep_in_front(ctx: &Context, keys: bool, cover: Option<LayerId>) {
    let modal = ctx
        .memory(egui::Memory::top_modal_layer)
        .filter(|_| !crate::modal::gave_focus_back(ctx));
    // A dialog over the viewer is in front of it; one the viewer was opened over is not.
    let over = cover.filter(|c| ctx.memory(|m| m.allows_interaction(*c)));
    let Some(front) = over.or(modal) else {
        return;
    };
    let focus = ctx.memory(egui::Memory::focused);
    let behind = |id: Id| {
        ctx.read_response(id)
            .is_some_and(|r| ctx.memory(|m| crate::covered::is_covered(m, r.layer_id, cover)))
    };
    if let Some(focus) = focus {
        if !behind(focus) {
            return;
        }
        ctx.memory_mut(|m| m.surrender_focus(focus));
    }
    if keys {
        focus_first(ctx, |layer| layer == front);
    }
}

/// What covered the window gives the keyboard back when it goes.
fn follow_the_cover(ctx: &Context, window: &mut Window, covered: bool) {
    match (covered, window.cover) {
        (true, None) => window.cover = Some(Opener(window.focus)),
        (false, Some(Opener(opener))) => {
            window.cover = None;
            if window.keys
                && let Some(opener) = opener
            {
                ctx.memory_mut(|m| m.request_focus(opener));
                ctx.request_repaint();
            }
        }
        _ => {}
    }
}

fn focus_first(ctx: &Context, wanted: impl Fn(LayerId) -> bool) -> bool {
    let first = ctx.memory(|m| {
        m.focus_candidates()
            .iter()
            .find(|c| wanted(c.layer))
            .map(|c| c.id)
    });
    if let Some(first) = first {
        ctx.memory_mut(|m| m.request_focus(first));
        ctx.request_repaint();
    }
    first.is_some()
}

/// A menu opened with the keyboard takes it, and gives it back when it closes.
fn follow_the_menu(ctx: &Context, window: &mut Window) {
    let open = Popup::is_any_open(ctx);
    match (open, window.menu) {
        (true, None) => {
            window.menu = Some(Opener(window.focus));
            // Not from a text field: the lists that open while typing leave the keyboard there.
            window.enter_menu = window.keys && !window.focus.is_some_and(|f| is_text(ctx, f));
        }
        (false, Some(Opener(opener))) => {
            window.menu = None;
            window.enter_menu = false;
            let lost = ctx.memory(egui::Memory::focused).is_none();
            if window.keys
                && lost
                && let Some(opener) = opener
            {
                ctx.memory_mut(|m| m.request_focus(opener));
                ctx.request_repaint();
            }
        }
        _ => {}
    }
    if open && window.enter_menu {
        let modal = ctx.memory(egui::Memory::top_modal_layer);
        // A menu lies over the dialog it opened from, or over the window.
        let inside = |layer: LayerId| layer.order == Order::Foreground && Some(layer) != modal;
        let focus = ctx.memory(egui::Memory::focused);
        let there = focus
            .and_then(|f| ctx.read_response(f))
            .is_some_and(|r| inside(r.layer_id));
        if there || focus_first(ctx, inside) {
            window.enter_menu = false;
        } else {
            ctx.request_repaint();
        }
    }
}

/// Two strokes, so that it shows on the accent colour too.
fn ring(ctx: &Context, id: Id) {
    let Some(response) = ctx.read_response(id) else {
        return;
    };
    let rect = response.interact_rect;
    if !rect.is_positive() || !ctx.memory(|m| m.allows_interaction(response.layer_id)) {
        return;
    }
    let p = crate::theme::palette_in(ctx, ctx.global_style().visuals.dark_mode);
    let painter = ctx.layer_painter(response.layer_id);
    let corner = CornerRadius::same(radius::CONTROL);
    painter.rect_stroke(
        rect,
        corner,
        Stroke::new(2.0, p.primary),
        StrokeKind::Inside,
    );
    // Within it, a line of the colour of words on the accent: on a button the accent fills
    // only this one shows.
    let within = CornerRadius::same(radius::CONTROL.saturating_sub(2));
    let line = Stroke::new(1.0, p.on_primary);
    painter.rect_stroke(rect.shrink(2.0), within, line, StrokeKind::Inside);
}

#[cfg(test)]
mod lock_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// egui's lock lets a waiting writer go first, so reading it inside a read of it hangs as
    /// soon as another thread (a picture decoder) asks for a repaint in between.
    #[test]
    fn what_is_asked_while_drawing_never_waits_on_itself() {
        let ctx = Context::default();
        let done = Arc::new(AtomicBool::new(false));
        let writer = {
            let (ctx, done) = (ctx.clone(), done.clone());
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            })
        };
        for _ in 0..200_000 {
            let _ = in_use(&ctx);
            let _ = arrived(&ctx, Id::unique("a"));
        }
        done.store(true, Ordering::Relaxed);
        assert!(writer.join().is_ok());
    }
}
