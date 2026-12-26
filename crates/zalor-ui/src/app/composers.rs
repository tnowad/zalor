//! Which window or surface writes into a chat's message box. A chat shown in two places (the
//! main window and a bubble) has one draft: the one in front holds it, the others show what
//! it saved and write nothing.
//!
//! The holder keeps its not yet saved input here as it types, so that whoever takes over has
//! all of it even when the holder draws no more frames (an activity behind a bubble).

use std::collections::HashMap;

use zalor_model::{ConvId, DraftImage, Quote, RichText, SurfaceId};

use crate::model::ModelCore;

/// What a message box holds beyond what was saved.
pub(crate) struct Unsaved {
    pub(crate) draft: Option<(RichText, Option<Quote>)>,
    pub(crate) images: Vec<DraftImage>,
}

struct Held {
    by: SurfaceId,
    unsaved: Option<Unsaved>,
    recording: bool,
}

#[derive(Default)]
pub(crate) struct Composers(HashMap<ConvId, Held>);

impl ModelCore {
    /// `by` wants to write in `conv`'s box; `in_front`: the user is at it. Returns whether
    /// another had it before, so that what `by` still holds of it is stale and to be let go.
    /// Whoever is not in front takes only a box nobody has, and nobody takes one that is being
    /// recorded into.
    pub(crate) fn claim_composer(&mut self, conv: &ConvId, by: SurfaceId, in_front: bool) -> bool {
        match self.composers.0.get_mut(conv) {
            Some(held) if held.by == by => return false,
            Some(held) if !in_front || held.recording => return false,
            _ => {}
        }
        let new = Held {
            by,
            unsaved: None,
            recording: false,
        };
        let Some(held) = self.composers.0.insert(conv.clone(), new) else {
            return false;
        };
        if let Some(Unsaved { draft, images }) = held.unsaved {
            let now = crate::time_fmt::now();
            let save = self.state_mut().save_draft_with(conv, draft, images, now);
            self.dispatch_all(save);
        }
        true
    }

    /// Whether another than `by` writes in `conv`'s box.
    pub(crate) fn composer_elsewhere(&self, conv: &ConvId, by: SurfaceId) -> bool {
        self.composers.0.get(conv).is_some_and(|h| h.by != by)
    }

    /// Whether another than `by` is recording a voice message for `conv`.
    pub(crate) fn recording_elsewhere(&self, conv: &ConvId, by: SurfaceId) -> bool {
        let held = self.composers.0.get(conv);
        held.is_some_and(|h| h.by != by && h.recording)
    }

    /// The holder's report after a frame.
    pub(crate) fn report_composer(
        &mut self,
        conv: &ConvId,
        by: SurfaceId,
        unsaved: Option<Unsaved>,
        recording: bool,
    ) {
        if let Some(held) = self.composers.0.get_mut(conv).filter(|h| h.by == by) {
            held.unsaved = unsaved;
            held.recording = recording;
        }
    }

    /// `by` saved what it had and is gone or out of sight. It stays noted as the last writer,
    /// so that the next one lets go of the older copy it may still have.
    pub(crate) fn rest_composer(&mut self, conv: &ConvId, by: SurfaceId) {
        self.report_composer(conv, by, None, false);
    }

    /// Conversation ids repeat across accounts.
    pub(crate) fn forget_composers(&mut self) {
        self.composers.0.clear();
    }
}
