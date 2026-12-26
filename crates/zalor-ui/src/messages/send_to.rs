//! The "Send to..." dialog of "Open with" and `zalor file...` launches: pick the chats that get
//! the files. The files then go the way dropped files do (`AttachUi::send_paths`).

use crate::components::dialog::Footer;
use crate::tokens::{pad, space};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use egui::{Context, RichText, TextureHandle, Ui};
use zalor_model::{ConvId, State};

use crate::forward_dialog::candidates;
use crate::i18n::{t, tf};
use crate::platform::Share;
use crate::{modal, picker, theme};

/// The most files one launch may carry; more are ignored (a file manager selection of thousands
/// would otherwise queue as many uploads).
pub const MAX_FILES: usize = 50;

/// How many files the dialog names; the rest are counted.
const NAMED_FILES: usize = 4;
/// The most sharing apps named.
const MAX_SOURCES: usize = 3;

/// The dialog's state while it is open.
pub struct SendToDialog {
    files: Vec<PathBuf>,
    /// Text another app shared, sent after the files.
    text: Option<String>,
    search: String,
    picked: Vec<String>,
    /// The chat that was ticked before the user chose anything: it is named in the dialog.
    preselected: Option<String>,
    /// The apps the system says the shares come from.
    from: Vec<String>,
    previews: Previews,
}

/// Small pictures of the first pictures to be sent, made off the UI thread.
#[derive(Default)]
struct Previews {
    /// The files they were made for.
    of: Vec<PathBuf>,
    making: Option<Receiver<Vec<egui::ColorImage>>>,
    shown: Vec<TextureHandle>,
}

#[cfg(not(target_arch = "wasm32"))]
/// The longest side of a preview, in pixels.
const PREVIEW_SIDE: u32 = 240;
#[cfg(not(target_arch = "wasm32"))]
/// A picture larger than this has no preview.
const PREVIEW_MAX_BYTES: u64 = 25 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
fn thumbnail(file: &std::path::Path) -> Option<egui::ColorImage> {
    if std::fs::metadata(file).ok()?.len() > PREVIEW_MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    // Another app's picture: a failure inside the decoder only loses the preview.
    let small = zalo_redact::catching(|| {
        let picture = crate::picture::decode(&bytes).ok()?;
        Some(picture.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE).to_rgba8())
    })
    .ok()??;
    let size = [small.width() as usize, small.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        small.as_raw(),
    ))
}

