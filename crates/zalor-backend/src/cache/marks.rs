//! The marks of what was applied but not yet acknowledged to the server (docs/re/delivery.md).

use std::collections::VecDeque;

use zalor_model::{ClientEvent, SaveMark};
use zalor_ui::SharedModel;

/// Oldest first. Each is called once the files that hold its events are on the disk.
#[derive(Default)]
pub(super) struct Unacknowledged {
    /// Taken from the model, what they cover not written yet.
    unsaved: Vec<SaveMark>,
    /// Saved, but waiting for something else ([`zalor_model::AfterSave::saved`]).
    saved: VecDeque<SaveMark>,
    /// The account and [`zalor_model::State::data_epoch`] the marks belong to.
    owner: Option<(String, u64)>,
    /// The last write failed, and the user was told.
    failing: bool,
}

impl Unacknowledged {
    /// Takes the marks that go with what `owner` is about to have written.
    pub(super) fn take(&mut self, owner: Option<&(String, u64)>, marks: Vec<SaveMark>) {
        if self.owner.as_ref() != owner {
            // Another account, or this one's data was dropped and read again: what the older
            // marks cover was never written, so they are never called.
            if self.owner.is_some() {
                self.clear();
            }
            self.owner = owner.cloned();
        }
        self.unsaved.extend(marks);
    }

    /// Never calls what is held.
    pub(super) fn clear(&mut self) {
        self.unsaved.clear();
        self.saved.clear();
    }

    /// Tells the user once when the writes start failing, and takes it back when they work.
    pub(super) fn report(&mut self, model: &SharedModel, failed: bool) {
        if std::mem::replace(&mut self.failing, failed) == failed {
            return;
        }
        let text = zalor_ui::i18n::t("cache.not_saved");
        let mut core = model.lock();
        if failed {
            core.state_mut().apply(ClientEvent::Error {
                message: text.into(),
            });
        } else if core.state().last_error() == Some(text) {
            core.state_mut().dismiss_error();
        }
    }

    /// What was taken is on the disk. `false` while a mark still waits and has to be called
    /// again.
    pub(super) fn on_disk(&mut self) -> bool {
        for mark in self.unsaved.drain(..) {
            mark.0.on_disk();
            self.saved.push_back(mark);
        }
        // In order: none passes an earlier one that still waits.
        while self.saved.front().is_some_and(|mark| mark.0.saved()) {
            self.saved.pop_front();
        }
        self.saved.is_empty()
    }
}
