//! The settings a surface can change: what the user picks inside a chat. Only those travel back,
//! so that a surface's older copy of everything else never overwrites the owner's.

use std::collections::BTreeSet;
use std::sync::Arc;

use zalor_model::storage::FilePrefs;

use crate::app_prefs::AppPrefs;
use crate::emoji_picker::KeptEmoji;

/// What a frame of a surface changed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SurfaceChange {
    sticker_suggest: Option<bool>,
    quick_reaction: Option<String>,
    emoji: Option<Arc<KeptEmoji>>,
    translate_allowed: Option<Arc<BTreeSet<String>>>,
    files: Option<FilePrefs>,
}

fn changed<T: Clone + PartialEq>(before: &T, after: &T) -> Option<T> {
    (before != after).then(|| after.clone())
}

impl SurfaceChange {
    /// What differs from the settings the surface was given; nothing when none of these does.
    pub(crate) fn between(before: &AppPrefs, after: &AppPrefs) -> Option<Self> {
        let change = Self {
            sticker_suggest: changed(&before.sticker_suggest, &after.sticker_suggest),
            quick_reaction: changed(&before.quick_reaction, &after.quick_reaction),
            emoji: changed(&before.emoji, &after.emoji),
            translate_allowed: changed(&before.translate_allowed, &after.translate_allowed),
            files: changed(&before.files, &after.files),
        };
        (change != Self::default()).then_some(change)
    }

    /// Puts the change into the owner's settings.
    pub fn apply(&self, prefs: &mut AppPrefs) {
        if let Some(on) = self.sticker_suggest {
            prefs.sticker_suggest = on;
        }
        if let Some(emoji) = &self.quick_reaction {
            prefs.quick_reaction.clone_from(emoji);
        }
        if let Some(kept) = &self.emoji {
            prefs.emoji.clone_from(kept);
        }
        if let Some(allowed) = &self.translate_allowed {
            prefs.translate_allowed.clone_from(allowed);
        }
        if let Some(files) = &self.files {
            prefs.files.clone_from(files);
        }
    }

    /// The part the backend reads changed.
    pub fn files(&self) -> Option<&FilePrefs> {
        self.files.as_ref()
    }
}

zalo_redact::redacted_debug!(
    struct SurfaceChange {}
);
