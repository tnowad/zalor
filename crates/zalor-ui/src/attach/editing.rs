//! What opens the photo editor and where its picture goes: picked photos and doodles are sent,
//! a pasted image chip in the composer is replaced.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::{ColorImage, Context};
use image::RgbaImage;
use zalor_model::ConvId;

use super::editor::{EditOutcome, EditorDialog};
use super::{AttachUi, capture, edit_ops, pick};
use crate::composer::PastedImage;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::time_fmt;

/// The blank canvas of a doodle.
const DOODLE: (u32, u32) = (1280, 960);

enum Target {
    Send,
    /// The composer's chip with this id.
    Chip(u64),
}

type Decoded = Result<RgbaImage, String>;

pub(super) struct Editing {
    conv: ConvId,
    target: Target,
    /// Picked photos still to edit.
    queue: VecDeque<PathBuf>,
    /// Those already read, whose copies are still there.
    read: Vec<PathBuf>,
    loading: Option<Receiver<Decoded>>,
    dialog: Option<Box<EditorDialog>>,
}

impl Editing {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn conv(&self) -> &ConvId {
        &self.conv
    }

    /// Every picked file it was given.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn files(&self) -> Vec<PathBuf> {
        self.read.iter().chain(&self.queue).cloned().collect()
    }

    fn open(conv: &ConvId, target: Target, image: RgbaImage) -> Self {
        Self {
            conv: conv.clone(),
            target,
            queue: VecDeque::new(),
            read: Vec::new(),
            loading: None,
            dialog: Some(Box::new(EditorDialog::new(image))),
        }
    }

    /// Starts reading the next picked photo; `false` when none is left.
    fn next(&mut self) -> bool {
        self.dialog = None;
        let Some(path) = self.queue.pop_front() else {
            return false;
        };
        self.read.push(path.clone());
        let (tx, rx) = mpsc::channel();
        let read = move || {
            let image = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| edit_ops::decode(&bytes));
            let _ = tx.send(image);
        };
        // The web has no file dialog, so it never gets here with a path.
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new()
            .name("zalor-photo-decode".into())
            .spawn(read)
        {
            log::warn!("cannot read the photo: {e}");
        }
        #[cfg(target_arch = "wasm32")]
        read();
        self.loading = Some(rx);
        true
    }
}

fn edited_id(chip: u64) -> egui::Id {
    egui::Id::unique(("zalor-edited-paste", chip))
}

/// The edited picture of composer chip `chip`, once.
pub(crate) fn take_edited(ctx: &Context, chip: u64) -> Option<Arc<ColorImage>> {
    ctx.data_mut(|d| d.remove_temp(edited_id(chip)))
}

impl AttachUi {
    pub(super) fn doodle(&mut self, conv: &ConvId) {
        let white = RgbaImage::from_pixel(DOODLE.0, DOODLE.1, image::Rgba([255; 4]));
        self.editing = Some(Editing::open(conv, Target::Send, white));
    }

    /// Opens a pasted image chip in the editor.
    pub fn edit_pasted(&mut self, conv: &ConvId, pasted: &PastedImage) {
        let [w, h] = pasted.image.size;
        let data = pasted
            .image
            .pixels
            .iter()
            .flat_map(egui::Color32::to_srgba_unmultiplied)
            .collect();
        let image = u32::try_from(w)
            .ok()
            .zip(u32::try_from(h).ok())
            .and_then(|(w, h)| RgbaImage::from_raw(w, h, data));
        if let Some(image) = image {
            self.editing = Some(Editing::open(conv, Target::Chip(pasted.id), image));
        }
    }

