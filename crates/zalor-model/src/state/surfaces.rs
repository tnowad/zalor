//! The windows and surfaces that show a chat beside the main window's open one. Each says for
//! itself which chats it holds and which one the user looks at there, so that one of them going
//! or changing leaves the others as they are.

use std::collections::BTreeMap;

use super::State;
use crate::{Command, ConvId};

/// Who reports ([`State::set_watched`], [`State::set_shown_apart`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceId(pub u64);

impl SurfaceId {
    /// The main window, for its pop-out windows.
    pub const POPOUTS: Self = Self(0);
}

#[derive(Clone, Default)]
pub(super) struct Surfaces {
    watched: BTreeMap<SurfaceId, ConvId>,
    shown: BTreeMap<SurfaceId, Vec<ConvId>>,
}

impl Surfaces {
    pub(super) fn watches(&self, conv: &ConvId) -> bool {
        self.watched.values().any(|c| c == conv)
    }

    pub(super) fn watched(&self) -> impl Iterator<Item = &ConvId> {
        self.watched.values()
    }

    pub(super) fn shown(&self) -> impl Iterator<Item = &ConvId> {
        self.shown.values().flatten()
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl State {
    /// The user looks at `conv` in the window or surface `by` (`None`: at nothing there).
    /// What arrives there counts as read, as in the open conversation of the main window.
    pub fn set_watched(&mut self, by: SurfaceId, conv: Option<ConvId>) -> Vec<Command> {
        let Some(conv) = conv else {
            self.surfaces.watched.remove(&by);
            return Vec::new();
        };
        self.surfaces.watched.insert(by, conv.clone());
        self.opened_lately.insert(conv.clone());
        self.mark_conversation_read(&conv)
    }

    /// The chats `by` shows: they are not idle, however long nothing happens in them.
    pub fn set_shown_apart(&mut self, by: SurfaceId, convs: Vec<ConvId>) {
        if convs.is_empty() {
            self.surfaces.shown.remove(&by);
        } else {
            self.surfaces.shown.insert(by, convs);
        }
    }
}

#[cfg(test)]
#[path = "surfaces_tests.rs"]
mod tests;
