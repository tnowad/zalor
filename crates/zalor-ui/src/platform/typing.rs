//! What a system input method (Telex, VNI: ibus, fcitx, `UniKey`, `EVKey`, a phone's keyboard) sends
//! is applied in the order it came, in every field (docs/typing.md).
//!
//! egui and the screens look at a whole frame at once: a screen takes Enter or an arrow before
//! its text field has applied the letters typed earlier in the same frame, so a fast typist or an
//! input method that sends a word and Enter together loses letters or sends half a word. Here a
//! frame's input is cut before such a key, and the rest comes with the next frame.

use std::collections::HashMap;

use egui::{Context, Event, ImeEvent, Key, Plugin, RawInput, Ui, ViewportId};

#[derive(Default)]
pub(crate) struct TypingOrder {
    windows: HashMap<ViewportId, Window>,
}

#[derive(Default)]
struct Window {
    /// What waits for the next frame.
    held: Vec<Event>,
    /// An input method has a word under way.
    composing: bool,
}

impl Window {
    /// Leaves out the keys that are the input method's: Enter that finishes a word neither sends
    /// nor breaks the line, and undo does not reach into a word under way.
    fn own_keys(&mut self, events: Vec<Event>) -> Vec<Event> {
        // A word was just committed by this batch, and nothing has come after it.
        let mut finished = false;
        // The word was emptied; a commit of it may still follow.
        let mut emptied = false;
        let mut kept = Vec::with_capacity(events.len());
        for event in events {
            match &event {
                Event::Ime(ImeEvent::Preedit { text, .. }) => {
                    emptied = text.is_empty();
                    self.composing |= !emptied;
                    finished = false;
                }
                Event::Ime(ImeEvent::Commit(text)) => {
                    finished = self.composing && !text.is_empty();
                    self.composing = false;
                    emptied = false;
                }
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    ..
                } if finished || (self.composing && !emptied) => {
                    finished = false;
                    self.composing = false;
                    continue;
                }
                Event::Key {
                    key: Key::Z | Key::Y,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command && self.composing && !emptied => continue,
                Event::Key { pressed: false, .. } => {}
                Event::PointerButton { pressed: true, .. } | Event::WindowFocused(false) => {
                    self.composing = false;
                    finished = false;
                }
                _ => finished = false,
            }
            kept.push(event);
        }
        if emptied {
            self.composing = false;
        }
        kept
    }
}

/// Whether `event` changes the text of a field.
fn edits(event: &Event) -> bool {
    match event {
        Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) => !text.is_empty(),
        Event::Paste(_)
        | Event::Cut
        | Event::Ime(_)
        | Event::Key {
            key: Key::Backspace | Key::Delete,
            pressed: true,
            ..
        } => true,
        _ => false,
    }
}

/// Whether `event` is a key that acts on what has been typed: sends it, picks from a list made
/// for it, or changes it as a whole.
fn acts(event: &Event) -> bool {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return false;
    };
    matches!(
        key,
        Key::Enter | Key::Tab | Key::Escape | Key::ArrowUp | Key::ArrowDown
    ) || (modifiers.command && !modifiers.alt && !edits(event))
}

/// Where this frame ends: before a key that acts, after anything typed or another such key, and
/// before anything typed after one.
fn cut(events: &[Event]) -> usize {
    let (mut typed, mut acted) = (false, false);
    for (at, event) in events.iter().enumerate() {
        if acts(event) {
            if typed || acted {
                return at;
            }
            acted = true;
        } else if edits(event) {
            if acted {
                return at;
            }
            typed = true;
        }
    }
    events.len()
}

impl Plugin for TypingOrder {
    fn debug_name(&self) -> &'static str {
        "zalor::TypingOrder"
    }

    fn input_hook(&mut self, _: &Context, input: &mut RawInput) {
        let window = self.windows.entry(input.viewport_id).or_default();
        let new = window.own_keys(std::mem::take(&mut input.events));
        let mut events = std::mem::take(&mut window.held);
        events.extend(new);
        window.held = events.split_off(cut(&events));
        input.events = events;
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let id = ui.ctx().viewport_id();
        if self.windows.get(&id).is_some_and(|w| !w.held.is_empty()) {
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests;
