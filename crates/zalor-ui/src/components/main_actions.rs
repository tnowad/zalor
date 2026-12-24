//! For the size tests: where the main buttons of the dialogs on screen are, so that a test can
//! tell one that is only reached by scrolling.

use std::cell::RefCell;

use egui::{Rect, Ui};

struct Seen {
    file: String,
    label: String,
    at: Rect,
    showing: Rect,
}

thread_local! {
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

/// Notes a main button, drawn at `at` by the screen that made it at `origin`. Buttons outside a
/// dialog are a page's own and may be anywhere down it.
pub(super) fn record(ui: &Ui, origin: &std::panic::Location<'_>, label: &str, at: Rect) {
    if !crate::modal::drawn(ui.ctx()).contains(&ui.layer_id().id) {
        return;
    }
    let file = origin.file().replace('\\', "/");
    let file = file
        .rsplit_once("src/")
        .map_or(file.as_str(), |(_, file)| file);
    SEEN.with_borrow_mut(|seen| {
        seen.push(Seen {
            file: file.to_owned(),
            label: label.to_owned(),
            at,
            showing: ui.clip_rect(),
        });
    });
}

/// Forgets what was noted: call before each frame.
pub(crate) fn clear() {
    SEEN.with_borrow_mut(Vec::clear);
}

/// The main buttons of the frame that do not show whole in a window `screen`, but for those of
/// the files `listed`.
pub(crate) fn out_of_view(screen: Rect, listed: &[(&str, &str)]) -> Vec<String> {
    SEEN.with_borrow(|seen| {
        seen.iter()
            .filter(|s| !listed.iter().any(|(file, _)| *file == s.file))
            .filter(|s| !s.showing.intersect(screen).expand(0.5).contains_rect(s.at))
            .map(|s| {
                format!(
                    "{} {:?} at {:?}, showing {:?}",
                    s.file, s.label, s.at, s.showing
                )
            })
            .collect()
    })
}