impl Previews {
    fn show(&mut self, ui: &mut Ui, files: &[PathBuf]) {
        let of: Vec<PathBuf> = files
            .iter()
            .filter(|f| crate::attach::pick::is_photo(f))
            .take(NAMED_FILES)
            .cloned()
            .collect();
        if of != self.of {
            self.of.clone_from(&of);
            self.shown.clear();
            self.make(ui.ctx(), of);
        }
        if let Some(rx) = &self.making
            && let Ok(pictures) = rx.try_recv()
        {
            self.making = None;
            self.shown = pictures
                .into_iter()
                .enumerate()
                .filter_map(|(i, picture)| {
                    let name = format!("zalor-send-preview-{i}");
                    crate::texture::load(ui.ctx(), &name, picture, egui::TextureOptions::default())
                })
                .collect();
        }
        if self.shown.is_empty() {
            return;
        }
        ui.add_space(space::S);
        ui.horizontal_wrapped(|ui| {
            for picture in &self.shown {
                let size = picture.size_vec2();
                let scale = (PREVIEW_SHOWN / size.x.max(size.y)).min(1.0);
                ui.add(egui::Image::new((picture.id(), size * scale)));
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn make(&mut self, ctx: &Context, files: Vec<PathBuf>) {
        self.making = None;
        if files.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-share-preview".into())
            .spawn(move || {
                let _ = tx.send(files.iter().filter_map(|f| thumbnail(f)).collect());
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.making = Some(rx),
            Err(e) => log::warn!("cannot make the previews: {e}"),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn make(&mut self, _: &Context, _: Vec<PathBuf>) {
        self.making = None;
    }
}

/// The longest side a preview is drawn at.
const PREVIEW_SHOWN: f32 = 72.0;

/// What a frame of the dialog decided.
#[derive(Debug, PartialEq, Eq)]
pub enum SendToOutcome {
    Open,
    Cancelled,
    /// Send the files to these chats.
    Send(Vec<ConvId>),
}

impl SendToDialog {
    /// Keeps the files that exist and are not directories, at most [`MAX_FILES`]. `None` when
    /// nothing is left to send.
    pub fn new(files: Vec<PathBuf>) -> Option<Self> {
        let files: Vec<_> = files
            .into_iter()
            .filter(|p| p.is_file())
            .take(MAX_FILES)
            .collect();
        (!files.is_empty()).then(|| Self {
            files,
            text: None,
            search: String::new(),
            picked: Vec::new(),
            preselected: None,
            from: Vec::new(),
            previews: Previews::default(),
        })
    }

    /// For another app's share: files, text or both. `None` when nothing is left to send.
    pub fn shared(share: Share) -> Option<Self> {
        let mut dialog = Self {
            files: Vec::new(),
            text: None,
            search: String::new(),
            picked: Vec::new(),
            preselected: None,
            from: Vec::new(),
            previews: Previews::default(),
        };
        // The chat the share sheet named, ticked before the user has seen the dialog.
        dialog.preselected = share.target.as_ref().map(|t| t.as_str().to_owned());
        dialog.picked.extend(dialog.preselected.clone());
        dialog.add_share(share);
        (!dialog.files.is_empty() || dialog.text.is_some()).then_some(dialog)
    }

    /// Adds another share to the open dialog; its text takes the place of an earlier one. The
    /// chat it names is not ticked: any app can name one, and the user is choosing by now.
    pub fn add_share(&mut self, share: Share) {
        self.add_files(share.files);
        if let Some(from) = share.from {
            // An app chooses its own label.
            let from = zalor_model::storage::shown_name(&from);
            if !self.from.contains(&from) && self.from.len() < MAX_SOURCES {
                self.from.push(from);
            }
        }
        if let Some(text) = share.text {
            self.text = Some(text);
        }
    }

    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Adds more files to the open dialog (a second "Open with" while it is still up).
    pub fn add_files(&mut self, more: Vec<PathBuf>) {
        for file in more {
            if file.is_file() && !self.files.contains(&file) && self.files.len() < MAX_FILES {
                self.files.push(file);
            }
        }
    }

    pub fn show(&mut self, ctx: &Context, state: &State) -> SendToOutcome {
        let (send, closed) = modal::show_form(
            ctx,
            "zalor-send-to",
            t("sendto.title"),
            420.0,
            true,
            self,
            |ui, this| this.body(ui, state),
            |ui, this| this.footer(ui),
        );
        if send && !self.picked.is_empty() {
            SendToOutcome::Send(self.picked.iter().map(ConvId::new).collect())
        } else if closed {
            SendToOutcome::Cancelled
        } else {
            SendToOutcome::Open
        }
    }

    /// Everything that will be sent: the files by name and the shared text.
    fn summary(&self) -> String {
        let mut names: Vec<String> = self
            .files
            .iter()
            .take(NAMED_FILES)
            .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        if self.files.len() > 1 {
            let count = tf("sendto.files", &[("n", &self.files.len().to_string())]);
            names.insert(0, count);
        }
        if let Some(more) = self.files.len().checked_sub(NAMED_FILES + 1) {
            let more = (more + 1).to_string();
            names.push(tf("sendto.more_files", &[("n", &more)]));
        }
        let files = (!names.is_empty()).then(|| names.join("\n"));
        let text = self.text.as_deref().map(|text| {
            let mut preview: String = text.chars().take(120).collect();
            if preview.len() < text.len() {
                preview.push('…');
            }
            preview
        });
        files.into_iter().chain(text).collect::<Vec<_>>().join("\n")
    }

    /// Who shares and which chat was ticked for the user, a line each. A hidden chat is not
    /// named, and so not ticked.
    fn notes(&mut self, state: &State) -> Vec<String> {
        let mut notes: Vec<String> = self
            .from
            .iter()
            .map(|app| tf("sec_share.from", &[("app", app)]))
            .collect();
        if let Some(id) = &self.preselected {
            let conv = ConvId::new(id);
            if state.is_hidden(&conv) {
                self.picked.retain(|p| p != id);
                self.preselected = None;
            } else if self.picked.contains(id) {
                let name = state.conversation(&conv).map_or_else(
                    || t("sec_share.unknown").to_owned(),
                    |c| zalor_model::storage::shown_name(&c.name),
                );
                notes.push(tf("sec_share.to", &[("name", &name)]));
            }
        }
        notes
    }

    fn body(&mut self, ui: &mut Ui, state: &State) {
        let p = theme::palette(ui);
        ui.add_space(space::L);
        let notes = self.notes(state);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::XL, 0))
            .show(ui, |ui| {
                for note in notes {
                    ui.add(egui::Label::new(RichText::new(note).color(p.text)).wrap());
                }
                let summary = RichText::new(self.summary())
                    .color(p.text_secondary)
                    .italics();
                ui.add(egui::Label::new(summary).wrap());
                self.previews.show(ui, &self.files);
            });
        ui.add_space(space::S);
        picker::search_field(ui, &mut self.search, t("chat.forward_search"));
        ui.add_space(space::S);
        ui.separator();
        let rows = candidates(state, &self.search);
        picker::list(
            ui,
            state,
            &rows,
            &mut self.picked,
            "zalor-send-to-list",
            300.0,
        );
        ui.separator();
    }

    fn footer(&self, ui: &mut Ui) -> bool {
        let n = tf(
            "newgroup.selected",
            &[("n", &self.picked.len().to_string())],
        );
        Footer::new(t("sendto.send"))
            .without_cancel()
            .note(&n)
            .enabled(!self.picked.is_empty())
            .show(ui)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_readable_picture_gets_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("a.png");
        image::RgbaImage::new(600, 300).save(&picture).unwrap();
        let small = thumbnail(&picture).unwrap();
        assert_eq!(small.size, [240, 120]);
        let broken = dir.path().join("b.png");
        std::fs::write(&broken, b"not a picture").unwrap();
        assert!(thumbnail(&broken).is_none());
        assert!(thumbnail(&dir.path().join("missing.png")).is_none());
    }

    #[test]
    fn only_existing_files_are_offered() {
        let dir = std::env::temp_dir().join(format!("zalor-sendto-dialog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(SendToDialog::new(vec![dir.join("missing"), dir.clone()]).is_none());
        let mut d = SendToDialog::new(vec![file.clone(), dir.join("missing")]).unwrap();
        assert_eq!(d.files(), std::slice::from_ref(&file));
        assert_eq!(d.summary(), "a.txt");
        // The same file twice is one; a second file is added.
        let other = dir.join("b.txt");
        std::fs::write(&other, b"y").unwrap();
        d.add_files(vec![file, other]);
        assert_eq!(d.files().len(), 2);
        assert_eq!(d.summary(), "2 files\na.txt\nb.txt");
        d.files = (0..7).map(|n| dir.join(format!("{n}.txt"))).collect();
        assert_eq!(
            d.summary(),
            "7 files\n0.txt\n1.txt\n2.txt\n3.txt\nand 3 more"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_share_of_text_or_files_opens_the_dialog() {
        assert!(SendToDialog::shared(Share::default()).is_none());
        let mut d = SendToDialog::shared(Share {
            files: Vec::new(),
            text: Some("hello".to_owned()),
            ..Share::default()
        })
        .unwrap();
        assert_eq!(d.text(), Some("hello"));
        assert_eq!(d.summary(), "hello");
        d.add_share(Share {
            files: vec![std::env::current_exe().unwrap()],
            text: None,
            ..Share::default()
        });
        assert_eq!(d.files().len(), 1);
        assert_eq!(d.text(), Some("hello"), "kept");
        assert!(
            d.summary().ends_with("\nhello"),
            "the text is shown with the files"
        );
    }

    #[test]
    fn a_share_that_arrives_while_the_dialog_is_open_picks_no_chat() {
        let share = |to: &str| Share {
            text: Some("hello".to_owned()),
            target: Some(ConvId::new(to)),
            ..Share::default()
        };
        let mut d = SendToDialog::shared(share("u1")).unwrap();
        assert_eq!(d.picked, ["u1"]);
        d.add_share(share("u2"));
        assert_eq!(d.picked, ["u1"]);
    }

    /// The texts one frame of `draw` paints.
    fn painted(mut draw: impl FnMut(&egui::Context)) -> String {
        crate::i18n::set_language(crate::i18n::Lang::En);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut shown = String::new();
        // A modal measures itself in its first frames.
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 800.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| draw(ui.ctx()));
            output.textures_delta.clear();
            shown.clear();
            for clipped in &output.shapes {
                if let egui::Shape::Text(text) = &clipped.shape {
                    shown.push_str(&text.galley.job.text);
                    shown.push('\n');
                }
            }
        }
        shown
    }

    #[test]
    fn the_dialog_names_the_ticked_chat_and_who_shares() {
        crate::i18n::set_language(crate::i18n::Lang::En);
        let mut state = State::default();
        state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
            zalor_model::Conversation::new(
                ConvId::new("u1"),
                zalor_model::ConversationKind::Group { member_count: 3 },
                "Lan",
            ),
        ]));
        let mut d = SendToDialog::shared(Share {
            text: Some("hello".to_owned()),
            target: Some(ConvId::new("u1")),
            from: Some("Notes (com.example.notes)".to_owned()),
            ..Share::default()
        })
        .unwrap();
        let shown = painted(|ctx| {
            let _ = d.show(ctx, &state);
        });
        assert!(
            shown.contains("Shared by Notes (com.example.notes)"),
            "{shown}"
        );
        assert!(shown.contains("To: Lan"), "{shown}");
        state.hide_conversation(&ConvId::new("u1"), true);
        let shown = painted(|ctx| {
            let _ = d.show(ctx, &state);
        });
        assert!(!shown.contains("Lan"), "{shown}");
        assert!(d.picked.is_empty(), "a hidden chat is not ticked");
    }
}
