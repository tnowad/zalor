//! Keeps the composer's drafts in step with the model's saved ones ([`zalor_model::drafts`]):
//! fills a conversation's input from its saved draft the first time it is shown, and hands the
//! model the changed draft when the user stops typing, switches conversation, or sends.
//!
//! Drafts are local only, as in the official client (it keeps them in memory in
//! `PreviewDataManager.onChangeDraft`, compact-app-pc.js @7137884, and syncs nothing).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use zalor_model::{ConvId, DraftImage, State, StoredDraft};

use super::draft::Draft;
use super::{ComposerOutput, PastedImage};
use crate::app::composers::Unsaved;

/// Seconds the text must stay unchanged before it is saved (the chat list and the disk follow
/// the typing at this pace).
const IDLE: f64 = 0.8;

/// A fingerprint of what a draft saves: the text, its formatting, the reply and the pictures.
fn fingerprint(d: &Draft) -> u64 {
    // All blank inputs are the same nothing, whatever their empty lines carry.
    if is_blank(d) {
        return 0;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    d.text.hash(&mut h);
    d.quote.as_ref().map(|q| q.msg.as_str()).hash(&mut h);
    d.styles().hash(&mut h);
    d.line_styles().hash(&mut h);
    for a in &d.attachments {
        // An edited picture is another allocation.
        (a.id, Arc::as_ptr(&a.image)).hash(&mut h);
    }
    h.finish()
}

fn is_blank(d: &Draft) -> bool {
    d.text.trim().is_empty() && d.quote.is_none() && d.attachments.is_empty()
}

fn pasted(image: &DraftImage, id: u64) -> PastedImage {
    let size = [image.width as usize, image.height as usize];
    PastedImage {
        id,
        image: Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba)),
    }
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
    /// The stored form of each picture by its attachment, made once: hashing and converting a
    /// screenshot is not for every save.
    images: HashMap<u64, (usize, DraftImage)>,
}

impl Persist {
    /// Fills `conv`'s draft from the saved one, once, when the saved drafts have arrived and the
    /// input has no text yet (a reply picked before is kept).
    pub(super) fn fill(
        &mut self,
        drafts: &mut HashMap<ConvId, Draft>,
        state: &State,
        conv: &ConvId,
        next_image: &mut u64,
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
        if let Some(old) = existing
            && old.quote.is_some()
        {
            d.quote.clone_from(&old.quote);
        }
        let added = existing.map(|d| d.attachments.clone()).unwrap_or_default();
        self.attach(&mut d, stored, next_image);
        self.saved.insert(conv.clone(), fingerprint(&d));
        d.attachments.extend(added);
        drafts.insert(conv.clone(), d);
    }

    /// Adds the draft that was opened late to the input, after what it holds, and hands the
    /// whole over at once.
    pub(super) fn take_older(
        &mut self,
        drafts: &mut HashMap<ConvId, Draft>,
        older: &StoredDraft,
        conv: &ConvId,
        next_image: &mut u64,
        out: &mut Vec<ComposerOutput>,
    ) {
        let d = drafts.entry(conv.clone()).or_default();
        if d.text.trim().is_empty() {
            let mut whole = Draft::from_rich(&older.text, d.quote.take().or(older.quote.clone()));
            whole.attachments = std::mem::take(&mut d.attachments);
            *d = whole;
        } else {
            let end = d.text.chars().count();
            d.replace(end..end, &format!("\n{}", older.text.text));
            d.quote = d.quote.take().or(older.quote.clone());
        }
        self.attach(d, older, next_image);
        self.flush(drafts, conv, out);
    }

    /// Puts the stored pictures of `from` in the input.
    fn attach(&mut self, d: &mut Draft, from: &StoredDraft, next_image: &mut u64) {
        for image in &from.images {
            if image.rgba.len() as u64 == 4 * u64::from(image.width) * u64::from(image.height) {
                *next_image += 1;
                let a = pasted(image, *next_image);
                let key = Arc::as_ptr(&a.image) as usize;
                self.images.insert(a.id, (key, image.clone()));
                d.attachments.push(a);
            }
        }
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

    /// Whether `d`, what `conv`'s input holds, is empty and the model knows it: it can go.
    pub(super) fn settled_blank(&self, conv: &ConvId, d: &Draft) -> bool {
        is_blank(d) && self.saved.get(conv).is_none_or(|s| *s == fingerprint(d))
    }

    /// Lets go of all that is known of `conv`: it is filled from the saved draft anew.
    pub(super) fn forget(&mut self, conv: &ConvId) {
        self.filled.remove(conv);
        self.saved.remove(conv);
        if self.current.as_ref().is_some_and(|(c, ..)| c == conv) {
            self.current = None;
        }
    }

    /// What `conv`'s input holds that was not handed to the model yet.
    pub(super) fn unsaved(
        &mut self,
        drafts: &HashMap<ConvId, Draft>,
        conv: &ConvId,
    ) -> Option<Unsaved> {
        let d = drafts.get(conv)?;
        if self.saved.get(conv).is_none_or(|s| *s == fingerprint(d)) {
            return None;
        }
        let images = d.attachments.iter().map(|a| self.stored(a)).collect();
        let draft = (!is_blank(d)).then(|| (d.to_rich(), d.quote.clone()));
        Some(Unsaved { draft, images })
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

    /// The conversation whose input is open.
    pub(super) fn current_conv(&self) -> Option<ConvId> {
        self.current.as_ref().map(|c| c.0.clone())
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
        let images = d.attachments.iter().map(|a| self.stored(a)).collect();
        out.push(ComposerOutput::Draft {
            conv: conv.clone(),
            draft: (!is_blank(d)).then(|| (d.to_rich(), d.quote.clone())),
            images,
        });
    }

    fn stored(&mut self, a: &PastedImage) -> DraftImage {
        let key = Arc::as_ptr(&a.image) as usize;
        if let Some((_, image)) = self.images.get(&a.id).filter(|(k, _)| *k == key) {
            return image.clone();
        }
        let rgba: Vec<u8> = a
            .image
            .pixels
            .iter()
            .flat_map(egui::Color32::to_srgba_unmultiplied)
            .collect();
        let [w, h] = a.image.size.map(|n| u32::try_from(n).unwrap_or(0));
        let image = DraftImage::new(w, h, rgba.into());
        self.images.insert(a.id, (key, image.clone()));
        image
    }
}
