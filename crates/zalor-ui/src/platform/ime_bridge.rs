//! Soft-keyboard text input for Android, where winit reports no IME events
//! (docs/android-build.md, "Text input").
//!
//! The Java side (`ImeView`) gives the keyboard a real `Editable`, so composing (Telex, VNI),
//! autocorrect and swipe typing behave as they do in any Android text field. This module keeps
//! that `Editable` and the focused egui `TextEdit` in step. It has no Android code, so it is
//! tested on the desktop.
//!
//! It works on states, not on single keyboard operations: the Java side reports what its
//! `Editable` holds, and the difference from the last agreed state is applied to egui relative
//! to the cursor. A change the app made itself (sending clears the input, a suggestion is
//! accepted, the user taps elsewhere) goes the other way and restarts the keyboard's input.
//! Every such push carries a new epoch, so reports about an older text are dropped.

use std::collections::VecDeque;

use egui::output::{IMEOutput, IMESurroundingTextPayload, MAX_IME_SURROUNDING_TEXT_BYTES};
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{Event, IMEPurpose, Id, ImeEvent, Key, Modifiers};

use crate::keyboard::{self, Kind};

/// A surrounding-text window at least this long may have been cut (a cut can be up to one
/// character short of the limit on each side).
const TRUNCATED: usize = MAX_IME_SURROUNDING_TEXT_BYTES - 8;

/// A text and its selection, as byte offsets on character boundaries, `start <= end`.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

zalo_redact::redacted_debug!(
    struct Snapshot {
        start,
        end,
    }
);

impl Snapshot {
    /// From the offsets Java uses, which count UTF-16 units.
    pub fn from_utf16(text: String, a: i32, b: i32) -> Self {
        let byte = |units: i32| byte_of_utf16(&text, usize::try_from(units).unwrap_or(0));
        let (a, b) = (byte(a), byte(b));
        Self {
            start: a.min(b),
            end: a.max(b),
            text,
        }
    }

    /// The selection in UTF-16 units.
    pub fn utf16_selection(&self) -> (i32, i32) {
        let units = |byte: usize| {
            i32::try_from(self.text[..byte].encode_utf16().count()).unwrap_or(i32::MAX)
        };
        (units(self.start), units(self.end))
    }

    fn from_egui(payload: &IMESurroundingTextPayload) -> Self {
        Self {
            text: payload.text.clone(),
            start: payload.cursor.min(payload.anchor),
            end: payload.cursor.max(payload.anchor),
        }
    }
}

fn byte_of_utf16(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (byte, c) in text.char_indices() {
        if seen >= units {
            return byte;
        }
        seen += c.len_utf16();
    }
    text.len()
}

/// What turns one [`Snapshot`] into another, relative to the old selection.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Edit {
    /// Bytes to delete before the selection.
    pub before: usize,
    /// Bytes to delete after the selection.
    pub after: usize,
    /// Replaces the selection.
    pub insert: String,
    /// The selection that is left is deleted (there is nothing to insert over it).
    pub delete_selection: bool,
    /// Where the new selection is, in characters from the end of what was inserted.
    pub select: (isize, isize),
}

zalo_redact::redacted_debug!(
    struct Edit {
        before,
        after,
        delete_selection,
        select,
    }
);