    /// The one picture at `path` (a downloaded photo), to be edited and sent to `conv`.
    /// Nothing is sent without the editor's Send: a file that is not a picture only shows the
    /// editor's error.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn edit_downloaded(&mut self, conv: &ConvId, path: PathBuf) {
        let mut editing = Editing {
            conv: conv.clone(),
            target: Target::Send,
            queue: VecDeque::from([path]),
            read: Vec::new(),
            loading: None,
            dialog: None,
        };
        if editing.next() {
            self.editing = Some(editing);
        }
    }

    /// Picked photos, edited one after another. GIFs would lose their animation and files that
    /// are not photos cannot be edited: both are sent as they are.
    pub(super) fn edit_paths(&mut self, core: &mut ModelCore, conv: &ConvId, paths: Vec<PathBuf>) {
        let (edit, rest): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| {
            pick::is_photo(p) && !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"))
        });
        // A video that can be sent as one opens in the video editor.
        let (looked, rest): (Vec<_>, Vec<_>) =
            rest.into_iter().partition(|p| super::needs_a_look(p));
        self.send_videos_at(core, conv, looked, super::videos::Picked::Edit);
        if !rest.is_empty() {
            self.send_paths(core, conv, rest);
        }
        let mut editing = Editing {
            conv: conv.clone(),
            target: Target::Send,
            queue: edit.into(),
            read: Vec::new(),
            loading: None,
            dialog: None,
        };
        if editing.next() {
            self.editing = Some(editing);
        }
    }

    pub(super) fn editor_ui(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        if let Some(rx) = &editing.loading {
            match rx.try_recv() {
                Ok(Ok(image)) => {
                    editing.loading = None;
                    editing.dialog = Some(Box::new(EditorDialog::new(image)));
                }
                Ok(Err(e)) => {
                    self.notice = Some(tf("editor.err_open", &[("e", e.as_str())]));
                    editing.loading = None;
                    if !editing.next() {
                        self.editing = None;
                    }
                    return;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(50));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.editing = None;
                    return;
                }
            }
        }
        let Some(dialog) = &mut editing.dialog else {
            self.editing = None;
            return;
        };
        let done = match editing.target {
            Target::Send => t("common.send"),
            Target::Chip(_) => t("editor.done"),
        };
        let image = match dialog.show(ctx, done) {
            EditOutcome::Open => return,
            EditOutcome::Cancel => None,
            EditOutcome::Done(image) => Some(image),
        };
        if let Some(image) = image {
            match editing.target {
                Target::Send => match capture::crop_png(&image, None) {
                    Ok(png) => {
                        let photo = pick::photo_from_png("edited.png", png, image.dimensions());
                        let cmd = core.state_mut().send_photos(
                            &editing.conv,
                            vec![photo],
                            self.prefs.hd_photos,
                            time_fmt::now(),
                        );
                        core.dispatch_all(cmd);
                    }
                    Err(e) => self.notice = Some(tf("editor.err_open", &[("e", e.as_str())])),
                },
                Target::Chip(id) => {
                    let size = [image.width() as usize, image.height() as usize];
                    let image = Arc::new(ColorImage::from_rgba_unmultiplied(size, image.as_raw()));
                    ctx.data_mut(|d| d.insert_temp(edited_id(id), image));
                    ctx.request_repaint();
                }
            }
        }
        if !editing.next() {
            self.editing = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attach::capture::NoCapture;
    use crate::attach::store::PrefsStore;

    fn ui() -> AttachUi {
        AttachUi::new(PrefsStore::memory(), Box::new(NoCapture))
    }

    #[test]
    fn a_pasted_chip_and_a_doodle_open_the_editor() {
        let conv = ConvId::new("u:1");
        let mut a = ui();
        let image = Arc::new(ColorImage::filled([3, 2], egui::Color32::RED));
        a.edit_pasted(&conv, &PastedImage { id: 7, image });
        let editing = a.editing.as_ref().unwrap();
        assert!(matches!(editing.target, Target::Chip(7)));
        let dialog = editing.dialog.as_ref().unwrap();
        assert_eq!(dialog.image().dimensions(), (3, 2));
        assert_eq!(dialog.image().get_pixel(0, 0).0, [255, 0, 0, 255]);
        a.doodle(&conv);
        let dialog = a.editing.as_ref().unwrap().dialog.as_ref().unwrap();
        assert_eq!(dialog.image().dimensions(), DOODLE);
    }

    #[test]
    fn a_downloaded_photo_is_read_for_the_editor_and_sent_to_its_chat_only() {
        let conv = ConvId::new("u:1");
        // No extension: a downloaded picture is still edited, never sent as it is.
        let path = std::env::temp_dir().join(format!("zalor-edit-viewed-{}", std::process::id()));
        std::fs::write(&path, b"not a picture").unwrap();
        let mut a = ui();
        a.edit_downloaded(&conv, path.clone());
        let editing = a.editing.as_ref().unwrap();
        assert!(matches!(editing.target, Target::Send) && editing.conv == conv);
        assert!(editing.dialog.is_none());
        assert!(editing.loading.as_ref().unwrap().recv().unwrap().is_err());
        std::fs::remove_file(path).unwrap();
    }
}
