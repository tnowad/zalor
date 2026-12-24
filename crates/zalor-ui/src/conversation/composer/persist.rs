//! Keeps the composer's drafts in step with the model's saved ones ([`zalor_model::drafts`]):
//! fills a conversation's input from its saved draft the first time it is shown, and hands the
//! model the changed draft when the user stops typing, switches conversation, or sends.
//!
//! Drafts are local only, as in the official client (it keeps them in memory in
//! `PreviewDataManager.onChangeDraft`, compact-app-pc.js @7137884, and syncs nothing).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use zalor_model::{ConvId, State};

use super::ComposerOutput;
use super::draft::Draft;

/// Seconds the text must stay unchanged before it is saved (the chat list and the disk follow
/// the typing at this pace).
const IDLE: f64 = 0.8;

/// A fingerprint of what a draft saves: the text and the reply. Style-only changes are picked up
/// with the next text change or when the conversation is left.
fn fingerprint(d: &Draft) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    d.text.hash(&mut h);
    d.quote.as_ref().map(|q| q.msg.as_str()).hash(&mut h);
    h.finish()
}

fn is_blank(d: &Draft) -> bool {
    d.text.trim().is_empty() && d.quote.is_none()
}

/// What the composer has told the model, per conversation.
#[derive(Default)]
pub(super) struct Persist {
    /// Conversations whose input was filled from the saved draft already.
    filled: HashSet<ConvId>,
    /// The fingerprint last handed to the model.
    saved: HashMap<ConvId, u64>,
    /// The conversation shown last frame, its fingerprint and the time it last changed.
    current: Option<(ConvId, u64, f64)>,
}

impl Persist {
    /// Fills `conv`'s draft from the saved one, once, when the saved drafts have arrived and the
    /// input has no text yet (a reply picked before is kept).
    pub(super) fn fill(
        &mut self,
        drafts: &mut HashMap<ConvId, Draft>,
        state: &State,
        conv: &ConvId,
    ) {
        if self.filled.contains(conv) || !state.drafts_loaded() {
            return;
        }
        self.filled.insert(conv.clone());
        let Some(stored) = state.draft(conv) else {
            return;
        };
        let existing = drafts.get(conv);
        if existing.is_some_and(|d| !d.text.is_empty()) {
            return;
        }
        let mut d = Draft::from_rich(&stored.text, stored.quote.clone());
        if let Some(old) = existing {
            if old.quote.is_some() {
                d.quote.clone_from(&old.quote);
            }
            d.attachments.clone_from(&old.attachments);
        }
        self.saved.insert(conv.clone(), fingerprint(&d));
        drafts.insert(conv.clone(), d);
    }

    /// Hands what is known of `conv`'s draft to the composer that shows it from now on.
    pub(super) fn move_to(&mut self, to: &mut Self, conv: &ConvId) {
        if self.filled.remove(conv) {
            to.filled.insert(conv.clone());
        }
        // The model may not have the newest text yet: the next pause, or leaving, hands it over.
        if let Some(saved) = self.saved.remove(conv) {
            to.saved.insert(conv.clone(), saved);
        }
        if self.current.as_ref().is_some_and(|(c, ..)| c == conv) {
            self.current = None;
        }
    }

    /// After a frame of `conv`'s composer: hands the model a changed draft once the typing paused
    /// (at once when it emptied, as after a send), and the previous conversation's when the user
    /// came from another one.
    pub(super) fn track(
        &mut self,
        ctx: &egui::Context,
        drafts: &HashMap<ConvId, Draft>,
        conv: &ConvId,
        now: f64,
        out: &mut Vec<ComposerOutput>,
    ) {
        if let Some((prev, _, _)) = self.current.clone()
            && prev != *conv
        {
            self.flush(drafts, &prev, out);
        }
        let Some(d) = drafts.get(conv) else {
            self.current = None;
            return;
        };
        let fp = fingerprint(d);
        let changed = match &self.current {
            Some((c, last, _)) if c == conv => *last != fp,
            // First frame of this conversation: what the input holds is what was saved (or the
            // empty draft), so nothing to hand over yet.
            _ => {
                self.saved
                    .entry(conv.clone())
                    .or_insert_with(|| fingerprint(&Draft::default()));
                false
            }
        };
        let edited_at = match &self.current {
            Some((c, _, t)) if c == conv && !changed => *t,
            _ => now,
        };
        self.current = Some((conv.clone(), fp, edited_at));
        let pending = self.saved.get(conv) != Some(&fp);
        if pending {
            let wait = IDLE - (now - edited_at);
            if is_blank(d) || wait <= 0.0 {
                self.flush(drafts, conv, out);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
    }

    /// [`Self::flush`] without waiting for a pause, as when the composer's window closes. An
    /// input that was never used does not clear a saved draft it has not been filled with.
    pub(super) fn flush_now(
        &mut self,
        drafts: &HashMap<ConvId, Draft>,
        conv: &ConvId,
        out: &mut Vec<ComposerOutput>,
    ) {
        if self.saved.contains_key(conv) || drafts.get(conv).is_some_and(|d| !is_blank(d)) {
            self.flush(drafts, conv, out);
        }
    }

    /// Hands the model `conv`'s draft if it differs from what was handed over.
    fn flush(
        &mut self,
        drafts: &HashMap<ConvId, Draft>,
        conv: &ConvId,
        out: &mut Vec<ComposerOutput>,
    ) {
        let Some(d) = drafts.get(conv) else {
            return;
        };
        let fp = fingerprint(d);
        if self.saved.insert(conv.clone(), fp) == Some(fp) {
            return;
        }
        out.push(ComposerOutput::Draft {
            conv: conv.clone(),
            draft: (!is_blank(d)).then(|| (d.to_rich(), d.quote.clone())),
        });
    }
}