impl Edit {
    pub fn between(old: &Snapshot, new: &Snapshot) -> Self {
        if old.text == new.text {
            // Only the selection moved; offsets are from the old selection's end.
            let from = old.end;
            return Self {
                select: (
                    chars_between(&old.text, from, new.start),
                    chars_between(&old.text, from, new.end),
                ),
                ..Self::default()
            };
        }
        // Common prefix, no further than either cursor: in "aaa" -> "aa" the cursor says which
        // "a" went.
        let prefix: usize = old.text[..old.end]
            .chars()
            .zip(new.text[..new.end].chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let suffix: usize = old.text[prefix..]
            .chars()
            .rev()
            .zip(new.text[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        // The replaced range must include the selection, as deletions are relative to it.
        let from = prefix.min(old.start);
        let to = (old.text.len() - suffix).max(old.end);
        let new_to = new.text.len() - (old.text.len() - to);
        let insert = new.text[from..new_to].to_owned();
        Self {
            before: old.start - from,
            after: to - old.end,
            delete_selection: insert.is_empty() && old.start != old.end,
            select: (
                chars_between(&new.text, new_to, new.start),
                chars_between(&new.text, new_to, new.end),
            ),
            insert,
        }
    }

    fn events(&self, out: &mut Vec<Event>) {
        if self.before > 0 || self.after > 0 {
            out.push(Event::Ime(ImeEvent::DeleteSurroundingBytes {
                before_bytes: self.before,
                after_bytes: self.after,
            }));
        }
        if self.insert == "\n" {
            // `Event::Text` ignores a lone newline.
            out.push(Event::Paste(self.insert.clone()));
        } else if !self.insert.is_empty() {
            out.push(Event::Text(self.insert.clone()));
        } else if self.delete_selection {
            press(Key::Backspace, out);
        }
    }
}

fn chars_between(text: &str, from: usize, to: usize) -> isize {
    let count = |range: &str| isize::try_from(range.chars().count()).unwrap_or(isize::MAX);
    if to >= from {
        count(&text[from..to])
    } else {
        -count(&text[to..from])
    }
}

/// Whether egui's surrounding text is what the `Editable` holds. The `Editable` may hold more
/// than egui's window of a very long text.
fn same_text(java: &Snapshot, egui: &Snapshot) -> bool {
    if egui.text.len() < TRUNCATED {
        return java.text == egui.text;
    }
    let (java_before, egui_before) = (&java.text[..java.start], &egui.text[..egui.start]);
    let (java_after, egui_after) = (&java.text[java.end..], &egui.text[egui.end..]);
    java.text[java.start..java.end] == egui.text[egui.start..egui.end]
        && (java_before.ends_with(egui_before) || egui_before.ends_with(java_before))
        && (java_after.starts_with(egui_after) || egui_after.starts_with(java_after))
}

fn same_selection(java: &Snapshot, egui: &Snapshot) -> bool {
    if egui.text.len() < TRUNCATED {
        (java.start, java.end) == (egui.start, egui.end)
    } else {
        // `same_text` already compared around the selection.
        true
    }
}

fn press(key: Key, out: &mut Vec<Event>) {
    for pressed in [true, false] {
        out.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    }
}

/// What the Java side reports.
pub(crate) enum FromJava {
    /// The `Editable` changed.
    State { epoch: u32, state: Snapshot },
    /// A key the `Editable` cannot express: Enter, or deleting past what it holds.
    Key { epoch: u32, key: Key },
}

/// What the Java side is told.
#[derive(PartialEq, Eq)]
pub(crate) enum ToJava {
    /// Replace the `Editable`, restart the keyboard's input and show it.
    Start {
        epoch: u32,
        state: Snapshot,
        password: bool,
        kind: Kind,
    },
    /// Only the selection moved.
    Select { epoch: u32, state: Snapshot },
    /// No text field is focused: hide the keyboard.
    Stop,
}

struct Session {
    owner: Id,
    generation: u64,
    password: bool,
    kind: Kind,
    /// What the `Editable` holds, as far as we know.
    java: Snapshot,
    /// A selection to set in egui once it has applied this frame's edit.
    select: Option<(isize, isize)>,
}

/// The two-way sync between the `Editable` and the focused `TextEdit`.
#[derive(Default)]
pub(crate) struct Bridge {
    session: Option<Session>,
    epoch: u32,
    inbox: VecDeque<FromJava>,
}

impl Bridge {
    /// The editor was closed from the other side: the next frame with a field starts it anew.
    /// The epochs go on, so what it still reports is dropped.
    pub fn forget(&mut self) {
        self.session = None;
        self.inbox.clear();
    }

    pub fn receive(&mut self, message: FromJava) {
        self.inbox.push_back(message);
    }

    /// Whether another frame is needed to hand over what is queued.
    pub fn has_pending(&self) -> bool {
        !self.inbox.is_empty()
    }

    /// Adds the events for what the keyboard did. Call before egui's frame.
    ///
    /// At most one edit or one key per frame: each is relative to where the one before left the
    /// cursor, and Enter must see the text that was typed ahead of it.
    pub fn before_frame(&mut self, events: &mut Vec<Event>) {
        let Some(session) = &mut self.session else {
            self.inbox.clear();
            return;
        };
        let mut latest = None;
        while let Some(message) = self.inbox.front() {
            match message {
                FromJava::State { epoch, state } => {
                    if *epoch == self.epoch {
                        latest = Some(state.clone());
                    }
                    self.inbox.pop_front();
                }
                FromJava::Key { epoch, key } => {
                    if *epoch != self.epoch {
                        self.inbox.pop_front();
                        continue;
                    }
                    if latest.as_ref().is_none_or(|state| *state == session.java) {
                        press(*key, events);
                        self.inbox.pop_front();
                        latest = None;
                    }
                    break;
                }
            }
        }
        if let Some(state) = latest
            && state != session.java
        {
            let edit = Edit::between(&session.java, &state);
            edit.events(events);
            // After an edit egui's cursor is at the end of what was inserted; a bare
            // selection change is measured from the old selection.
            let moved = edit.select != (0, 0);
            session.select = moved.then_some(edit.select);
            session.java = state;
        }
    }

    /// Compares what egui now shows with the `Editable`. Call after egui's frame.
    pub fn after_frame(&mut self, ctx: &egui::Context, ime: Option<&IMEOutput>) -> Option<ToJava> {
        let Some(ime) = ime else {
            self.inbox.clear();
            return self.session.take().map(|_| ToJava::Stop);
        };
        let password = ime.purpose == IMEPurpose::Password;
        let egui = ime.surrounding_text.available().map(Snapshot::from_egui);
        let kind = keyboard::of(ctx, ime.owner);
        let same_field = self.session.as_ref().is_some_and(|s| {
            s.owner == ime.owner
                && s.generation == ime.context_generation
                && s.password == password
                && s.kind == kind
        });
        if !same_field {
            let java = egui.unwrap_or_default();
            self.session = Some(Session {
                owner: ime.owner,
                generation: ime.context_generation,
                password,
                kind,
                java: java.clone(),
                select: None,
            });
            return Some(self.start(java, password, kind));
        }
        let session = self.session.as_mut()?;
        if let Some((a, b)) = session.select.take() {
            move_selection(ctx, session.owner, a, b);
            // egui's output still has the cursor from before the move.
            return None;
        }
        // A password field gives no surrounding text: nothing to compare with.
        let Some(egui) = egui else {
            // Nor does the `Editable` learn of a selection made in it, and it would delete next
            // to one. Start it over empty: backspace then arrives as a key.
            // A selection the keyboard made itself is as long in the `Editable`: leave it.
            let java = &session.java;
            let known = java.text[java.start..java.end].chars().count();
            let selected = selected_chars(ctx, session.owner);
            if !java.text.is_empty() && selected > 0 && selected != known {
                session.java = Snapshot::default();
                return Some(self.start(Snapshot::default(), password, kind));
            }
            return None;
        };
        if !same_text(&session.java, &egui) {
            session.java = egui.clone();
            return Some(self.start(egui, password, kind));
        }
        if !same_selection(&session.java, &egui) {
            session.java = egui.clone();
            self.epoch = self.epoch.wrapping_add(1);
            return Some(ToJava::Select {
                epoch: self.epoch,
                state: egui,
            });
        }
        None
    }

    fn start(&mut self, state: Snapshot, password: bool, kind: Kind) -> ToJava {
        self.epoch = self.epoch.wrapping_add(1);
        ToJava::Start {
            epoch: self.epoch,
            state,
            password,
            kind,
        }
    }
}

fn selected_chars(ctx: &egui::Context, id: Id) -> usize {
    TextEditState::load(ctx, id)
        .and_then(|state| state.cursor.char_range())
        .map_or(0, |range| {
            range.primary.index.0.abs_diff(range.secondary.index.0)
        })
}

/// Moves the selection of the `TextEdit` `id`, in characters from its cursor.
fn move_selection(ctx: &egui::Context, id: Id, a: isize, b: isize) {
    let Some(mut state) = TextEditState::load(ctx, id) else {
        return;
    };
    let Some(range) = state.cursor.char_range() else {
        return;
    };
    let from = range.primary.index.0.max(range.secondary.index.0);
    let at = |delta| CCursor::new(from.saturating_add_signed(delta));
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(at(a), at(b))));
    state.store(ctx, id);
    ctx.request_repaint();
}

#[cfg(test)]
#[path = "ime_bridge_tests.rs"]
mod tests;
